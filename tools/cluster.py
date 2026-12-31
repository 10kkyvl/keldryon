"""Exercise opt-in placement, draining and fenced recovery on private PostgreSQL 16."""

import http.client
import json
from pathlib import Path
import secrets
import signal
import subprocess
import sys
from time import monotonic, sleep

import alpha
import backup
import failover
import postgres
import recovery
from scenarios.budget import reservation
from scenarios.game import IDLE, race
from scenarios.waits import while_blocked


EAST = {"region": "east", "turn_seconds": 60}
DRAIN = {"name": "first", "generation": 1, "seconds": 1}
NO_REGION = {"error": "region_unavailable"}
NOT_OWNER = {"error": "not_owner"}
FULL = {"error": "capacity_full"}


def eventually(condition, message):
    deadline = monotonic() + 5
    while not condition():
        failover.check_cancelled()
        assert monotonic() < deadline, message
        sleep(0.025)


def ready(call, expected):
    # failover.node binds the child listener's ephemeral port in the RPC client.
    client = http.client.HTTPConnection("127.0.0.1", call.args[0], timeout=4)
    try:
        client.request("GET", "/readyz")
        response = client.getresponse()
        assert response.status == expected
        response.read()
    finally:
        client.close()


def worker(game, name, region="east"):
    return dict(
        game,
        KELDRYON_NODE_NAME=name,
        KELDRYON_NODE_REGION=region,
        KELDRYON_NODE_SLOTS="1",
    )


def key(result):
    assert result["match_id"] is not None
    return {"match_id": result["match_id"]}


def check_placement(first, west, admin, info, sql, players, lobby):
    a, b, c, _ = (p["token"] for p in players)
    for invalid in (None, "EAST", "", "x" * 17):
        first("lobby.start", {**lobby, "region": invalid}, c, status=400)
    unknown = {**EAST, "region": "missing"}
    assert first("queue.join", unknown, a, status=503) == NO_REGION
    assert first("match.current", {}, a) == IDLE
    waiting = west("queue.join", EAST, a)
    assert waiting["state"] == "queued"
    before = admin("statement", {})
    draining = admin("drain", DRAIN)
    ready(first, 200)
    assert draining["active"] == draining["free"] == 0
    assert first("lobby.start", lobby, c, status=503) == NO_REGION
    assert west("queue.join", EAST, b, status=503) == NO_REGION
    assert first("match.current", {}, a) == waiting
    assert first("match.current", {}, b) == IDLE
    assert admin("statement", {}) == before
    assert admin("drain", {**DRAIN, "seconds": 0})["free"] == 1

    # Two different entry paths race for the very same last regional slot.
    def request(index):
        if index:
            return first("lobby.start", lobby, c, status=(200, 429))
        return west("queue.join", EAST, b, status=(200, 429))

    results = race(request, 0, 1)
    assert results.count(FULL) == 1
    loser = results.index(FULL)
    winner = 1 - loser
    if loser == 0:
        assert first("match.current", {}, a) == waiting
    assert sql("SELECT count(*) FROM keldryon.matches") == "1"
    assert info("first")["active"] == 1 and info("other")["active"] == 0
    participant = (a, c)[winner]
    match = key(results[winner])
    route = west("match.route", match, participant)
    assert route["owner"] == info("first")["node"] != route["node"]
    assert route["epoch"] == 1
    west("match.route", match, (a, c)[loser], status=404)
    decline = {**match, "accept": False}
    assert west("match.ready", decline, participant, status=409) == NOT_OWNER
    assert first("match.ready", decline, participant)["state"] == "declined"
    first("match.ready", decline, participant, status=409)
    assert info("first")["free"] == 1
    second = key(request(loser))
    assert info("first")["free"] == 0
    sql(
        f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={second['match_id']}"
    )
    assert west("match.get", second, (a, c)[loser])["state"] == "expired"
    assert info("first")["free"] == 1
    assert admin("budget", {})["active"] == 0
    assert admin("statement", {}) == before


