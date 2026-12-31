"""Check matchmaking, reconnects and authoritative turns on the loopback API."""

from concurrent.futures import ThreadPoolExecutor
import re
from threading import Barrier


FAST = {"region": "duel-1", "turn_seconds": 60}
IDLE = {
    "state": "idle",
    "match_id": None,
    "queue_id": None,
    "region": None,
    "turn_seconds": None,
    "expires_at": None,
}


def race(action, *tokens):
    barrier = Barrier(len(tokens))

    def run_together(token):
        barrier.wait(timeout=5)
        return action(token)

    with ThreadPoolExecutor(max_workers=len(tokens)) as pool:
        return list(pool.map(run_together, tokens))


def run(call, register):
    first, second, other = register(), register(), register()
    a, b, c = first["token"], second["token"], other["token"]

    def current(token):
        return call("match.current", {}, token)

    def cancel(token, ticket):
        key = {"queue_id": ticket["queue_id"]}
        return call("queue.cancel", key, token)["cancelled"]

    call("match.current", {}, status=401)
    call("match.current", {"id": first["id"]}, c, status=400)
    for region in ("", "A", "3abc", "x y", "a" * 17, "я"):
        call("queue.join", {**FAST, "region": region}, a, status=400)
    call("queue.join", {**FAST, "turn_seconds": 1}, a, status=400)
    call("queue.join", {**FAST, "wins": 1}, a, status=400)
    for gap in (-1, None, True, 2**53):
        call("queue.join", {**FAST, "max_win_gap": gap}, a, status=400)
    for n in (0, -1, 2**53):
        call("match.get", {"match_id": n}, a, status=400)
        call("match.route", {"match_id": n}, a, status=400)
        call("queue.cancel", {"queue_id": n}, a, status=400)
    assert current(a) == IDLE
    waiting = call("queue.join", FAST, a)
    assert waiting == current(a) and waiting["state"] == "queued"
    assert waiting["region"] == FAST["region"] and waiting["turn_seconds"] == 60
    call("queue.join", FAST, a, status=409)
    assert not cancel(c, waiting)
    elsewhere = call("queue.join", {**FAST, "region": "duel-2"}, b)
    slower = call("queue.join", {**FAST, "turn_seconds": 300}, c)
    assert elsewhere["state"] == slower["state"] == "queued"
    assert current(a) == waiting
    assert cancel(b, elsewhere) and not cancel(b, elsewhere)
    assert cancel(c, slower)

    # Two contenders for a single ticket can only produce one match.
    results = race(lambda token: call("queue.join", FAST, token), b, c)
    assert sorted(r["state"] for r in results) == ["queued", "ready"]
    matched, unmatched = (b, c) if results[0]["state"] == "ready" else (c, b)
    assert current(a) == current(matched)
    assert not cancel(a, waiting)
    assert cancel(unmatched, current(unmatched))
    refused = {"match_id": current(a)["match_id"]}
    declined = call("match.ready", {**refused, "accept": False}, matched)
    assert declined["state"] == "declined" and declined["winner_id"] is None
    assert call("match.get", refused, a) == declined
    call("match.ready", {**refused, "accept": True}, a, status=409)
    assert current(a) == current(matched) == IDLE

    new_ticket = call("queue.join", FAST, a)
    assert not cancel(a, waiting) and current(a) == new_ticket
    pair = call("queue.join", FAST, b)
    assert pair["state"] == "ready" and pair == current(a)
    key = {"match_id": pair["match_id"]}
    accept = {**key, "accept": True}
    move = {**key, "version": 0, "take": 3}
    call("match.route", key, status=401)
    call("match.route", {**key, "node": "forged"}, a, status=400)
    for op, body in (
        ("match.get", key),
        ("match.route", key),
        ("match.ready", accept),
        ("match.move", move),
    ):
        assert call(op, body, c, status=404) == {"error": "not_found"}
    call("match.move", move, a, status=409)
    empty = call("match.route", key, a)
    node = empty["node"]
    assert re.fullmatch("[0-9a-f]{32}", node) and node not in (a, b, c)
    assert empty == {"node": node, "owner": None, "epoch": 0, "expires_at": None}
    assert call("match.route", key, b) == empty
    call("queue.join", FAST, a, status=409)
    one = call("match.ready", accept, a)
    assert one["first_ready"] and not one["second_ready"]
    assert one["state"] == "ready" and one["expires_at"] == pair["expires_at"]
    route = call("match.route", key, b)
    assert route["owner"] == node and route["epoch"] == 1
    assert 0 < route["expires_at"] < one["expires_at"]
    call("match.route", key, c, status=404)
    call("match.ready", {**accept, "epoch": 1}, a, status=400)
    call("match.move", {**move, "owner": node}, a, status=400)
    assert call("match.ready", accept, a) == one
    renewed = call("match.route", key, a)
    assert renewed["epoch"] == 1 and renewed["expires_at"] >= route["expires_at"]
    call("match.move", move, a, status=409)
    game = call("match.ready", accept, b)
    assert game["first_id"] == game["turn_id"] == first["id"]
    assert game["second_id"] == second["id"] and game["state"] == "playing"
    assert game["version"] == game["last_take"] == 0 and game["remaining"] == 12
    assert game["expires_at"] > pair["expires_at"]
    call("match.ready", accept, a, status=409)
    call("queue.join", FAST, b, status=409)
    call("match.move", move, b, status=409)
    for take in (0, 4, 1.5, True):
        call("match.move", {**move, "take": take}, a, status=400)
    for field in ("winner_id", "actor", "points", "remaining"):
        call("match.move", {**move, field: first["id"]}, a, status=400)
    assert call("match.get", key, b) == game

    game = call("match.move", move, a)
    assert game["remaining"] == 9 and game["turn_id"] == second["id"]
    call("match.move", {**move, "version": 1}, b, status=409)
    call("match.move", {**move, "take": 2}, b, status=409)
    credentials = {"name": second["name"], "secret": second["secret"]}
    logged_in = call("auth.login", credentials)["token"]
    assert current(logged_in) == current(a)
    assert call("match.get", key, logged_in) == game

    for version, token, take in [(1, logged_in, 2), (2, a, 3), (3, b, 2), (4, a, 1)]:
        body = {**key, "version": version, "take": take}
        game = call("match.move", body, token)
        assert game["version"] == version + 1 and game["last_take"] == take
    assert game["remaining"] == 1 and game["winner_id"] is None
    final = {**key, "version": 5, "take": 1}
    call("match.move", {**final, "take": 2}, b, status=409)
    results = race(
        lambda token: call("match.move", final, token, status=(200, 409)), b, logged_in
    )
    done = call("match.get", key, a)
    assert done in results and {"error": "conflict"} in results
    assert done["version"] == 6 and done["state"] == "finished"
    assert done["remaining"] == 0 and done["winner_id"] == second["id"]
    assert done["turn_id"] is None and done["expires_at"] is None
    call("match.move", final, b, status=409)
    assert current(a) == current(b) == IDLE
    assert call("wallet.get", {}, b) == {"coins": 10}
    assert call("wallet.get", {}, a) == {"coins": 0}
    assert call("leaderboard.me", {}, b)["score"] == 1
    assert [r["match_id"] for r in call("wallet.history", {}, b)["items"]] == [
        key["match_id"]
    ]

    # A one-win gap must fit both players' preferences in either arrival order.
    exact = {**FAST, "max_win_gap": 0}
    for first_token, first_rule, second_token, second_rule in (
        (b, exact, a, FAST),
        (a, FAST, b, exact),
    ):
        ticket = call("queue.join", first_rule, first_token)
        waiting = call("queue.join", second_rule, second_token)
        assert waiting["state"] == "queued"
        assert cancel(first_token, ticket) and cancel(second_token, waiting)
    call("queue.join", {**FAST, "max_win_gap": 1}, a)
    pair = call("queue.join", {**FAST, "max_win_gap": 1}, b)
    assert pair["state"] == "ready"
    call("match.ready", {"match_id": pair["match_id"], "accept": False}, a)


