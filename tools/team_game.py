"""Four independent HTTP accounts play, reconnect and settle on disposable PostgreSQL 16."""

import json
import signal
import socket
import subprocess
from time import monotonic_ns

import alpha
import backup
import postgres
import recovery
from scenarios.game import race
from scenarios.waits import while_blocked


def confirm(call, pair):
    owner, member = pair
    a, b = owner["token"], member["token"]
    party = call("party.get", {}, a)
    ticket = dict(party_id=party["party_id"], revision=party["revision"], region="test")
    for token in (a, b):
        call(
            "party.confirm",
            dict(party_id=ticket["party_id"], revision=ticket["revision"], ready=True),
            token,
        )
    return ticket


def prepare(call, pair):
    owner, member = pair
    a, b = owner["token"], member["token"]
    call("friend.request", {"player_id": member["id"]}, a)
    call("friend.accept", {"player_id": owner["id"]}, b)
    party = call("party.create", {"capacity": 2}, a)
    call("party.invite", dict(party, player_id=member["id"]), a)
    call("party.accept", party, b)
    return confirm(call, pair)


def pair_up(call, tokens, tickets):
    first = call("team.join", tickets[0], tokens[0])
    assert first["state"] == "queued"
    assert call("team.current", {}, tokens[1]) == first
    second = call("team.join", tickets[1], tokens[2])
    assert second["state"] == "ready"
    for token in tokens:
        assert call("team.current", {}, token) == second
    return {"match_id": second["match_id"]}


def accept(call, tokens, key):
    for i, token in enumerate(tokens):
        state = call("team.ready", dict(key, accept=True), token)
        assert state["state"] == ("playing" if i == 3 else "ready")
        assert [s["ready"] for s in state["seats"]] == [j <= i for j in range(4)]
    assert state["board"] == {"scores": [0, 0], "next": 0}
    assert state["version"] == 0
    return state


def move(key, version, points):
    return dict(key, version=version, command={"points": points})


def smoke(game, start):
    with start(game) as (_, call, register):
        players = [register() for _ in range(4)]
        tokens = [p["token"] for p in players]
        tickets = [prepare(call, pair) for pair in (players[:2], players[2:])]
        queue = call("team.join", tickets[0], tokens[0])
        assert call("team.cancel", {"queue_id": queue["queue_id"]}, tokens[1])[
            "cancelled"
        ]
        key = pair_up(call, tokens, tickets)
        accept(call, tokens, key)
        for i, seat in enumerate((0, 2, 1)):
            state = call("team.move", move(key, i, 2), tokens[seat])
        assert state["state"] == "finished" and state["winner_team"] == 1
        for i, token in enumerate(tokens):
            assert call("team.get", key, token) == state
            assert call("team.history", {}, token)["items"][0]["won"] == (i < 2)
    print("Team match and both winners OK", flush=True)


def dropped(port, body, token, *, after_commit):
    data = json.dumps(body).encode()
    headers = (
        "POST /v1/rpc/team.move HTTP/1.1\r\n"
        f"Host: 127.0.0.1:{port}\r\nAuthorization: Bearer {token}\r\n"
        f"Content-Type: application/json\r\nContent-Length: {len(data)}\r\n\r\n"
    )
    with socket.create_connection(("127.0.0.1", port), timeout=6) as client:
        if after_commit:
            client.sendall(headers.encode("ascii") + data)
            # No status, headers or body are available to the client.
            assert client.recv(1) == b"H"
        else:
            client.sendall(headers.encode("ascii") + data[:-1])


def idle(call, tokens):
    for t in tokens:
        assert call("team.current", {}, t) == dict(
            state="idle", match_id=None, queue_id=None, expires_at=None
        )