def check_drain(first, west, admin, info, sql, players, lobby):
    a, b, c, _ = (p["token"] for p in players)
    match = west("lobby.start", {**lobby, "region": "east"}, c)
    route = west("match.route", match, c)
    assert route["owner"] == info("first")["node"]
    first("match.ready", {**match, "accept": False}, c)
    assert west("queue.join", EAST, a)["state"] == "queued"
    match = key(west("queue.join", EAST, b))
    draining = admin("drain", DRAIN)
    assert draining["active"] == 1 and draining["free"] == 0
    assert admin("drain", DRAIN)["drain_until"] == draining["drain_until"]
    eventually(
        lambda: info("first")["overdue"], "Drain timer never reached its deadline"
    )
    assert first("lobby.start", lobby, c, status=503) == NO_REGION
    assert admin("drain", DRAIN)["drain_until"] == draining["drain_until"]
    for t in (a, b):
        first("match.ready", {**match, "accept": True}, t)
    move = {**match, "take": 3, "version": 0}
    assert west("match.move", move, a, status=409) == NOT_OWNER
    # Force expiry between the award and the final fence. The entire move,
    # including the synthetic expiry and both grants, must roll back.
    for version, take in enumerate((3, 2, 3, 2, 1)):
        saved = first(
            "match.move",
            {**match, "version": version, "take": take},
            (a, b)[version % 2],
        )
    sql("""
        CREATE FUNCTION expire_worker() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            UPDATE keldryon.cluster_nodes SET expires_at=clock_timestamp() WHERE name='first';
            RETURN NEW;
        END $$;
        CREATE TRIGGER expire_worker AFTER INSERT ON keldryon.wallet_ledger
        FOR EACH ROW EXECUTE FUNCTION expire_worker()
    """)
    final = {**match, "take": 1, "version": 5}
    assert first("match.move", final, b, status=409) == NOT_OWNER
    assert west("match.get", match, b) == saved
    assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == "0"
    assert sql("SELECT count(*) FROM keldryon.item_grants") == "0"
    assert info("first")["active"] == 1
    sql(
        "DROP TRIGGER expire_worker ON keldryon.wallet_ledger; DROP FUNCTION expire_worker()"
    )
    done = first("match.move", final, b)
    assert done["state"] == "finished" and done["winner_id"] == players[1]["id"]
    assert first("match.move", final, b, status=409) == {"error": "conflict"}
    recovery.rewards(west, a, b, done)
    assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == "1"
    idle = info("first")
    assert idle["active"] == idle["free"] == 0 and not idle["overdue"]
    assert first("match.route", match, a)["owner"] is None
    for _ in range(2):
        assert admin("drain", {**DRAIN, "seconds": 0})["free"] == 1


def check_takeover(game, process, first, west, plain, admin, info, players, lobby):
    a, b, c, _ = (p["token"] for p in players)
    assert west("queue.join", EAST, a)["state"] == "queued"
    match = key(west("queue.join", EAST, b))
    for t in (a, b):
        first("match.ready", {**match, "accept": True}, t)
    move = {**match, "version": 0, "take": 3}
    route = first("match.route", match, a)
    assert route["node"] == route["owner"] and route["epoch"] == 1
    with failover.node(worker(game, "second")) as (_, peer):
        busy = peer("lobby.start", lobby, c)
        assert info("second")["free"] == 0
        failover.stop(process, signal.SIGSTOP, monotonic())
        try:
            assert peer("match.move", move, a, status=409) == NOT_OWNER
            eventually(
                lambda: not info("first")["alive"], "Stopped worker stayed active"
            )
            assert info("first")["free"] == 0
            assert peer("match.route", match, b)["owner"] is None
            for wrong in (plain, west, peer):
                assert wrong("match.move", move, a, status=409) == NOT_OWNER
            assert peer("match.get", match, a)["version"] == 0
            peer("match.ready", {**busy, "accept": False}, c)
            assert peer("match.move", move, a)["version"] == 1
            takeover = peer("match.route", match, a)
            assert takeover["owner"] == takeover["node"] != route["owner"]
            assert takeover["epoch"] == 2 and info("second")["free"] == 0
            with failover.node(worker(game, "first")) as (_, replacement):
                fresh = info("first")
                assert fresh["generation"] == 2 and fresh["node"] != route["node"]
                process.send_signal(signal.SIGCONT)
                ready(first, 503)
                ready(replacement, 200)
                admin("drain", DRAIN, status=409)
                eventually(
                    lambda: info("first")["expires_at"] > fresh["expires_at"],
                    "No renewal",
                )
                assert info("first")["node"] == fresh["node"]
                assert info("first")["free"] == 1
                next_move = {**match, "version": 1, "take": 2}
                for wrong in (first, replacement):
                    assert wrong("match.move", next_move, b, status=409) == NOT_OWNER
                assert peer("match.move", next_move, b)["version"] == 2
                assert peer("match.route", match, b)["epoch"] == 2
                # Only the new incarnation may own a freshly allocated match.
                new = first("lobby.start", {**lobby, "region": "east"}, c)
                decline = {**new, "accept": False}
                assert first("match.ready", decline, c, status=409) == NOT_OWNER
                assert replacement("match.ready", decline, c)["state"] == "declined"
        finally:
            process.send_signal(signal.SIGCONT)
        assert not info("first")["alive"]
        assert info("first")["generation"] == 2 and info("first")["free"] == 0


