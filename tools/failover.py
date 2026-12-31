"""Check match ownership across two local game processes and a disposable database."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from functools import partial
import json
import os
from pathlib import Path
import secrets
import select
import signal
import subprocess
import sys
from time import monotonic, sleep

import alpha
import backup
import postgres
import recovery
from scenarios.game import race


TTL_MS = 2_000
RECOVERY_SECONDS = 5
cancelled = False


def cancel(*_):
    # Defer interruption until all newly spawned children have cleanup handlers.
    global cancelled
    cancelled = True


def check_cancelled():
    if cancelled:
        raise KeyboardInterrupt


@contextmanager
def node(env):
    check_cancelled()
    with subprocess.Popen(
        [alpha.BINARY],
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        start_new_session=True,
    ) as process:
        try:
            assert select.select([process.stdout], [], [], 8)[0], "Startup timed out"
            port = json.loads(os.read(process.stdout.fileno(), 4096))["port"]
            yield process, partial(alpha.request, port)
            if process.poll() is None:
                process.terminate()
                assert process.wait(6) == 0
                assert process.stdout.read() == b'{"event":"stopped"}\n'
            else:
                assert process.returncode == -signal.SIGKILL
            assert not process.stderr.read()
        finally:
            # SIGKILL also works when a failed assertion leaves this child stopped.
            if process.poll() is None:
                process.kill()
                process.wait(5)


def contest(nodes, key, players):
    ready = {**key, "accept": True}

    def claim(index):
        _, call = nodes[index]
        return call("match.ready", ready, players[index], status=(200, 409))

    results = race(claim, 0, 1)
    assert results.count({"error": "not_owner"}) == 1, "Expected one exclusive owner"
    loser = results.index({"error": "not_owner"})
    winner = 1 - loser
    one = results[winner]
    assert one["state"] == "ready"
    assert (one["first_ready"], one["second_ready"]) == (winner == 0, winner == 1)
    _, owner = nodes[winner]
    _, peer = nodes[loser]
    route = owner("match.route", key, players[0])
    assert route["node"] == route["owner"] and route["epoch"] == 1
    remote = peer("match.route", key, players[1])
    assert remote["node"] != route["node"]
    assert remote == {**route, "node": remote["node"]}
    playing = owner("match.ready", ready, players[loser])
    assert playing["state"] == "playing" and playing["version"] == 0
    return nodes[winner], nodes[loser], playing


def stop(process, fault, start):
    process.send_signal(fault)
    if fault == signal.SIGKILL:
        assert process.wait(RECOVERY_SECONDS) == -signal.SIGKILL
        return
    while monotonic() - start < RECOVERY_SECONDS:
        check_cancelled()
        event = os.waitid(os.P_PID, process.pid, os.WSTOPPED | os.WNOHANG)
        if event is not None:
            assert event.si_code == os.CLD_STOPPED and event.si_status == signal.SIGSTOP
            return
        sleep(0.005)
    raise AssertionError("Owner did not stop")


def takeover(source, target, state, players, clock, *, fault, epoch, independent=None):
    process, owner = source
    _, peer = target
    a, b = players
    key = {"match_id": state["match_id"]}
    version = state["version"]
    write = {**key, "version": version, "take": 3}
    before = clock()
    saved = owner("match.move", write, a)
    assert saved["version"] == version + 1 and saved["last_take"] == 3
    assert saved["remaining"] == state["remaining"] - 3
    route = owner("match.route", key, a)
    assert route["owner"] == route["node"] and route["epoch"] == epoch
    assert before <= route["expires_at"] - TTL_MS <= clock(), "Expected a 2 s lease"
    next_move = {**key, "version": saved["version"], "take": 2}
    check_cancelled()
    start = monotonic()
    stop(process, fault, start)
    remote = peer("match.route", key, b)
    assert remote == {**route, "node": remote["node"]}
    assert remote["node"] != route["owner"]
    assert peer("match.move", next_move, b, status=409) == {"error": "not_owner"}
    if fault == signal.SIGSTOP:
        other = recovery.begin(peer, *independent)
        other_key = {"match_id": other["match_id"]}
        assert other_key != key
        other_route = peer("match.route", other_key, independent[0])
        assert other_route["owner"] == remote["node"] and other_route["epoch"] == 1
        assert peer("match.route", key, a) == remote

    while True:
        check_cancelled()
        assert monotonic() - start < RECOVERY_SECONDS, "Lease did not expire in time"
        current = peer("match.route", key, b)
        if current["owner"] is None:
            expired = monotonic() - start
            assert current == {**remote, "owner": None, "expires_at": None}
            assert clock() >= remote["expires_at"]
            break
        assert current == remote
        sleep(0.025)

    assert peer("match.get", key, a) == saved, "Acknowledged state lost"
    resumed = peer("match.move", next_move, b)
    elapsed = monotonic() - start
    assert elapsed <= RECOVERY_SECONDS, "Recovery exceeded 5 s"
    assert resumed["version"] == saved["version"] + 1
    assert resumed["remaining"] == saved["remaining"] - 2
    acquired = peer("match.route", key, b)
    assert acquired["owner"] == remote["node"] and acquired["epoch"] == epoch + 1
    if fault == signal.SIGSTOP:
        process.send_signal(signal.SIGCONT)
        assert owner("match.route", key, a) == {**acquired, "node": route["node"]}
        legal = {**key, "version": resumed["version"], "take": 3}
        assert owner("match.move", legal, a, status=409) == {"error": "not_owner"}
        assert owner("match.get", key, a) == resumed
        assert peer("match.route", key, a) == acquired
    print(
        f"{fault.name} expiry={expired:.3f}s recovery={elapsed:.3f}s "
        f"epoch={epoch}->{epoch + 1} acknowledged_moves_lost=0",
        flush=True,
    )
    return resumed


def stalled_write(source, target, players, sql):
    """Stop the writer between a database update and its commit."""
    process, owner = source
    _, peer = target
    a, b = players
    saved = recovery.begin(owner, a, b)
    key = {"match_id": saved["match_id"]}
    turn = {**key, "version": saved["version"], "take": 2}
    # Only this disposable cluster gets the trigger. Observe its actual wait
    # before stopping the process, so timing alone cannot pass the test.
    sql(
        "failover",
        """CREATE FUNCTION pause_turn() RETURNS trigger LANGUAGE plpgsql AS $$
           BEGIN PERFORM pg_sleep(0.8); RETURN NEW; END $$;
           CREATE TRIGGER pause_turn AFTER UPDATE ON keldryon.matches
           FOR EACH ROW EXECUTE FUNCTION pause_turn()""",
    )
    with ThreadPoolExecutor(1) as pool:
        pending = pool.submit(owner, "match.move", turn, b, status=503)
        start = monotonic()
        while True:
            check_cancelled()
            pid = sql(
                "failover",
                "SELECT pid FROM pg_stat_activity WHERE datname=current_database() "
                "AND wait_event='PgSleep'",
            )
            if pid:
                break
            assert not pending.done() and monotonic() - start < 3, "Missed update"
            sleep(0.01)
        start = monotonic()
        try:
            stop(process, signal.SIGSTOP, start)
            assert peer("match.get", key, b) == saved
            observed_idle = False
            while True:
                check_cancelled()
                state = sql(
                    "failover",
                    f"SELECT state FROM pg_stat_activity WHERE pid={int(pid)}",
                )
                if not state:
                    break
                observed_idle |= state == b"idle in transaction"
                assert monotonic() - start < 3, "Stalled transaction still holds locks"
                sleep(0.025)
            assert observed_idle
            sql("failover", "DROP TRIGGER pause_turn ON keldryon.matches")
            while peer("match.route", key, b)["owner"] is not None:
                check_cancelled()
                assert monotonic() - start < RECOVERY_SECONDS
                sleep(0.025)
            assert peer("match.get", key, b) == saved
            resumed = peer("match.move", turn, b)
            elapsed = monotonic() - start
            assert elapsed <= RECOVERY_SECONDS
            assert resumed["version"] == saved["version"] + 1
            assert resumed["remaining"] == saved["remaining"] - 2
            assert peer("match.route", key, b)["epoch"] == 2
        finally:
            process.send_signal(signal.SIGCONT)
        assert pending.result(timeout=4) == {"error": "unavailable"}
        assert owner("match.get", key, b) == resumed
        print(
            f"In-flight pause recovery={elapsed:.3f}s uncommitted_turns=0", flush=True
        )


def drill(folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "failover")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "failover")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )

    def clock():
        return int(
            sql(
                "failover", "SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)"
            )
        )

    with node(game) as left, node(game) as right:
        _, call = left

        def register():
            return call("auth.register", {"name": "test_" + secrets.token_hex(8)})[
                "token"
            ]

        stalled_write(left, right, (register(), register()), sql)
        players = register(), register()
        independent = register(), register()
        a, b = players
        rules = {"region": "local", "turn_seconds": 300}
        assert call("queue.join", rules, a)["state"] == "queued"
        key = {"match_id": call("queue.join", rules, b)["match_id"]}
        original, standby, ready = contest((left, right), key, players)
        playing = takeover(
            original,
            standby,
            ready,
            players,
            clock,
            fault=signal.SIGSTOP,
            epoch=1,
            independent=independent,
        )
        recovered = takeover(
            standby, original, playing, players, clock, fault=signal.SIGKILL, epoch=2
        )
        assert recovered["version"] == 4 and recovered["remaining"] == 2
        _, survivor = original
        survivor("match.move", {**key, "version": 4, "take": 1}, a)
        final = {**key, "version": 5, "take": 1}
        done = survivor("match.move", final, b)
        assert done["state"] == "finished" and done["winner_id"] == done["second_id"]
        assert survivor("match.move", final, b, status=409) == {"error": "conflict"}
        assert survivor("match.get", key, a) == done
        recovery.rewards(survivor, a, b, done)
        assert sql("failover", "SELECT count(*) FROM keldryon.wallet_ledger") == b"1"


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    postgres.require(len(sys.argv) == 1, "Usage: python3 tools/failover.py")
    signal.signal(signal.SIGINT, cancel)
    signal.signal(signal.SIGTERM, cancel)
    try:
        postgres.disposable(drill)
        check_cancelled()
        print(
            "Failover OK: exclusive ownership, independent match, stale writer rejected, one reward"
        )
    except KeyboardInterrupt:
        sys.exit("Failover drill interrupted")
    except subprocess.CalledProcessError as error:
        sys.exit(f"{Path(error.cmd[0]).name} failed in failover drill")
    except (OSError, subprocess.TimeoutExpired, json.JSONDecodeError):
        sys.exit("Failover drill failed. Check the local build and PostgreSQL tools.")