def preflight(call, sql, players, tickets):
    tokens = [p["token"] for p in players]
    a, b, c, d = tokens
    left, right = tickets
    party = {"party_id": left["party_id"]}
    call("team.join", left, b, status=403)
    call("team.join", dict(left, revision=1), a, status=409)
    call("team.join", dict(left, region=None), a, status=400)
    call("team.join", left, a)
    call("queue.join", dict(region="test", turn_seconds=60), b, status=409)
    call("party.confirm", dict(party, revision=left["revision"], ready=False), b)
    idle(call, tokens)
    call("team.join", left, a, status=409)
    assert confirm(call, players[:2]) == left

    # The first party's ticket expires during a real account lock wait.
    queue = call("team.join", left, a)
    queued = while_blocked(
        sql,
        "game",
        f"PERFORM id FROM keldryon.accounts WHERE id={players[1]['id']} FOR UPDATE;",
        f"UPDATE keldryon.team_queue SET deadline=clock_timestamp() WHERE queue_id={queue['queue_id']};",
        lambda: call("team.join", right, c),
    )
    assert (
        queued["state"] == "queued"
        and sql("SELECT count(*) FROM keldryon.matches") == "0"
    )
    assert call("team.cancel", {"queue_id": queued["queue_id"]}, d)["cancelled"]
    idle(call, tokens)

    # Team admission shares the project budget. A denied pairing retains the ticket.
    sql("UPDATE keldryon.budget_policy SET enabled=true")
    queue = call("team.join", left, a)
    assert call("team.join", right, c, status=429) == {"error": "capacity_full"}
    assert call("team.current", {}, b) == queue
    assert sql("SELECT count(*) FROM keldryon.matches") == "0"
    sql("UPDATE keldryon.budget_policy SET enabled=false")
    key = {"match_id": call("team.join", right, c)["match_id"]}
    call("team.ready", dict(key, accept=True, region="wrong"), a, status=409)
    call("team.ready", dict(key, accept=True, region="test"), a)
    for token in (b, c):
        call("team.ready", dict(key, accept=True), token)
    call("party.leave", party, b)
    assert call("team.get", key, b)["state"] == "declined"
    call("team.ready", dict(key, accept=True), d, status=409)
    idle(call, tokens)
    call("party.invite", dict(party, player_id=players[1]["id"]), a)
    call("party.accept", party, b)
    tickets[0] = confirm(call, players[:2])
    call("team.join", left, a, status=409)
    key = pair_up(call, tokens, tickets)
    assert call("team.ready", dict(key, accept=False), d)["state"] == "declined"
    idle(call, tokens)
    key = pair_up(call, tokens, tickets)
    accept(call, tokens, key)
    sql(
        f"UPDATE keldryon.matches SET deadline=clock_timestamp() WHERE match_id={key['match_id']}"
    )
    call("team.move", move(key, 0, 2), a, status=409)
    assert call("team.get", key, c)["state"] == "expired"
    idle(call, tokens)
    for t in tokens:
        assert call("team.history", {}, t) == {"items": []}
        assert call("wallet.get", {}, t) == {"coins": 0}


def reconcile(call, tokens, key, version, wins):
    mid = key["match_id"]
    for i, t in enumerate(tokens):
        result = call("team.get", key, t)
        assert result["state"] == "finished" and result["version"] == version
        assert result["winner_team"] == 2 and result["expires_at"] is None
        expected = [
            dict(
                match_id=m,
                ruleset="relay",
                revision=1,
                team=i // 2 + 1,
                winner_team=2,
                won=i >= 2,
            )
            for m in reversed(wins)
        ]
        assert call("team.history", {}, t)["items"] == expected
        assert (
            call("team.history", {"before": mid, "limit": 1}, t)["items"]
            == expected[1:2]
        )
        earned = wins if i >= 2 else []
        assert call("wallet.get", {}, t) == {"coins": 10 * len(earned)}
        assert call("leaderboard.me", {}, t) == dict(
            rank=i - 1 if earned else None, score=len(earned)
        )
        ledger = call("wallet.history", {}, t)["items"]
        assert [r["match_id"] for r in ledger] == earned[::-1]
        assert all((r["points"], r["coins"]) == (1, 10) for r in ledger)
        grants = call("inventory.history", {}, t)["grants"]
        assert [g["match_id"] for g in grants] == earned[:1]
        assert call("inventory.list", {}, t)["items"] == (
            [dict(item="victory_pin", quantity=1)] if earned else []
        )
    idle(call, tokens)


