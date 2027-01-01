"""Bounded mixed load. Use only an isolated PostgreSQL cluster and loopback."""

import argparse
from contextlib import ExitStack
from functools import partial
import http.client
import json
import math
import secrets
import subprocess
from time import monotonic, perf_counter_ns, sleep

import alpha
import backup
import failover
import load
import postgres
import recovery
from multiload import MOVES
from scenarios.game import FAST

# Declare limits before collecting samples. A missing delivery stops the run.
P99_MS = 100
MAX_RSS_KIB = 128 * 1024
MAX_GROWTH_KIB = 32 * 1024
HZ = 2


def read(port, admin, expected=200):
    conn = http.client.HTTPConnection(load.HOST, port, timeout=3)
    try:
        conn.request("GET", "/metrics", headers={"Authorization": "Bearer " + admin})
        reply = conn.getresponse()
        assert reply.status == expected, "Unexpected diagnostics status"
        assert reply.getheader("Cache-Control") == "no-store"
        return json.loads(reply.read()) if expected == 200 else None
    finally:
        conn.close()


def project(folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "loadtest")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "loadtest")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, check=True, timeout=20, capture_output=True
    )
    game.update(KELDRYON_ADMIN_TOKEN=secrets.token_hex(32), KELDRYON_METRICS="1")
    return game, partial(sql, "loadtest")


def p99(samples):
    return sorted(samples)[math.ceil(len(samples) * 0.99) - 1] / 1e6


def rss(pid):
    return int(subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], timeout=2))


def guard(memory, baseline, tail):
    assert 0 < memory <= MAX_RSS_KIB, "Stop: RSS exceeds the process ceiling"
    assert memory - baseline <= MAX_GROWTH_KIB, "Stop: RSS growth above first interval"
    assert tail <= P99_MS, "Stop: p99 exceeded the latency budget"


def drained(stats):
    return (
        stats["connections"] == stats["relay_bytes"] == stats["relay_events"] == 0
        and all(v == 0 for v in stats["relay"].values())
        and stats["project"] is not None
        and stats["project"]["playing"] == stats["project"]["waiting"] == 0
        and stats["pool_active"] == stats["pool_waiting"] == 0
    )


def wait_empty(snapshot):
    end = monotonic() + 3
    while not drained(state := snapshot()):
        assert monotonic() < end, "Stop: live objects did not drain"
        sleep(0.025)
    return state


def run(folder, root, env, seconds, interval):
    game, sql = project(folder, root, env)
    with failover.node(game) as (process, call):
        port = call.args[0]
        snapshot = partial(read, port, game["KELDRYON_ADMIN_TOKEN"])
        wait_empty(snapshot)
        a, b = [
            call("auth.register", {"name": "user_" + secrets.token_hex(8)})
            for _ in range(2)
        ]
        first = None
        requests = 2
        start = monotonic()
        for part in range(seconds // interval):
            latency = []
            live = []
            memory = []

            def rpc(*args):
                nonlocal requests
                before = perf_counter_ns()
                result = call(*args)
                latency.append(perf_counter_ns() - before)
                requests += 1
                return result

            for i in range(interval * HZ):
                n = part * interval * HZ + i
                if n % (10 * HZ) == 0:
                    assert rpc("auth.logout", {}, a["token"])["revoked"]
                    acc = rpc("auth.login", dict(name=a["name"], secret=a["secret"]))
                    assert acc["id"] == a["id"]
                    a["token"] = acc["token"]
                with ExitStack() as stack:
                    x, y = (load.Guest(stack, port) for _ in range(2))
                    joined = x.call("create")
                    room = joined["room"]
                    assert y.call("join", room=room) == joined
                    assert rpc("queue.join", FAST, a["token"])["state"] == "queued"
                    if n % HZ == 0:
                        state = snapshot()
                        assert state["project"]["waiting"] == 1
                        assert (
                            state["relay"]["rooms"] == 1
                            and state["relay"]["guests"] == 2
                        )
                        live.append(state["connections"])
                        memory.append(rss(process.pid))
                        guard(memory[-1], first or memory[-1], 0)
                    before = perf_counter_ns()
                    echo = x.call("say", room=room, text="ping")
                    assert (
                        echo
                        == y.read()
                        == dict(
                            event="message", room=room, text="ping", **{"from": x.id}
                        )
                    )
                    latency.append(perf_counter_ns() - before)
                    key = dict(match_id=rpc("queue.join", FAST, b["token"])["match_id"])
                    players = a["token"], b["token"]
                    for token in players:
                        rpc("match.ready", dict(key, accept=True), token)
                    for version, take in enumerate(MOVES):
                        state = rpc(
                            "match.move",
                            dict(key, version=version, take=take),
                            players[version % 2],
                        )
                    assert (
                        state["state"] == "finished" and state["winner_id"] == b["id"]
                    )
                    assert x.call("leave") == y.call("leave") == {"event": "left"}
                remaining = start + (n + 1) / HZ - monotonic()
                assert remaining >= -1, "Stop: pacing fell behind by over one second"
                sleep(max(0, remaining))
            state = wait_empty(snapshot)
            assert state["rpc"]["count"] == requests, "RPC counter drift"
            assert (
                state["rpc_errors"]
                == state["queue_overflows"]
                == state["connection_refusals"]
                == 0
            )
            first = first or max(memory)
            guard(max(memory), first, p99(latency))
            print(
                f"seconds={(part + 1) * interval} rss_peak_kib={max(memory)} p99_ms={p99(latency):.3f} "
                f"connections={max(live)} waiting=1 relay_peak_bytes={state['peak_relay_bytes']} "
                f"drained=1 errors=0 rpc={requests}",
                flush=True,
            )
        assert int(sql("SELECT count(*) FROM keldryon.wallet_ledger")) == seconds * HZ
        assert call("wallet.get", {}, b["token"])["coins"] == seconds * HZ * 10
        assert call("wallet.get", {}, a["token"])["coins"] == 0
        print(
            f"Mixed load OK: {seconds * HZ} finished games, {seconds * HZ * 2} guests, live objects at baseline"
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--smoke", action="store_true", help="two short intervals using the debug build"
    )
    args = parser.parse_args()
    postgres.require(__debug__, "Run without Python optimization")
    if not args.smoke:
        alpha.BINARY = load.BINARY.resolve()
    postgres.require(alpha.BINARY.is_file(), "Build the selected binary first")
    postgres.disposable(
        partial(run, seconds=6 if args.smoke else 600, interval=3 if args.smoke else 60)
    )
