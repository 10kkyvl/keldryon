"""Project-scoped grants and administrative history on two isolated games."""

import json
import secrets
import sys

import alpha
import postgres
import projects
from scenarios.budget import reservation
from scenarios.dispatch import start


def services(call, register, owner, other):
    def grant(role):
        return call("admin.grant", {"role": role}, owner)

    dispatch = grant("dispatcher")
    identity = grant("identity")
    player = register()
    proof = dict(subject=secrets.token_hex(16), purpose="link", target_id=player["id"])
    job, _ = start(call, register, "arena")
    target = dict(job, server="local")
    allocate, issue = "admin.allocate", "admin.identity_proof"
    for role, op, body in ((dispatch, allocate, target), (identity, issue, proof)):
        key = role["token"]
        other(op, body, key, status=401)
        for blocked in ("me", "staff", "incidents", "revoke", "limit", "drain", "rule"):
            call("admin." + blocked, {}, key, status=403)
        call("admin.grant", {"role": "operator"}, key, status=403)
        call("admin.revoke_staff", {"id": role["id"]}, key, status=403)
        call("server.started", job, key, status=401)
    call(allocate, target, identity["token"], status=403)
    call(issue, proof, dispatch["token"], status=403)
    ticket = call(allocate, target, dispatch["token"])
    call(allocate, target, dispatch["token"], status=409)
    signed = call(issue, proof, identity["token"])
    call(
        "auth.link",
        dict(provider="studio", proof=signed["proof"], secret=player["secret"]),
        player["token"],
    )
    login = dict(proof, purpose="login", target_id=None)
    rotated = grant("dispatcher")
    assert call("admin.revoke_staff", {"id": dispatch["id"]}, owner)["changed"]
    call(allocate, target, dispatch["token"], status=401)
    signed = call(issue, login, identity["token"])
    assert (
        call("auth.login_external", dict(provider="studio", proof=signed["proof"]))[
            "id"
        ]
        == player["id"]
    )
    replacement = grant("identity")
    assert call("admin.revoke_staff", {"id": identity["id"]}, owner)["changed"]
    call(issue, login, identity["token"], status=401)
    call(issue, login, replacement["token"])
    fresh, _ = start(call, register, "arena")
    call(allocate, dict(fresh, server="local"), rotated["token"])
    server = ticket["server_token"]
    call(allocate, target, server, status=401)
    call(issue, proof, server, status=401)
    call("server.started", fresh, server, status=401)
    assert call("server.started", job, server)["started"]
    report = dict(job, winner_id=ticket["first_id"], ticks=8, simulation_ns=400)
    for key in (rotated["token"], replacement["token"]):
        call("server.result", report, key, status=401)
    assert call("server.result", report, server)["recorded"]
    launch, _ = start(call, register, "arena")
    request = dict(
        launch, server="local", server_token="arena_" + secrets.token_hex(32)
    )
    call("admin.assign", request, replacement["token"], status=403)
    assert call("admin.assign", request, rotated["token"])["created"]
    cancel = dict(launch, server="local", action="cancel")
    call("admin.assignment", cancel, replacement["token"], status=403)
    assert call("admin.assignment", cancel, rotated["token"])["state"] == "cancelled"

    def history(action):
        page = call("admin.incidents", {"action": action}, owner)
        assert page["next"] is None
        for token in (
            owner,
            player["name"],
            proof["subject"],
            signed["proof"],
            ticket["first_ticket"],
            request["server_token"],
            server,
            identity["token"],
            dispatch["token"],
        ):
            assert token not in json.dumps(page)
        log = page["events"]
        assert len(log) % 2 == 0
        for end, begin in zip(log[::2], log[1::2]):
            assert end["action"] == action
            assert begin["outcome"] == "attempt"
            assert end["operation_id"] == begin["operation_id"]
            assert begin["created_at"] <= end["created_at"]
        return log[::2]

    assert [(e["role"], e["outcome"]) for e in history(allocate)] == [
        ("dispatcher", "ok"),
        ("dispatcher", "conflict"),
        ("dispatcher", "ok"),
        ("identity", "forbidden"),
    ]
    assert [(e["role"], e["outcome"]) for e in history(issue)] == [
        ("identity", "ok"),
        ("identity", "ok"),
        ("identity", "ok"),
        ("dispatcher", "forbidden"),
    ]
    assert [
        e["target_role"] for e in history("admin.revoke_staff") if e["outcome"] == "ok"
    ] == ["identity", "dispatcher"]


