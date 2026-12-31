"""Exercise two isolated projects and recover one at its monthly limit."""

from concurrent.futures import ThreadPoolExecutor
import json
import secrets
import signal
import subprocess
import sys
import tempfile
import time

import alpha
import backup
import postgres
import recovery
from scenarios.budget import EXCEEDED, FULL, SHARED
from scenarios.game import race


A, B = backup.ROLE, "second_game"


def provision(folder, root, env):
    run, sql = backup.local_clients(folder, root, env)
    version = sql("postgres", "SHOW server_version_num", "bootstrap")
    postgres.require(int(version) // 10000 == 16, "Use PostgreSQL 16 for this drill")

    # Only the harness uses this private password file. No passwords in argv.
    passwords = {role: secrets.token_hex(32) for role in ("bootstrap", A, B)}
    with tempfile.NamedTemporaryFile(dir=root, delete=False) as credentials:
        for role, password in passwords.items():
            credentials.write(f"*:*:*:{role}:{password}\n".encode())
    with tempfile.TemporaryFile(dir=root) as commands:
        for role, password in passwords.items():
            action = "ALTER" if role == "bootstrap" else "CREATE"
            commands.write(
                f"{action} ROLE {role} LOGIN PASSWORD '{password}';\n".encode()
            )
        commands.seek(0)
        run(
            "psql",
            "-Xqw",
            "-v",
            "ON_ERROR_STOP=1",
            "-U",
            "bootstrap",
            "-d",
            "postgres",
            stdin=commands,
        )

    # Switch the disposable cluster from local trust to password authentication.
    (root / "data" / "pg_hba.conf").write_text("local all all scram-sha-256\n")
    assert sql("postgres", "SELECT pg_reload_conf()", "bootstrap") == b"t"
    deadline = time.monotonic() + 5
    while True:
        try:
            sql("postgres", "SELECT 1", "bootstrap")
        except subprocess.CalledProcessError:
            break
        postgres.require(
            time.monotonic() < deadline, "Password authentication inactive"
        )

    run, sql = backup.local_clients(
        folder, root, dict(env, PGPASSFILE=credentials.name)
    )
    sql(
        "postgres",
        "REVOKE CONNECT ON DATABASE postgres, template1 FROM PUBLIC",
        "bootstrap",
    )

    def game(database, role):
        return dict(
            env,
            KELDRYON_HOST="127.0.0.1",
            KELDRYON_PORT="0",
            KELDRYON_DATABASE_URL=(
                f"host={root} port={postgres.PORT} dbname={database} "
                f"user={role} password={passwords[role]}"
            ),
            KELDRYON_ADMIN_TOKEN=secrets.token_hex(32),
        )

    def isolate(database, owner, other):
        sql(
            "postgres",
            f"REVOKE CONNECT ON DATABASE {database} FROM PUBLIC",
            "bootstrap",
        )
        assert sql(database, "SELECT current_user", owner) == owner.encode()
        assert (
            sql(
                "postgres",
                f"SELECT has_database_privilege('{other}', '{database}', 'CONNECT')",
                "bootstrap",
            )
            == b"f"
        )
        for role, password, reason in (
            (owner, passwords[other], b"password authentication failed"),
            (other, passwords[other], b"permission denied for database"),
        ):
            probe = subprocess.run(
                [
                    folder / "psql",
                    "-Xqw",
                    "-h",
                    root,
                    "-p",
                    postgres.PORT,
                    "-U",
                    role,
                    "-d",
                    database,
                    "-c",
                    "SELECT 1",
                ],
                cwd=root,
                env=dict(env, PGPASSWORD=password),
                capture_output=True,
                timeout=10,
            )
            assert probe.returncode == 2 and reason in probe.stderr

    for database, owner, other in (("first", A, B), ("second", B, A)):
        run("createdb", "-w", "-U", "bootstrap", "--owner", owner, database)
        isolate(database, owner, other)
        subprocess.run(
            [alpha.BINARY, "migrate"],
            env=game(database, owner),
            capture_output=True,
            check=True,
            timeout=20,
        )
    return run, sql, game, isolate


def statement(call, key, expected):
    events, body = [], {}
    while True:
        page = call("admin.statement", body, key)
        assert 0 < len(page["events"]) <= 50
        assert len(events) + len(page["events"]) <= expected
        for event in page["events"]:
            assert not events or event["id"] > events[-1]["id"]
            assert 0 <= event["reserved_cents"] <= event["cap_cents"]
            events.append(event)
        if page["next"] is None:
            assert len(events) == expected > 50
            return events
        assert len(page["events"]) == 50 and page["next"] == events[-1]["id"]
        body = {"after": page["next"]}


def reserve(nodes, key, count, allocation, price):
    left, right = nodes
    quote = left("admin.quote", allocation, key)
    assert quote["total_cents"] == price and quote["slots"] == 1
    cap = count * price
    policy = left(
        "admin.limit", {"enabled": True, "revision": 0, "cap_cents": cap}, key
    )
    assert policy["revision"] == 1 and policy["reserved_cents"] == 0
    base = dict(
        revision=1, period=policy["period"], allocation=allocation, expected_cents=price
    )

    # Reuse IDs across projects. Four orders and their retries race for one block.
    receipts = []
    for i in range(count - 1):
        order = dict(base, request_id=f"block-{i}")
        receipts.append(nodes[i % 2]("admin.reserve", order, key))

    def buy(i):
        order = dict(base, request_id=f"last-{i // 2}")
        return nodes[i % 2]("admin.reserve", order, key, status=(200, 409))

    results = race(buy, *range(8))
    assert results[::2] == results[1::2] and results.count(EXCEEDED) == 6
    (receipt,) = [r for r in results[::2] if r != EXCEEDED]
    receipts.append(receipt)
    events = statement(right, key, count + 1)
    assert events[0]["kind"] == "limit"
    for i, (event, result) in enumerate(zip(events[1:], receipts, strict=True), 1):
        assert result == {
            "id": event["id"],
            "request_id": event["request_id"],
            "period": policy["period"],
            "amount_cents": price,
            "slots_added": 1,
        }
        assert event["kind"] == "reserve" and event["delta_cents"] == price
        assert event["reserved_cents"] == i * price and event["slots"] == i
        assert event["details"] == {"allocation": allocation, "quote": quote}
    budget = dict(
        policy, reserved_cents=cap, remaining_cents=0, slots=count, threshold=100
    )
    assert left("admin.budget", {}, key) == right("admin.budget", {}, key) == budget
    return budget, events, dict(base, request_id=receipt["request_id"]), receipt


def fill(nodes, register, slots):
    for i in range(slots - 1):
        recovery.begin(nodes[i % 2], register()["token"], register()["token"])

    # Contend for the final slot with four unrelated pairs.
    pairs = [(register(), register()) for _ in range(4)]
    rules = [{"region": f"pair-{i}", "turn_seconds": 300} for i in range(4)]
    for i, (player, _) in enumerate(pairs):
        assert (
            nodes[i % 2]("queue.join", rules[i], player["token"])["state"] == "queued"
        )

    def join(i):
        return nodes[i % 2](
            "queue.join", rules[i], pairs[i][1]["token"], status=(200, 429)
        )

    results = race(join, *range(4))
    assert results.count(FULL) == 3
    winner = next(i for i, r in enumerate(results) if r != FULL)
    assert results[winner]["state"] == "ready"
    match = {"match_id": results[winner]["match_id"]}
    a, b = pairs[winner]
    call = nodes[winner % 2]
    for player in (a, b):
        ready = call("match.ready", dict(match, accept=True), player["token"])
    assert ready["state"] == "playing"
    move = call("match.move", dict(match, version=0, take=3), a["token"])
    blocked = results.index(FULL)
    assert join(blocked) == FULL
    return a, b, move, rules[blocked], pairs[blocked][1]


def load(nodes, register, key, count, allocation, price):
    budget, events, order, receipt = reserve(nodes, key, count, allocation, price)
    players = fill(nodes, register, count)
    budget["active"] = count
    for call in nodes:
        assert call("admin.budget", {}, key) == budget
        assert call("admin.overview", {}, key)["playing"] == count
    return budget, events, order, receipt, players


def verify(call, key, snapshot):
    budget, events, order, receipt, players = snapshot
    assert call("admin.overview", {}, key)["sessions"] == 0
    assert call("admin.reserve", order, key) == receipt
    assert (
        call("admin.reserve", dict(order, request_id="extra"), key, status=409)
        == EXCEEDED
    )
    assert call("admin.budget", {}, key) == budget
    assert statement(call, key, len(events)) == events
    a, b, move, rule, blocked = players
    first, second, waiting = (recovery.sign_in(call, p) for p in (a, b, blocked))
    assert call("queue.join", rule, waiting, status=429) == FULL
    recovery.finish(call, first, second, move)
    assert call("admin.budget", {}, key) == dict(budget, active=budget["active"] - 1)
    assert call("queue.join", rule, waiting)["state"] == "ready"
    assert call("admin.budget", {}, key) == budget


def drill(folder, root, env):
    run, sql, game, isolate = provision(folder, root, env)
    first, second = game("first", A), game("second", B)
    key_a, key_b = (g["KELDRYON_ADMIN_TOKEN"] for g in (first, second))
    with (
        alpha.start(second) as (_, other, register_b),
        alpha.start(first) as (_, left, register_a),
        alpha.start(first) as (_, right, _),
        ThreadPoolExecutor(2) as pool,
        tempfile.NamedTemporaryFile(mode="w", dir=root, delete=False) as export,
    ):
        a = register_a()
        b = other("auth.register", {"name": a["name"]})
        for call, own, foreign, wrong_key in (
            (right, a, b, key_b),
            (other, b, a, key_a),
        ):
            assert call("auth.me", {}, own["token"])["id"] == own["id"]
            assert (
                call("auth.login", {"name": own["name"], "secret": own["secret"]})["id"]
                == own["id"]
            )
            call("auth.me", {}, foreign["token"], status=401)
            call(
                "auth.login",
                {"name": foreign["name"], "secret": foreign["secret"]},
                status=401,
            )
            call("admin.statement", {}, wrong_key, status=401)
            call(
                "admin.limit",
                {"revision": 0, "enabled": True, "cap_cents": 1},
                wrong_key,
                status=401,
            )
        print("Database roles, operator keys and player isolation OK", flush=True)
        project_a = pool.submit(load, (left, right), register_a, key_a, 50, SHARED, 550)
        project_b = pool.submit(
            load,
            (other, other),
            register_b,
            key_b,
            52,
            dict(SHARED, ha=True, storage_gib=1),
            1108,
        )
        budget, events, order, receipt, players = project_a.result()
        budget_b, events_b, *_ = project_b.result()
        assert statement(other, key_b, len(events_b)) == events_b
        assert other("admin.budget", {}, key_b) == budget_b
        assert statement(left, key_a, len(events)) == events
        assert left("admin.budget", {}, key_a) == budget
        json.dump(events, export)
        print("Concurrent reservations and matches at both caps OK", flush=True)

    archive = root / "project.dump"
    assert int(sql("first", "SELECT count(*) FROM keldryon.sessions")) > 0
    backup.dump(run, archive, "first")
    assert archive.stat().st_mode & 0o077 == 0

    def restore_client(tool, *args, **kwargs):
        result = run(tool, *args, **kwargs)
        if tool == "createdb":
            # Apply database ACLs before pg_restore imports any project data.
            isolate("recovered", A, B)
        return result

    backup.restore(restore_client, archive, "recovered", "bootstrap")
    assert sql("recovered", "SELECT count(*) FROM keldryon.sessions") == b"0"
    restored = game("recovered", A)
    with alpha.start(restored) as (_, call, _):
        for key in (key_a, key_b):
            call("admin.budget", {}, key, status=401)
        with open(export.name) as source:
            snapshot = budget, json.load(source), order, receipt, players
        verify(call, restored["KELDRYON_ADMIN_TOKEN"], snapshot)


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    postgres.require(len(sys.argv) == 1, "Usage: python3 tools/projects.py")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        postgres.disposable(drill)
        print("Project restore, complete statement, session reset and slot reuse OK")
    except (Exception, KeyboardInterrupt) as error:
        sys.exit(f"Project drill aborted: {type(error).__name__}")
