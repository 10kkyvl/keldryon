"""Play hand-seeded knockout brackets on the HTTP server and disposable PostgreSQL 16."""

import alpha
from scenarios.game import race
from scenarios.waits import while_blocked
from seasons import check_on_postgres
from team_game import migrate


def enroll(call, players):
    owner = players[0]["token"]
    key = call("tournament.create", {"region": "test"}, owner)
    assert call("tournament.create", {"region": "test"}, owner) == key
    for p in reversed(players[1:]):
        assert call("tournament.join", key, p["token"]) == key
    assert call("tournament.join", key, owner) == key
    return key


def finish(call, match, first, second):
    for token in (first["token"], second["token"]):
        call("match.ready", dict(match, accept=True), token)
    for version, take in enumerate((3, 2, 3, 2, 1, 1)):
        done = call(
            "match.move",
            dict(match, version=version, take=take),
            (first, second)[version % 2]["token"],
        )
    assert done["state"] == "finished" and done["winner_id"] == second["id"]


def smoke(game, start):
    with start(game) as (_, call, register):
        players = [register() for _ in range(5)]
        owner = players[0]["token"]
        key = enroll(call, players[:4])
        call("tournament.start", key, owner)
        match = call("tournament.play", dict(key, slot=2), owner)
        observer = players[4]
        invite = dict(match, player_id=observer["id"])
        call("spectator.invite", invite, owner)
        assert call("spectator.get", match, observer["token"]) == dict(
            state="ready", version=0, remaining=12
        )
        call("spectator.revoke", invite, owner)
        finish(call, match, players[0], players[3])
        assert call("tournament.result", dict(key, slot=2, **match), owner) == dict(
            winner_id=players[3]["id"]
        )
        assert call("tournament.get", key, owner)["state"] == "running"
        assert any(
            item["account_id"] == players[3]["id"]
            for item in call("season.top", {"limit": 100}, owner)["items"]
        )
    print("Tournament match, invited spectator and season OK")


def pair(call, key, players, slot, left, right):
    first, second = players[left - 1], players[right - 1]
    a, b = first["token"], second["token"]
    actual = call("tournament.get", key, a)
    item = next(s for s in actual["slots"] if s["slot"] == slot)
    assert (item["first_id"], item["second_id"], item["state"]) == (
        first["id"],
        second["id"],
        "pending",
    )
    body = dict(key, slot=slot)
    m, other = race(lambda t: call("tournament.play", body, t), a, b)
    assert m == other
    receipt = dict(body, **m)
    call("tournament.result", receipt, a, status=409)
    call("tournament.result", dict(receipt, winner_id=first["id"]), a, status=400)
    finish(call, m, first, second)
    assert (
        race(lambda t: call("tournament.result", receipt, t), a, b)
        == [dict(winner_id=second["id"])] * 2
    )
    return receipt


def completed(call, sql, key, players, seed):
    final = call("tournament.get", key, players[0]["token"])
    assert (
        final["state"] == "finished" and final["winner_id"] == players[seed - 1]["id"]
    )
    played = [s for s in final["slots"] if s["match_id"] is not None]
    assert len(played) == len(players) - 1
    eliminated = set()
    for game in reversed(played):
        assert game["state"] == "won"
        assert not {game["first_id"], game["second_id"]} & eliminated
        eliminated.add(game["first_id"])
    assert eliminated == {p["id"] for p in players} - {final["winner_id"]}
    assert int(
        sql(
            "SELECT count(*) FROM keldryon.wallet_ledger JOIN keldryon.tournament_slots USING(match_id) "
            f"WHERE tournament_id={key['tournament_id']}"
        )
    ) == len(played)
    return final


