"""Measure match writes and cross-node reads on loopback. See docs/multiload.md."""

from concurrent.futures import ThreadPoolExecutor
from functools import partial
import os
from pathlib import Path
import signal
import subprocess
import sys
from threading import Barrier
from time import perf_counter_ns

import alpha
import backup
import postgres
import recovery


MOVES = (3, 2, 3, 2, 1, 1)
PHASES = (("warmup", 8, 2), ("steady", 2, 48), ("peak", 8, 12), ("recovery", 2, 48))
LIMIT_NS = 50_000_000


def play(index, nodes, players, ready, writes, reads):
    owner, peer = nodes[index % 2], nodes[1 - index % 2]
    a, b = players[index]
    rule = {"region": f"local-{index}", "turn_seconds": 300}
    assert owner("queue.join", rule, a["token"])["state"] == "queued"
    key = {"match_id": owner("queue.join", rule, b["token"])["match_id"]}
    accept = {**key, "accept": True}
    assert owner("match.ready", accept, a["token"])["state"] == "ready"
    start = owner("match.ready", accept, b["token"])
    assert start["expires_at"] > 0
    assert start == {
        **key,
        "first_id": a["id"],
        "second_id": b["id"],
        "first_ready": True,
        "second_ready": True,
        "turn_seconds": 300,
        "state": "playing",
        "expires_at": start["expires_at"],
        "turn_id": a["id"],
        "version": 0,
        "remaining": 12,
        "last_take": 0,
        "winner_id": None,
    }
    route = owner("match.route", key, a["token"])
    remote = peer("match.route", key, b["token"])
    assert route["owner"] == route["node"] != remote["node"]
    assert route["epoch"] == 1 and remote == {**route, "node": remote["node"]}

    # All matches in a batch must be live before any of them can finish.
    ready.wait(timeout=8)
    previous = start
    for version, take in enumerate(MOVES):
        actor, other = (a, b) if version % 2 == 0 else (b, a)
        body = {**key, "version": version, "take": take}
        remaining = previous["remaining"] - take
        begin = perf_counter_ns()
        saved = owner("match.move", body, actor["token"])
        if remaining:
            assert saved["expires_at"] >= previous["expires_at"]
        assert saved == {
            **start,
            "version": version + 1,
            "remaining": remaining,
            "last_take": take,
            "state": "playing" if remaining else "finished",
            "turn_id": other["id"] if remaining else None,
            "winner_id": None if remaining else actor["id"],
            "expires_at": saved["expires_at"] if remaining else None,
        }
        writes.append(perf_counter_ns() - begin)

        begin = perf_counter_ns()
        assert peer("match.get", key, other["token"]) == saved
        reads.append(perf_counter_ns() - begin)
        previous = saved


def report(operation, samples):
    samples.sort()
    stats = {p: samples[(len(samples) * p + 99) // 100 - 1] for p in (50, 95, 99)}
    print(
        f"  {operation} requests={len(samples)} "
        + " ".join(f"p{p}_ms={ns / 1e6:.3f}" for p, ns in stats.items()),
        flush=True,
    )
    return stats[99]


def phase(name, clients, rounds, nodes, players):
    writes, reads = [], []
    ready = Barrier(clients)
    worker = partial(
        play, nodes=nodes, players=players, ready=ready, writes=writes, reads=reads
    )
    begin = perf_counter_ns()
    try:
        with ThreadPoolExecutor(clients) as pool:
            for _ in range(rounds):
                list(pool.map(worker, range(clients)))
        assert len(writes) == len(reads) == clients * rounds * len(MOVES)
    except (Exception, KeyboardInterrupt):
        print(f"phase={name} completed={len(writes) + len(reads)} errors=1", flush=True)
        raise
    elapsed = perf_counter_ns() - begin
    print(
        f"phase={name} clients={clients} requests={len(writes) + len(reads)} "
        f"errors=0 elapsed_ms={elapsed / 1e6:.1f}",
        flush=True,
    )
    return max(report("match.move", writes), report("match.get", reads))


def trial(results, folder, root, env):
    run, _, game = recovery.cluster(folder, root, env, "multiload")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "multiload")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )
    with (
        alpha.start(game) as (port_a, left, register_a),
        alpha.start(game) as (port_b, right, register_b),
    ):
        assert port_a != port_b
        nodes = left, right
        players = [
            (register_a(), register_b()) for _ in range(max(n for _, n, _ in PHASES))
        ]
        for name, clients, rounds in PHASES:
            p99 = phase(name, clients, rounds, nodes, players)
            if name != "warmup":
                results.append(p99)


def main():
    postgres.require(__debug__, "Run without Python optimization")
    postgres.require(len(sys.argv) == 1, "Usage: python3 tools/multiload.py")
    alpha.BINARY = (
        Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "release" / "keldryon"
    ).resolve()
    postgres.require(alpha.BINARY.is_file(), "Build the release binary first")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    results = []
    for number in range(1, 4):
        print(f"trial={number}", flush=True)
        postgres.disposable(partial(trial, results))
    postgres.require(
        max(results) <= LIMIT_NS, f"Match p99 exceeded 50 ms ({max(results)} ns)"
    )
    print("Multiload OK: all measured p99 values at most 50 ms, zero errors")


if __name__ == "__main__":
    try:
        main()
    except (Exception, KeyboardInterrupt) as error:
        # Never print client exceptions, response data or process arguments.
        sys.exit(f"Multiload aborted: {type(error).__name__}. Discard partial results.")
