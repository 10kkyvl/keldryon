"""Check rule selection, atomic inventory grants and replay on the real API."""

from scenarios.game import race


def before_restart(sql, call, register):
    first, second, other = register(), register(), register()
    a, b, outsider = (p["token"] for p in (first, second, other))
    settings = {"region": "dual", "turn_seconds": 60}
    alternate = dict(settings, ruleset="stride")
    call("queue.join", dict(settings, ruleset="unknown"), a, status=400)
    call("queue.join", dict(settings, ruleset={"stride": None}), a, status=400)
    legacy = call("queue.join", settings, outsider)
    assert call("queue.join", alternate, a)["state"] == "queued"
    ready = call("queue.join", alternate, b)
    assert ready["state"] == "ready"
    assert call("match.current", {}, outsider) == legacy
    call("queue.cancel", {"queue_id": legacy["queue_id"]}, outsider)
    key = {"match_id": ready["match_id"]}
    assert call("match.rules", key, b) == {"ruleset": "stride"}
    call("match.rules", key, outsider, status=404)
    for token in (a, b):
        start = call("match.ready", dict(key, accept=True), token)
    command = dict(key, version=0, take=3)
    call("match.move", dict(command, player_id=first["id"]), b, status=400)
    call("match.move", dict(command, take=2), a, status=409)
    assert call("match.get", key, b) == start
    catalog = call("inventory.catalog", {}, a)["items"]
    assert {"item": "victory_pin", "title": "Victory pin"} in catalog
    call(
        "profile.put",
        {
            "owner_id": second["id"],
            "version": 0,
            "data": {"first_win": True, "victory_pin": 7},
        },
        b,
    )
    call("inventory.grant", {"item": "victory_pin"}, b, status=404)
    for token in (a, b):
        assert call("inventory.list", {}, token)["items"] == []
        assert call("inventory.history", {}, token)["grants"] == []
        assert call("wallet.get", {}, token) == {"coins": 0}
    for v, token in enumerate((a, b, a)):
        last = call("match.move", dict(command, version=v), token)
        assert last["remaining"] == 9 - 3 * v
    finish = dict(command, version=3)
    sql(
        "ALTER TABLE keldryon.item_grants ADD CONSTRAINT reject_grant CHECK (false) NOT VALID"
    )
    try:
        call("match.move", finish, b, status=400)
        assert call("match.get", key, b) == last
        assert call("wallet.history", {}, b)["items"] == []
        assert call("inventory.list", {}, b)["items"] == []
    finally:
        sql("ALTER TABLE keldryon.item_grants DROP CONSTRAINT reject_grant")
    attempts = race(lambda t: call("match.move", finish, t, status=(200, 409)), b, b)
    assert sum(r.get("winner_id") == second["id"] for r in attempts) == 1
    assert sum(r.get("error") == "conflict" for r in attempts) == 1
    assert call("inventory.list", {}, b)["items"] == [
        {"item": "victory_pin", "quantity": 1}
    ]
    call("inventory.list", {"account_id": second["id"]}, a, status=400)
    assert not call("inventory.list", {}, a)["items"]
    return a, b, finish


def after_restart(call, saved):
    other, token, finish = saved
    call("match.move", finish, token, status=409)
    assert call("wallet.get", {}, token)["coins"] == 10
    grants = call("inventory.history", {}, token)["grants"]
    assert len(grants) == 1
    assert grants[0] == {
        "item": "victory_pin",
        "quantity": 1,
        "achievement": "first_win",
        "match_id": finish["match_id"],
        "granted_at": grants[0]["granted_at"],
    }
    assert grants[0]["granted_at"] > 0
    # A subsequent win in a different game earns coins, but no second first-win item.
    settings = {"region": "dual", "turn_seconds": 60}
    assert call("queue.join", settings, other)["state"] == "queued"
    key = {"match_id": call("queue.join", settings, token)["match_id"]}
    assert call("match.rules", key, token) == {"ruleset": "sparks"}
    for actor in (other, token):
        call("match.ready", dict(key, accept=True), actor)
    for version, take in enumerate((3, 2, 3, 2, 1, 1)):
        call(
            "match.move",
            dict(key, version=version, take=take),
            token if version % 2 else other,
        )
    assert call("wallet.get", {}, token) == {"coins": 20}
    assert call("leaderboard.me", {}, token)["score"] == 2
    assert call("inventory.history", {}, token)["grants"] == grants
    assert call("inventory.list", {}, token)["items"] == [
        {"item": "victory_pin", "quantity": 1}
    ]