def five(game, sql):
    with alpha.start(game) as (_, call, register):
        players = [register() for _ in range(5)]
        a, b, c, d, e = [p["token"] for p in players]
        stranger = register()["token"]
        key = enroll(call, players[:3])
        call("tournament.start", key, b, status=403)
        call("tournament.start", key, a, status=409)
        for token in (e, d):
            call("tournament.join", key, token)
        assert call("tournament.get", key, e)["state"] == "registration"
        call("tournament.start", key, a)
        first = call("tournament.get", key, c)
        call("tournament.start", key, a)
        assert call("tournament.get", key, a) == first
        call("tournament.get", key, stranger, status=404)
        call("tournament.join", key, stranger, status=409)
        assert first["players"] == [p["id"] for p in players]
        assert [(s["slot"], s["state"], s["winner_id"]) for s in first["slots"]] == [
            (3, "pending", None),
            (4, "bye", players[0]["id"]),
            (5, "pending", None),
            (6, "bye", players[1]["id"]),
            (7, "bye", players[2]["id"]),
        ]
        pending = dict(key, slot=5)
        call("tournament.play", pending, a, status=404)
        sql("UPDATE keldryon.budget_policy SET enabled=true")
        assert call("tournament.play", pending, e, status=429) == {
            "error": "capacity_full"
        }
        assert sql("SELECT count(*) FROM keldryon.matches") == "0"
        sql("UPDATE keldryon.budget_policy SET enabled=false")
        receipt = pair(call, key, players, 5, 4, 5)
        call("tournament.result", receipt, c, status=404)
        call("tournament.result", dict(receipt, slot=3), c, status=404)
    migrate(game)
    with alpha.start(game) as (_, call, _):
        assert call("tournament.result", receipt, d) == {"winner_id": players[4]["id"]}
        assert call("tournament.play", pending, d) == dict(match_id=receipt["match_id"])
        assert sql("SELECT count(*) FROM keldryon.matches") == "1"
        call("tournament.play", dict(key, slot=2), d, status=404)
        for args in ((2, 1, 5), (3, 2, 3), (1, 5, 3)):
            pair(call, key, players, *args)
        final = completed(call, sql, key, players, 3)
        assert sql("SELECT count(*) FROM keldryon.matches") == "4"
    with alpha.start(game) as (_, call, _):
        assert call("tournament.get", key, e) == final


def eight(game, sql):
    with alpha.start(game) as (_, call, register):
        players = [register() for _ in range(8)]
        key = enroll(call, players)
        call("tournament.join", key, register()["token"], status=409)
        call("tournament.start", key, players[0]["token"])
        for args in (
            (4, 1, 8),
            (5, 4, 5),
            (6, 2, 7),
            (7, 3, 6),
            (2, 8, 5),
            (3, 7, 6),
            (1, 5, 6),
        ):
            pair(call, key, players, *args)
        completed(call, sql, key, players, 6)
        assert sql("SELECT count(*) FROM keldryon.matches") == "11"


def absence(game, sql):
    with alpha.start(game) as (_, call, register):
        players = [register() for _ in range(4)]
        a, b, c, d = [p["token"] for p in players]
        key = enroll(call, players)
        call("tournament.start", key, a)
        tid = key["tournament_id"]
        # The pair expires during admission. Creating a match must roll back.
        denied = while_blocked(
            sql,
            "game",
            f"PERFORM id FROM keldryon.accounts WHERE id={players[3]['id']} FOR UPDATE;",
            f"UPDATE keldryon.tournament_slots SET deadline=clock_timestamp() WHERE tournament_id={tid} AND slot=2;",
            lambda: call("tournament.play", dict(key, slot=2), a, status=409),
        )
        assert denied == {"error": "conflict"}
        assert sql("SELECT count(*) FROM keldryon.matches") == "11"
        body = dict(key, slot=3)
        match = call("tournament.play", body, b)
        sql(
            f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={match['match_id']}"
        )
        call("tournament.result", dict(body, **match), b, status=409)
        call("match.ready", dict(match, accept=True), b, status=409)
        state = call("tournament.get", key, b)
        assert state["state"] == "no_winner" and state["winner_id"] is None
        assert [s["state"] for s in state["slots"]] == ["absent"] * 3
        assert call("tournament.get", key, c) == state
        key = enroll(call, players)
        call("tournament.start", key, a)
        match = call("tournament.play", dict(key, slot=2), d)
        call("match.ready", dict(match, accept=True), d)
        sql(
            f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={match['match_id']}"
        )
        pair(call, key, players, 3, 2, 3)
        match = call("tournament.play", dict(key, slot=1), c)
        for t in (d, c):
            call("match.ready", dict(match, accept=True), t)
        sql(
            f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={match['match_id']}"
        )
        call("tournament.result", dict(key, slot=1, **match), c, status=409)
        state = call("tournament.get", key, b)
        assert [s["state"] for s in state["slots"]] == ["walkover", "walkover", "won"]
        assert state["winner_id"] == players[2]["id"]
        assert call("wallet.get", {}, c) == {"coins": 10}
        assert call("wallet.get", {}, d) == {"coins": 0}


def exercise(game, sql):
    five(game, sql)
    eight(game, sql)
    absence(game, sql)
    print(
        "5/8-player brackets, restart, concurrent results, capacity, expiry and no-shows OK"
    )


if __name__ == "__main__":
    check_on_postgres(exercise)