def history(call, register, owner, other, sql):
    read = "admin.incidents"
    staff = call("admin.grant", {"role": "operator"}, owner)
    operator = staff["token"]
    other(read, {}, operator, status=401)
    call("admin.statement", {}, operator, status=403)
    person = register()
    target = {"id": person["id"]}
    # Failure after session deletion must roll it back but retain the refusal.
    sql("ALTER TABLE keldryon.admin_events ADD CHECK (false) NOT VALID")
    call("admin.revoke", target, operator, status=400)
    assert call("auth.me", {}, person["token"])["id"] == person["id"]
    assert call(read, {}, operator)["events"][0]["outcome"] == "invalid_input"
    sql("ALTER TABLE keldryon.admin_events DROP CONSTRAINT admin_events_check")
    # Failure of the incident insert itself must prevent an unaudited change.
    sql(
        "ALTER TABLE keldryon.incidents ADD CONSTRAINT reject_event CHECK (false) NOT VALID"
    )
    call("admin.revoke", target, operator, status=400)
    assert call("auth.me", {}, person["token"])["id"] == person["id"]
    sql("ALTER TABLE keldryon.incidents DROP CONSTRAINT reject_event")
    assert call("admin.revoke", target, operator)["revoked"] == 1
    for i in range(26):
        call("admin.access", dict(target, disabled=i % 2 == 0), owner)
    node = dict(name="local", generation=1)
    assert call("admin.drain", dict(node, seconds=90), owner)["drain_until"]
    assert call("admin.nodes", {}, owner)["nodes"][0]["free"] == 0
    assert call("admin.drain", dict(node, seconds=0), owner)["drain_until"] is None
    limit = dict(enabled=True, revision=0, cap_cents=1100)
    budget = call("admin.limit", limit, owner)
    order = reservation(budget, secrets.token_hex(20))
    call("admin.reserve", order, owner)
    call("admin.limit", limit, owner, status=409)
    assert sql("SELECT count(*) FROM keldryon.admin_events") == b"27"
    assert sql("SELECT count(*) FROM keldryon.budget_events") == b"2"

    # Pin identical timestamps across page boundaries and both databases.
    when = 1735689600123
    sql(f"UPDATE keldryon.incidents SET created_at={when}")
    expected = json.loads(
        sql("SELECT json_agg(i ORDER BY id DESC) FROM keldryon.incidents i")
    )
    assert len(expected) > 100
    assert order["request_id"] not in json.dumps(expected)
    assert all(
        set(i)
        == {
            "id",
            "operation_id",
            "role",
            "target_role",
            "action",
            "created_at",
            "outcome",
        }
        for i in expected
    )
    events = []
    query = dict(from_ms=when, to_ms=when)
    while True:
        page = call(read, query, operator)
        assert page == call(read, query, owner)
        assert 1 <= len(page["events"]) <= 50
        events.extend(page["events"])
        assert len(events) <= len(expected)
        if page["next"] is None:
            break
        assert page["next"] == events[-1]["id"]
        query["after"] = page["next"]
    assert events == expected
    assert call(read, dict(from_ms=when + 1), operator)["events"] == []
    assert call(read, dict(to_ms=when - 1), operator)["events"] == []
    for op, count in (
        ("access", 26),
        ("revoke", 1),
        ("drain", 2),
        ("limit", 1),
        ("reserve", 1),
    ):
        successes = [
            e for e in events if e["action"] == "admin." + op and e["outcome"] == "ok"
        ]
        assert len(successes) == count
        query = dict(operation_id=successes[0]["operation_id"], action="admin." + op)
        pair = call(read, query, operator)["events"]
        assert pair[0] == successes[0] and len(pair) == 2
        assert (
            pair[1]["operation_id"] == query["operation_id"]
            and pair[1]["outcome"] == "attempt"
        )
    for invalid in (
        {"project": "other"},
        {"operation_id": "not-a-uuid"},
        {"from_ms": 2, "to_ms": 1},
        {"after": -1},
        {"to_ms": 2**53},
        {"action": "admin.me"},
    ):
        call(read, invalid, operator, status=400)
    for field in ("action", "operation_id", "after", "from_ms", "to_ms"):
        call(read, {field: None}, operator, status=400)
    assert call("admin.revoke_staff", {"id": staff["id"]}, owner)["changed"]
    call(read, query, operator, status=401)
    call(read, {"after": events[49]["id"]}, operator, status=401)
    return {e["operation_id"] for e in events}


def suite(folder, root, env):
    _, sql, game, _ = projects.provision(folder, root, env)
    left, right = game("first", projects.A), game("second", projects.B)
    for config in (left, right):
        config.update(
            KELDRYON_NODE_NAME="local",
            KELDRYON_NODE_REGION="test",
            KELDRYON_NODE_SLOTS="8",
        )
    with alpha.start(left) as (_, a, ra), alpha.start(right) as (_, b, rb):
        ids = []
        for call, register, config, other, database, user in (
            (a, ra, left, b, "first", projects.A),
            (b, rb, right, a, "second", projects.B),
        ):
            key = config["KELDRYON_ADMIN_TOKEN"]
            services(call, register, key, other)
            ids.append(
                history(
                    call, register, key, other, lambda stmt: sql(database, stmt, user)
                )
            )
        assert ids[0].isdisjoint(ids[1])
        print("Two games, service grants, rotation, revocation and server isolation OK")
        print(
            "Atomic refusal, access, node and budget history, equal timestamps and scoped export OK"
        )


if __name__ == "__main__":
    if not __debug__ or len(sys.argv) != 1:
        raise SystemExit("Run python3 -B tools/incidents.py without optimization")
    postgres.disposable(suite)