def exercise(game, sql):
    with alpha.start(game) as (port, call, register):
        players = [register() for _ in range(4)]
        tokens = [p["token"] for p in players]
        tickets = [prepare(call, pair) for pair in (players[:2], players[2:])]
        preflight(call, sql, players, tickets)
        key = pair_up(call, tokens, tickets)
        outsider = register()["token"]
        call("team.get", key, outsider, status=404)
        call("team.ready", dict(key, accept=True), outsider, status=404)
        call("match.get", key, tokens[0], status=404)
        call("match.ready", dict(key, accept=True), tokens[0], status=409)
        state = accept(call, tokens, key)
        assert state["seats"] == [
            dict(account_id=p["id"], team=i // 2 + 1, ready=True)
            for i, p in enumerate(players)
        ]
        call("team.move", move(key, 0, 1), outsider, status=404)
        call("team.move", move(key, 0, 1), tokens[1], status=409)
        call("team.move", move(key, 0, 3), tokens[0], status=409)
        call("match.move", dict(key, version=0, take=1), tokens[0], status=409)
        call("queue.join", dict(region="test", turn_seconds=60), tokens[3], status=409)
        assert call("team.get", key, tokens[1]) == state
        first = move(key, 0, 1)
        attempts = race(
            lambda t: call("team.move", first, t, status=(200, 409)),
            tokens[0],
            tokens[0],
        )
        assert sum(r.get("version") == 1 for r in attempts) == 1
        assert attempts.count({"error": "conflict"}) == 1
        saved = call("team.get", key, tokens[3])
        assert saved["board"] == {"scores": [1, 0], "next": 2}
        dropped(port, move(key, 1, 2), tokens[2], after_commit=False)
        call("auth.logout", {}, tokens[2])
        call("team.get", key, tokens[2], status=401)

    with alpha.start(game) as (port, call, _):
        tokens[2] = recovery.sign_in(call, players[2])
        assert call("team.get", key, tokens[2]) == saved
        call("team.move", move(key, 1, 2), tokens[2])
        before = call("team.move", move(key, 2, 1), tokens[1])
        assert before["board"] == {"scores": [2, 2], "next": 3}
        final = move(key, 3, 2)
        # Force the second winner's first item to fail after both wallet writes.
        sql(f"""ALTER TABLE keldryon.item_grants ADD CONSTRAINT reject_last
            CHECK(account_id<>{players[3]["id"]}) NOT VALID""")
        call("team.move", final, tokens[3], status=400)
        sql("ALTER TABLE keldryon.item_grants DROP CONSTRAINT reject_last")
        assert call("team.get", key, tokens[2]) == before
        for table in ("wallet_ledger", "item_grants"):
            assert sql(f"SELECT count(*) FROM keldryon.{table}") == "0"
        assert (
            sql("SELECT count(*) FROM keldryon.team_seats WHERE won IS NOT NULL") == "0"
        )
        dropped(port, final, tokens[3], after_commit=True)
        assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == "2"

    migrate(game)
    with alpha.start(game) as (_, call, _):
        call("team.move", final, tokens[3], status=409)
        wins = [key["match_id"]]
        reconcile(call, tokens, key, 4, wins)
        assert sql(f"SELECT keldryon.award_match({players[0]['id']},{wins[0]})") == "f"
        assert sql(f"SELECT keldryon.award_match({players[2]['id']},{wins[0]})") == "t"
        second = pair_up(call, tokens, tickets)
        accept(call, tokens, second)
        call("party.leave", {"party_id": tickets[1]["party_id"]}, tokens[3])
        for i, seat in enumerate((0, 2, 1, 3)):
            call("team.move", move(second, i, 1 + i % 2), tokens[seat])
        wins.append(second["match_id"])
        reconcile(call, tokens, second, 4, wins)
        assert (
            sql("SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger")
            == "4|40|4"
        )
        assert sql("SELECT count(*) FROM keldryon.item_grants") == "2"
        duel = recovery.begin(call, tokens[0], tokens[3])
        recovery.finish(call, tokens[0], tokens[3], duel)
        assert call("wallet.get", {}, tokens[3]) == {"coins": 30}
        assert len(call("inventory.history", {}, tokens[3])["grants"]) == 1


def measured(call, sql, register):
    players = [register() for _ in range(6)]
    tokens = [p["token"] for p in players]
    left, right, third = (prepare(call, players[i : i + 2]) for i in (0, 2, 4))
    a, b, c, d, e, f = tokens

    def latency(token):
        # Real round trips over loopback, including HTTP and auth processing.
        samples = []
        for _ in range(3):
            start = monotonic_ns()
            call("auth.me", {}, token)
            samples.append(monotonic_ns() - start)
        return (sorted(samples)[1] + 999_999) // 1_000_000

    def cancel(queue, token):
        assert call("team.cancel", {"queue_id": queue["queue_id"]}, token)["cancelled"]

    def age(queue, seconds):
        sql(f"""UPDATE keldryon.team_queue SET
            queued_at=statement_timestamp()-interval '{seconds} seconds',
            deadline=statement_timestamp()+interval '{300 - seconds} seconds'
            WHERE queue_id={queue["queue_id"]}""")

    pair = [
        dict(ticket, latency_ms=max(latency(t) for t in group))
        for ticket, group in ((left, (a, b)), (right, (c, d)))
    ]
    results = race(lambda token: call("team.join", pair[0], token), a, a)
    assert results[0] == results[1] == call("team.current", {}, b)
    assert sql("SELECT count(*) FROM keldryon.team_queue") == "1"
    call("team.join", dict(pair[0], region="other"), a, status=409)
    call("team.join", left, a, status=409)
    assert call("team.current", {}, a) == results[0]
    assert call("team.join", pair[1], c)["state"] == "ready"
    key = {"match_id": call("team.current", {}, d)["match_id"]}
    original = call("team.get", key, b)
    assert original["region"] == "test"
    call("team.ready", dict(key, accept=True), a, status=400)
    call("team.ready", dict(key, accept=True, region=None), b, status=400)
    call("team.ready", dict(key, accept=True, region="other"), d, status=409)
    assert call("team.get", key, c) == original
    for i, token in enumerate(tokens[:4]):
        board = call("team.ready", dict(key, accept=True, region="test"), token)
        assert board["state"] == ("playing" if i == 3 else "ready")
    sql(
        f"UPDATE keldryon.matches SET deadline=clock_timestamp() WHERE match_id={key['match_id']}"
    )

    # The following RTTs, ratings and queue ages are synthetic boundary cases.
    for invalid in (None, 0, 151, -1, 1.5, "5", False):
        call("team.join", dict(left, latency_ms=invalid), a, status=400)
    first, second, middle = (
        dict(ticket, latency_ms=ms)
        for ticket, ms in ((left, 1), (right, 101), (third, 51))
    )
    q1 = call("team.join", first, a)
    call("team.join", dict(first, latency_ms=2), a, status=409)
    age(q1, 120)
    q2 = call("team.join", second, c)
    assert q2["state"] == "queued"
    # Both earlier tickets are equally close. The first one gets the match.
    key = {"match_id": call("team.join", middle, e)["match_id"]}
    assert [s["account_id"] for s in call("team.get", key, f)["seats"]] == [
        p["id"] for p in players[:2] + players[4:]
    ]
    assert call("team.current", {}, d) == q2
    call("team.ready", dict(key, accept=False), f)
    cancel(q2, d)
    idle(call, tokens)

    # A blocked candidate loses eligibility during a real PostgreSQL wait.
    call("team.join", first, a)
    call("team.join", second, c)
    member = players[1]["id"]
    matched = while_blocked(
        sql,
        "game",
        f"PERFORM id FROM keldryon.accounts WHERE id={member} FOR UPDATE;",
        f"UPDATE keldryon.accounts SET disabled=true WHERE id={member};",
        lambda: call("team.join", middle, e),
    )
    sql(f"UPDATE keldryon.accounts SET disabled=false WHERE id={member}")
    idle(call, tokens[:2])
    assert matched["state"] == "ready"
    assert matched == call("team.current", {}, d)
    call("team.ready", dict(match_id=matched["match_id"], accept=False), e)

    # Widening never crosses regions or mixes plain and measured tickets.
    q1 = call("team.join", first, a)
    age(q1, 200)
    for alternate in (
        right,
        dict(right, region="other", latency_ms=1),
        dict(right, latency_ms=52),
    ):
        q2 = call("team.join", alternate, c)
        assert q2["state"] == "queued"
        cancel(q2, d)
    cancel(q1, b)
    q1 = call("team.join", left, a)
    call("team.join", left, a, status=409)
    cancel(q1, b)

    # Put all points on a non-leader. A 2.5-point mean must not round down.
    def add_points(start, end):
        sql(f"""INSERT INTO keldryon.wallet_ledger(account_id,match_id)
            SELECT {players[3]["id"]},7000000000000000+i FROM generate_series({start},{end}) i""")

    add_points(1, 5)
    second = dict(right, latency_ms=51)
    q1 = call("team.join", first, a)
    q2 = call("team.join", second, c)
    assert q2["state"] == "queued"
    assert call("team.join", first, a) == q1
    age(q1, 30)
    matched = call("team.join", first, a)
    assert matched["state"] == "ready"
    key = {"match_id": matched["match_id"]}
    assert call("team.get", key, b)["seats"][0]["account_id"] == players[0]["id"]
    call("team.ready", dict(key, accept=False), a)

    # Expiry of the rechecking leader's own ticket cannot consume the other.
    q1 = call("team.join", first, a)
    q2 = call("team.join", second, c)
    age(q1, 30)
    expired = while_blocked(
        sql,
        "game",
        f"PERFORM id FROM keldryon.accounts WHERE id={players[3]['id']} FOR UPDATE;",
        f"UPDATE keldryon.team_queue SET deadline=clock_timestamp() WHERE queue_id={q1['queue_id']};",
        lambda: call("team.join", first, a),
    )
    assert expired["state"] == "idle"
    assert call("team.current", {}, c) == q2
    cancel(q2, d)

    add_points(6, 20)
    q1 = call("team.join", first, a)
    age(q1, 120)
    matched = call("team.join", second, c)
    assert matched["state"] == "ready"
    call("team.ready", dict(match_id=matched["match_id"], accept=False), b)
    add_points(21, 21)
    q1 = call("team.join", first, a)
    age(q1, 240)
    q2 = call("team.join", second, c)
    assert q2["state"] == "queued"
    cancel(q1, b)
    cancel(q2, d)
    idle(call, tokens)
    print("Loopback RTT, region consent, FIFO, rating limits and ticket retries OK")


def regional(game, sql):
    node = dict(
        game,
        KELDRYON_NODE_NAME="first",
        KELDRYON_NODE_REGION="test",
        KELDRYON_NODE_SLOTS="1",
    )
    with alpha.start(node) as (_, call, register), alpha.start(game) as (_, peer, _):
        players = [register() for _ in range(4)]
        tokens = [p["token"] for p in players]
        tickets = [prepare(call, pair) for pair in (players[:2], players[2:])]
        assert call(
            "team.join",
            dict(tickets[0], region="other", latency_ms=150),
            tokens[0],
            status=503,
        ) == {"error": "region_unavailable"}
        key = pair_up(peer, tokens, tickets)
        mid = key["match_id"]
        route = peer("match.route", key, tokens[3])
        assert (
            route["owner"]
            == call("match.route", key, tokens[0])["node"]
            != route["node"]
        )
        assert sql("SELECT active,free FROM keldryon.cluster_capacity") == "1|0"
        assert peer("team.ready", dict(key, accept=True), tokens[3], status=409) == {
            "error": "not_owner"
        }
        accept(call, tokens, key)
        call("team.move", move(key, 0, 2), tokens[0])
        before = call("team.move", move(key, 1, 1), tokens[2])
        sql("""CREATE FUNCTION expire_owner() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN
                UPDATE keldryon.cluster_nodes SET expires_at=clock_timestamp();
                RETURN NEW;
            END $$;
            CREATE TRIGGER expire_owner AFTER INSERT ON keldryon.wallet_ledger
            FOR EACH ROW EXECUTE FUNCTION expire_owner()""")
        final = move(key, 2, 2)
        assert call("team.move", final, tokens[1], status=409) == {"error": "not_owner"}
        assert peer("team.get", key, tokens[3]) == before
        assert (
            sql(f"SELECT count(*) FROM keldryon.wallet_ledger WHERE match_id={mid}")
            == "0"
        )
        sql(
            "DROP TRIGGER expire_owner ON keldryon.wallet_ledger; DROP FUNCTION expire_owner()"
        )
        assert call("team.move", final, tokens[1])["winner_team"] == 1
        assert sql("SELECT active,free FROM keldryon.cluster_capacity") == "0|1"
        assert (
            sql(f"SELECT count(*) FROM keldryon.wallet_ledger WHERE match_id={mid}")
            == "2"
        )


def migrate(game):
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )


def suite(folder, root, env):
    run, query, game = recovery.cluster(folder, root, env, "teams")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "teams")
    migrate(game)

    def sql(statement):
        return query("teams", statement).decode()

    exercise(game, sql)
    with alpha.start(game) as (_, call, register):
        measured(call, sql, register)
    regional(game, sql)
    print(
        "Four seats, cancellation, disconnect, lost reply, restart, awards and duel OK"
    )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(suite)