def drill(folder, root, env):
    run, execute, game = recovery.cluster(folder, root, env, "placement")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "placement")
    admin_key = secrets.token_hex(32)
    game["KELDRYON_ADMIN_TOKEN"] = admin_key

    def sql(statement):
        return execute("placement", statement).decode()

    for _ in range(2):
        subprocess.run(
            [alpha.BINARY, "migrate"],
            env=game,
            capture_output=True,
            check=True,
            timeout=20,
        )
    for config in (
        dict(game, KELDRYON_NODE_REGION="east"),
        worker(game, "invalid.name"),
        dict(worker(game, "first"), KELDRYON_NODE_SLOTS="0"),
    ):
        rejected = subprocess.run(
            [alpha.BINARY], env=config, capture_output=True, timeout=10
        )
        assert rejected.returncode and not rejected.stdout
    with (
        failover.node(game) as (_, plain),
        failover.node(worker(game, "first")) as (process, first),
        failover.node(worker(game, "other", "west")) as (_, west),
    ):

        def admin(op, args, *, status=200):
            return west("admin." + op, args, admin_key, status=status)

        def info(name):
            return next(n for n in admin("nodes", {})["nodes"] if n["name"] == name)

        # A failed replacement cannot displace the still-listening owner.
        current = info("first")["node"]
        failed = subprocess.run(
            [alpha.BINARY],
            env=dict(worker(game, "first"), KELDRYON_PORT=str(first.args[0])),
            capture_output=True,
            timeout=10,
        )
        assert failed.returncode and b"bind failed" in failed.stderr
        assert info("first")["node"] == current, (
            "Failed bind displaced a healthy worker"
        )
        ready(first, 200)
        players = [
            west("auth.register", {"name": "test_" + secrets.token_hex(8)})
            for _ in range(4)
        ]
        a, b, c, d = (p["token"] for p in players)
        for op, args in (("nodes", {}), ("drain", DRAIN)):
            west("admin." + op, args, a, status=401)
        admin("drain", {**DRAIN, "seconds": -1}, status=400)
        # One simple-query message gives every statement exactly the same
        # statement_timestamp, including the one at the strict TTL boundary.
        assert (
            sql("""
            BEGIN;
            UPDATE keldryon.cluster_nodes SET expires_at=statement_timestamp() WHERE name='first';
            SELECT expires_at=statement_timestamp(),alive,free
              FROM keldryon.cluster_capacity WHERE name='first';
            ROLLBACK;
        """)
            == "t|f|0"
        )
        initial = info("first")
        assert initial["alive"] and initial["generation"] == 1 and initial["free"] == 1
        eventually(
            lambda: info("first")["expires_at"] > initial["expires_at"], "No heartbeat"
        )
        policy = admin("limit", {"revision": 0, "enabled": True, "cap_cents": 1100})
        admin("reserve", reservation(policy, "cluster", units=2))
        lobby = first("lobby.create", {"capacity": 2}, c)
        first("lobby.invite", {**lobby, "account_id": players[3]["id"]}, c)
        first("lobby.join", lobby, d)
        check_placement(first, west, admin, info, sql, players, lobby)
        check_drain(first, west, admin, info, sql, players, lobby)

        # A real wait on the queued player's account spans simulated node expiry.
        waiting = west("queue.join", {**EAST, "region": "west"}, a)
        result = while_blocked(
            sql,
            "game",
            f"PERFORM id FROM keldryon.accounts WHERE id={players[0]['id']} FOR UPDATE;",
            "UPDATE keldryon.cluster_nodes SET expires_at=clock_timestamp() WHERE name='other';",
            lambda: first(
                "queue.join", {**EAST, "region": "west"}, b, status=(200, 503)
            ),
        )
        assert result == NO_REGION
        assert west("match.current", {}, a) == waiting
        assert west("queue.cancel", {"queue_id": waiting["queue_id"]}, a)["cancelled"]
        assert not info("other")["alive"]
        ready(west, 503)
        with failover.node(worker(game, "other", "west")) as (_, live_west):
            check_takeover(
                game, process, first, live_west, plain, admin, info, players, lobby
            )
            assert admin("budget", {})["reserved_cents"] == 1100
            assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == "1"


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    postgres.require(len(sys.argv) == 1, "Usage: python3 tools/cluster.py")
    signal.signal(signal.SIGINT, failover.cancel)
    signal.signal(signal.SIGTERM, failover.cancel)
    try:
        postgres.disposable(drill)
        failover.check_cancelled()
        print("Cluster OK: heartbeat, regional placement, drain, recovery, one award")
    except KeyboardInterrupt:
        sys.exit("Cluster drill interrupted")
    except subprocess.CalledProcessError as error:
        sys.exit(f"{Path(error.cmd[0]).name} failed in cluster drill")
    except (OSError, subprocess.TimeoutExpired, json.JSONDecodeError):
        sys.exit("Cluster drill failed. Check the local build and PostgreSQL tools.")