def check_expiry(sql, call, register):
    a, b = register()["token"], register()["token"]
    banned = register()
    call("queue.join", FAST, banned["token"])
    sql(f"UPDATE keldryon.accounts SET disabled = true WHERE id = {banned['id']}")
    ticket = call("queue.join", FAST, a)
    assert ticket["state"] == "queued"
    assert sql(
        f"SELECT count(*) FROM keldryon.game_queue WHERE account_id = {banned['id']}"
    ) == "0"
    sql(
        "UPDATE keldryon.game_queue SET deadline = statement_timestamp() "
        f"WHERE queue_id = {ticket['queue_id']}"
    )
    assert call("match.current", {}, a) == IDLE
    assert call("queue.join", FAST, b)["state"] == "queued"
    key = {"match_id": call("queue.join", FAST, a)["match_id"]}
    accept = {**key, "accept": True}
    call("match.ready", accept, a)
    sql(
        "UPDATE keldryon.matches SET deadline = statement_timestamp() "
        f"WHERE match_id = {key['match_id']}"
    )
    call("match.ready", accept, b, status=409)
    assert call("match.get", key, b)["state"] == "expired"
    assert call("match.current", {}, a) == IDLE

    def start():
        call("queue.join", FAST, a)
        key = {"match_id": call("queue.join", FAST, b)["match_id"]}
        states = race(
            lambda token: call("match.ready", {**key, "accept": True}, token), a, b
        )
        assert sorted(row["state"] for row in states) == ["playing", "ready"]
        return key

    key = start()
    sql(
        "UPDATE keldryon.matches SET deadline = statement_timestamp() "
        f"WHERE match_id = {key['match_id']}"
    )
    call("match.move", {**key, "version": 0, "take": 1}, a, status=409)
    assert call("match.get", key, a)["state"] == "expired"
    assert call("wallet.get", {}, b) == {"coins": 0}

    # Make the ledger refuse this award. Even the winning move must roll back.
    key = start()
    for version, take in enumerate((3, 2, 3, 1)):
        body = {**key, "version": version, "take": take}
        call("match.move", body, (a, b)[version % 2])
    before = call("match.get", key, b)
    active = call("match.route", key, b)
    assert active["owner"] == active["node"]
    sql(
        "UPDATE keldryon.match_leases SET expires_at = statement_timestamp() "
        f"WHERE match_id = {key['match_id']}"
    )
    expired = {**active, "owner": None, "expires_at": None}
    assert call("match.route", key, a) == expired
    final = {**key, "version": 4, "take": 3}
    call("match.move", {**final, "version": 3}, a, status=409)
    assert call("match.route", key, b) == expired
    sql(
        "ALTER TABLE keldryon.wallet_ledger ADD CONSTRAINT test_reject_award "
        f"CHECK (match_id <> {key['match_id']})"
    )
    try:
        call("match.move", final, a, status=400)
        assert call("match.get", key, b) == before
        assert call("match.route", key, b) == expired
        assert call("wallet.get", {}, a) == {"coins": 0}
    finally:
        sql("ALTER TABLE keldryon.wallet_ledger DROP CONSTRAINT test_reject_award")

    # Simulate losing the fence during the award without a timing race.
    sql("""
        CREATE FUNCTION keldryon.test_fence() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            UPDATE keldryon.match_leases SET epoch = epoch + 1
            WHERE match_id = NEW.match_id;
            RETURN NEW;
        END;
        $$;
        CREATE TRIGGER test_fence AFTER INSERT ON keldryon.wallet_ledger
        FOR EACH ROW EXECUTE FUNCTION keldryon.test_fence();
    """)
    try:
        assert call("match.move", final, a, status=409) == {"error": "not_owner"}
        assert call("match.get", key, b) == before
        assert call("match.route", key, b) == expired
        assert call("wallet.get", {}, a) == {"coins": 0}
    finally:
        sql("DROP TRIGGER test_fence ON keldryon.wallet_ledger")
        sql("DROP FUNCTION keldryon.test_fence()")
    assert call("match.move", final, a)["state"] == "finished"
    assert call("match.route", key, b)["epoch"] == active["epoch"] + 1
    assert call("wallet.get", {}, a) == {"coins": 10}

    # Saturate the waiting list with synthetic, incompatible requests.
    sql("""
        WITH players AS (
            INSERT INTO keldryon.accounts(name)
            SELECT 'capacity_' || n FROM generate_series(1, 512) n
            RETURNING id
        )
        INSERT INTO keldryon.game_queue(account_id, region, turn_seconds, wins, max_win_gap)
        SELECT id, 'test', 60, id, 0 FROM players
    """)
    try:
        assert call("queue.join", FAST, b, status=429) == {"error": "queue_full"}
        assert call("match.current", {}, b) == IDLE
    finally:
        sql(
            "DELETE FROM keldryon.accounts WHERE name IN "
            "(SELECT 'capacity_' || n FROM generate_series(1, 512) n)"
        )
