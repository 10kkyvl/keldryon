"""Invite, bind and remove viewers without giving them a match seat or a reward."""

import secrets

import alpha
from scenarios.budget import reservation
from scenarios.game import FAST, IDLE, race
from seasons import check_on_postgres


def login(call, player):
    return call("auth.login", dict(name=player["name"], secret=player["secret"]))[
        "token"
    ]


def pair(call, a, b, ruleset="sparks"):
    for t in (a, b):
        match = call("queue.join", dict(FAST, ruleset=ruleset), t)
    assert match["state"] == "ready"
    return dict(match_id=match["match_id"])


def exercise(game, sql):
    owner = secrets.token_hex(32)
    game = dict(game, KELDRYON_ADMIN_TOKEN=owner)
    with alpha.start(game) as (_, call, register):
        policy = call(
            "admin.limit", dict(revision=0, enabled=True, cap_cents=550), owner
        )
        call("admin.reserve", reservation(policy, "one"), owner)
        first, second, observer, other, extra = [register() for _ in range(5)]
        a, b, c, d, e = [p["token"] for p in (first, second, observer, other, extra)]
        key = pair(call, a, b)
        before = call("match.get", key, a)
        budget = call("admin.budget", {}, owner)
        assert budget["active"] == budget["slots"] == 1
        invite = dict(key, player_id=observer["id"])
        alt = dict(key, player_id=other["id"])
        spare = dict(key, player_id=extra["id"])
        ready = dict(state="ready", version=0, remaining=12)
        for token in (None, c):
            call("spectator.get", key, token, status=401 if token is None else 404)
        for op in ("spectator.invite", "spectator.revoke"):
            call(op, invite, d, status=404)
            call(op, dict(key, player_id=first["id"]), b, status=404)
            call(op, dict(invite, expires_at=1), a, status=400)
        tick = call("spectator.invite", invite, a)
        assert call("spectator.invite", invite, b) == tick
        assert call("spectator.get", key, c) == ready
        call("spectator.get", key, d, status=404)
        call("spectator.get", dict(key, player_id=observer["id"]), c, status=400)
        results = race(
            lambda body: call("spectator.invite", body, b, status=(200, 409)),
            alt,
            spare,
        )
        assert results.count({"error": "conflict"}) == 1
        granted = spare if "error" in results[0] else alt
        assert call("spectator.revoke", granted, a) == {"revoked": True}
        assert call("spectator.revoke", granted, a) == {"revoked": False}
        call("spectator.invite", alt, b)
        assert call("spectator.get", key, d) == ready
        assert call("match.current", {}, c) == IDLE
        call("match.ready", dict(key, accept=True), c, status=404)
        for op in ("match.get", "match.rules", "match.revision", "match.route"):
            call(op, key, c, status=404)
        assert call("match.get", key, a) == before
        assert call("match.route", key, b)["epoch"] == 0
        assert call("admin.budget", {}, owner) == budget

        # The first view consumes the invitation for all other sessions.
        new = login(call, observer)
        call("spectator.get", key, new, status=404)
        current = next(
            s["id"] for s in call("auth.sessions", {}, c)["sessions"] if s["current"]
        )
        assert call("auth.revoke", dict(id=current), new) == {"revoked": True}
        call("spectator.get", key, c, status=401)
        call("spectator.get", key, new, status=404)
        call("spectator.invite", invite, b)
        assert call("spectator.get", key, new) == ready
        for token in (a, b):
            call("match.ready", dict(key, accept=True), token)
        assert call("spectator.get", key, new) == dict(ready, state="playing")
        call("match.move", dict(key, version=0, take=3), new, status=404)
        assert call("match.get", key, b)["version"] == 0
        call("match.move", dict(key, version=0, take=3), a)
        playing = dict(state="playing", version=1, remaining=9)
        assert call("spectator.get", key, new) == playing
        assert call("spectator.revoke", invite, a)["revoked"]
        call("spectator.get", key, new, status=404)
        assert call("spectator.get", key, d) == playing
        call("spectator.invite", spare, a)
        sql(
            f"UPDATE keldryon.spectator_invites SET expires_at=clock_timestamp() WHERE account_id={extra['id']}"
        )
        call("spectator.get", key, e, status=404)

    with alpha.start(game) as (_, call, _):
        call("spectator.get", key, new, status=404)
        call("spectator.get", key, login(call, observer), status=404)
        call("spectator.get", key, e, status=404)
        call("spectator.get", key, login(call, extra), status=404)
        assert call("spectator.get", key, d) == playing
        # An unopened invitation cannot be claimed after the final turn.
        call("spectator.invite", spare, a)
        assert call("admin.budget", {}, owner) == budget
        for version, take in enumerate((2, 3, 2, 1, 1), 1):
            result = call(
                "match.move", dict(key, version=version, take=take), (a, b)[version % 2]
            )
        assert (result["first_id"], result["second_id"], result["winner_id"]) == (
            first["id"],
            second["id"],
            second["id"],
        )
        assert call("spectator.get", key, d) == dict(
            state="finished", version=6, remaining=0
        )
        call("spectator.get", key, e, status=404)
        call("spectator.invite", invite, a, status=409)
        assert call("spectator.revoke", alt, b)["revoked"]
        call("spectator.get", key, d, status=404)
        assert call("admin.budget", {}, owner) == dict(budget, active=0)
        assert call("wallet.get", {}, b) == {"coins": 10}
        for token in (a, new, d, e):
            assert call("wallet.get", {}, token) == {"coins": 0}
            assert call("inventory.list", {}, token) == {"items": []}
        assert sql("SELECT account_id FROM keldryon.wallet_ledger") == str(second["id"])

        matched = pair(call, a, b, "stride")
        call("spectator.invite", dict(matched, player_id=observer["id"]), a, status=409)
        call("match.ready", dict(matched, accept=False), a)
        call("admin.rule", dict(ruleset="sparks", action="activate", revision=2), owner)
        matched = pair(call, a, b)
        call("spectator.invite", dict(matched, player_id=observer["id"]), a, status=409)
        call("match.ready", dict(matched, accept=False), a)
        call("admin.rule", dict(ruleset="sparks", action="activate", revision=1), owner)
        matched = pair(call, a, b)
        call("spectator.invite", dict(matched, player_id=observer["id"]), a)
        claims = race(
            lambda t: call("spectator.get", matched, t, status=(200, 404)),
            new,
            login(call, observer),
        )
        assert claims.count(ready) == claims.count({"error": "not_found"}) == 1
        call("match.ready", dict(matched, accept=False), a)
        call("spectator.get", matched, new, status=404)
    print(
        "Spectator projection, two seats, session binding, revocation, expiry, restart and settlement OK"
    )


if __name__ == "__main__":
    check_on_postgres(exercise)
