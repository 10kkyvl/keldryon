"""Check match ownership across two local game processes and a disposable database."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
from functools import partial
import http.client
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
from pg_link import private_link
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


def readiness(call, expected):
    client = http.client.HTTPConnection("127.0.0.1", call.args[0], timeout=3)
    try:
        client.request("GET", "/readyz")
        response = client.getresponse()
        assert response.status == expected
        if expected == 200:
            assert response.read() == b"ok\n"
        else:
            assert json.loads(response.read()) == {"error": "unavailable"}
    finally:
        client.close()


def players_for(call):
    def token():
        return call("auth.register", {"name": "test_" + secrets.token_hex(8)})["token"]

    return token(), token()


def database_cut(owner, peer, control, link, fault, sql):
    def clock():
        return int(sql("SELECT floor(extract(epoch FROM clock_timestamp()) * 1000)"))

    a, b = players_for(owner)
    c, d = players_for(owner)
    # A finished match has no legal next turn. Keep another live match on
    # the same owner so both cuts exercise a real handoff and a stale writer.
    active = recovery.begin(owner, c, d)
    live = {"match_id": active["match_id"]}
    saved = recovery.begin(owner, a, b)
    key = {"match_id": saved["match_id"]}
    before = clock()
    for version, take in enumerate((2, 3, 2, 1), 1):
        turn = {**key, "version": version, "take": take}
        saved = owner("match.move", turn, b if version % 2 else a)
    assert saved["version"] == 5 and saved["remaining"] == 1
    final = {**key, "version": 5, "take": 1}
    won = dict(
        saved,
        state="finished",
        version=6,
        remaining=0,
        turn_id=None,
        expires_at=None,
        winner_id=saved["second_id"],
    )
    route = owner("match.route", key, a)
    assert route["owner"] == route["node"] and route["epoch"] == 1
    assert before <= route["expires_at"] - TTL_MS <= clock()
    original = owner("match.route", live, c)
    assert original["epoch"] == 1 and original["owner"] == route["node"]
    readiness(owner, 200)
    check_cancelled()
    before = clock()
    link.fault = fault
    assert owner("match.move", final, b, status=503) == {"error": "unavailable"}
    assert link.offline.wait(1), "Missed database cut"
    start = link.cut_at
    committed = fault == "after_commit"
    observed = won if committed else saved
    assert peer("match.get", key, a) == observed
    lease = peer("match.route", key, b)
    assert lease["owner"] == route["node"] != lease["node"] and lease["epoch"] == 1
    if committed:
        assert before <= lease["expires_at"] - TTL_MS <= clock()
    else:
        assert lease["expires_at"] == route["expires_at"]
    assert peer("match.move", final, b, status=409) == {"error": "not_owner"}
    readiness(owner, 503)
    readiness(peer, 200)
    readiness(control, 200)
    neighbor = players_for(control)
    other = recovery.begin(control, *neighbor)
    other_key = {"match_id": other["match_id"]}
    assert control("match.get", other_key, neighbor[1]) == other

    def durable(result):
        records = sql(
            """SELECT version, remaining, winner_id, account_id, coins, points
               FROM keldryon.matches LEFT JOIN keldryon.wallet_ledger USING(match_id)
               WHERE match_id="""
            + str(int(key["match_id"]))
        )
        winner = saved["second_id"]
        assert records == (
            f"6|0|{winner}|{winner}|10|1".encode() if result else b"5|1||||"
        )

    durable(committed)
    if committed:
        history = recovery.rewards(peer, a, b, won)
    else:
        assert peer("wallet.history", {}, b) == {"items": []}
    while True:
        check_cancelled()
        assert monotonic() - start < RECOVERY_SECONDS, "Database cut recovery timeout"
        current = peer("match.route", key, b)
        if current["owner"] is None:
            assert current == {**lease, "owner": None, "expires_at": None}
            assert clock() >= lease["expires_at"]
            break
        assert current == lease
        sleep(0.025)
    assert peer("match.get", key, b) == observed
    if committed:
        assert peer("match.move", final, b, status=409) == {"error": "conflict"}
        assert peer("match.route", key, a) == current
    else:
        assert peer("match.move", final, b) == won
        elapsed = monotonic() - start
        current = peer("match.route", key, b)
        assert current["epoch"] == 2 and current["owner"] == lease["node"]
        history = recovery.rewards(peer, a, b, won)
    assert peer("match.get", live, d) == active
    resumed = peer("match.move", {**live, "version": 1, "take": 2}, d)
    if committed:
        elapsed = monotonic() - start
    assert monotonic() - start <= RECOVERY_SECONDS
    assert resumed["version"] == 2 and resumed["remaining"] == 7
    new = peer("match.route", live, c)
    assert new["owner"] == lease["node"] and new["epoch"] == 2
    readiness(owner, 503)
    link.offline.clear()
    readiness(owner, 200)
    assert owner("match.route", live, c) == {**new, "node": route["node"]}
    legal = {**live, "version": 2, "take": 3}
    assert owner("match.move", legal, c, status=409) == {"error": "not_owner"}
    assert peer("match.route", live, d) == new
    assert owner("match.get", live, c) == peer("match.get", live, d) == resumed
    advanced = peer("match.move", legal, c)
    assert advanced["version"] == 3 and advanced["remaining"] == 4
    assert owner("match.get", live, d) == advanced
    assert peer("match.move", final, b, status=409) == {"error": "conflict"}
    assert owner("match.route", key, a) == {**current, "node": route["node"]}
    assert peer("match.route", key, b) == current
    for call, participant in ((owner, a), (peer, b)):
        assert call("match.get", key, participant) == won
        assert recovery.rewards(call, a, b, won) == history
        assert call("leaderboard.me", {}, a) == {"rank": None, "score": 0}
        assert call("inventory.list", {}, b)["items"] == [
            {"item": "victory_pin", "quantity": 1}
        ]
        assert call("inventory.list", {}, a)["items"] == []
    durable(True)
    assert control("match.get", other_key, neighbor[0]) == other
    print(
        f"PostgreSQL {fault} recovery={elapsed:.3f}s ready=200->503->200 "
        f"epoch=1->2 version={observed['version']}->6 awards=1 control=ok",
        flush=True,
    )


def disconnects(root, run, sql, game):
    def project(name, role):
        run("createdb", "-w", "-U", "bootstrap", "--owner", role, name)
        env = dict(
            game,
            KELDRYON_DATABASE_URL=f"host={root} port={postgres.PORT} dbname={name} user={role}",
        )
        subprocess.run(
            [alpha.BINARY, "migrate"],
            env=env,
            capture_output=True,
            check=True,
            timeout=20,
        )
        return env

    sql("postgres", "CREATE ROLE neighbor LOGIN", "bootstrap")
    with (
        node(project("control", "neighbor")) as (_, control),
        private_link(root) as (directory, link),
    ):
        for fault in ("before_update", "after_commit"):
            env = project(fault, backup.ROLE)
            isolated = dict(
                env,
                KELDRYON_DATABASE_URL=f"host={directory} port={postgres.PORT} dbname={fault} user={backup.ROLE} sslmode=disable",
            )
            with node(isolated) as (_, owner), node(env) as (_, peer):
                database_cut(owner, peer, control, link, fault, partial(sql, fault))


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

        stalled_write(left, right, players_for(call), sql)
        players = players_for(call)
        independent = players_for(call)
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

    disconnects(root, run, sql, game)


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
