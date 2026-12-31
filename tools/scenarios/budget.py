"""Check monthly reservations and admission on an isolated, empty project."""

from scenarios.game import IDLE, race
from scenarios.waits import while_blocked


SHARED = {
    "plan": "shared",
    "units": 1,
    "storage_gib": 0,
    "egress_gib": 0,
    "backup_gib": 0,
    "ha": False,
}
FULL = {"error": "capacity_full"}
CONFLICT = {"error": "conflict"}
EXCEEDED = {"error": "budget_exceeded"}


def reservation(policy, request_id, units=1):
    return {
        "revision": policy["revision"],
        "period": policy["period"],
        "request_id": request_id,
        "allocation": {**SHARED, "units": units},
        "expected_cents": 550 * units,
    }


def check_inputs(call, admin, player, initial):
    limit = {"revision": 0, "enabled": True, "cap_cents": 550}
    request = reservation(initial, "test")
    for op, body in (
        ("budget", {}),
        ("limit", limit),
        ("quote", SHARED),
        ("reserve", request),
        ("statement", {}),
    ):
        for token in (None, player["token"], player["secret"]):
            call("admin." + op, body, token, status=401)
        admin(op, {**body, "actor": player["id"]}, status=400)

    for invalid in (-1, 2**53, 1.5, True, None):
        admin("limit", {**limit, "revision": invalid}, status=400)
        admin("reserve", {**request, "revision": invalid}, status=400)
        admin("statement", {"after": invalid}, status=400)
    for cap in (-1, 100_000_001, 0.5, True):
        admin("limit", {**limit, "cap_cents": cap}, status=400)
    for identifier in ("", "x" * 65, "a b", "a/b", "é"):
        admin("reserve", {**request, "request_id": identifier}, status=400)
    for period in ("", "2026-00", "2026-13", "2026-1", "2026/01"):
        admin("reserve", {**request, "period": period}, status=400)
    for field, invalid in (
        ("plan", ("other", "")),
        ("units", (0, 101, 1.5, True)),
        ("ha", (0, "true")),
        ("storage_gib", (-1, 100_001)),
        ("backup_gib", (-1, 100_001)),
        ("egress_gib", (-1, 100_001)),
        ("slots", (100,)),
    ):
        for value in invalid:
            allocation = {**SHARED, field: value}
            admin("quote", allocation, status=400)
            admin("reserve", {**request, "allocation": allocation}, status=400)

    assert admin("quote", SHARED) == {
        "cpu_cents": 300,
        "memory_cents": 150,
        "db_cents": 100,
        "storage_cents": 0,
        "egress_cents": 0,
        "backup_cents": 0,
        "ha_cents": 0,
        "total_cents": 550,
        "cpu_milli": 250,
        "memory_mib": 512,
        "slots": 1,
    }
    largest = {
        "plan": "dedicated",
        "units": 100,
        "ha": True,
        "storage_gib": 100_000,
        "egress_gib": 100_000,
        "backup_gib": 100_000,
    }
    assert admin("quote", largest) == {
        "cpu_cents": 600_000,
        "memory_cents": 240_000,
        "db_cents": 60_000,
        "storage_cents": 800_000,
        "egress_cents": 200_000,
        "backup_cents": 300_000,
        "ha_cents": 900_000,
        "total_cents": 3_100_000,
        "cpu_milli": 200_000,
        "memory_mib": 819_200,
        "slots": 400,
    }
    assert admin("reserve", request, status=409) == CONFLICT
    assert admin("budget") == initial
    assert admin("statement") == {"events": [], "next": None}


def check_rollover(admin, sql, policy, request, receipt):
    # Age only this test's two events to cross the UTC boundary mid-game.
    limit, reserve = admin("statement")["events"]
    assert limit["kind"] == "limit" and limit["details"] == {}
    assert limit["request_id"] is None and limit["delta_cents"] == 0
    assert reserve == {
        "id": receipt["id"],
        "period": policy["period"],
        "revision": 1,
        "kind": "reserve",
        "request_id": request["request_id"],
        "enabled": True,
        "cap_cents": 550,
        "delta_cents": 550,
        "reserved_cents": 550,
        "slots": 1,
        "details": {"allocation": SHARED, "quote": admin("quote", SHARED)},
        "created_at": reserve["created_at"],
    }
    assert 0 < limit["created_at"] <= reserve["created_at"]
    previous = sql(f"""
        UPDATE keldryon.budget_events
        SET period = to_char((statement_timestamp() AT TIME ZONE 'UTC')
                             - interval '1 month', 'YYYY-MM')
        WHERE id IN ({limit["id"]}, {reserve["id"]}) RETURNING period
    """).splitlines()
    assert len(previous) == 2 and previous[0] == previous[1] != policy["period"]
    assert admin("budget") == {**policy, "active": 1}
    assert admin("reserve", {**request, "period": previous[0]}) == {
        **receipt,
        "period": previous[0],
    }
    assert admin("reserve", request, status=409) == CONFLICT
    old = {**request, "period": previous[0], "request_id": "stale"}
    assert admin("reserve", old, status=409) == CONFLICT


def join_during_expiry(call, sql, rule, newcomer, waiting, ticket, busy=None):
    # Hold the account as a login would. When pairing waits, simulate the
    # ticket expiring before any occupied slot becomes available.
    advance = f"""
        UPDATE keldryon.game_queue SET deadline = now() - interval '2 seconds'
        WHERE queue_id = {ticket["queue_id"]};
    """
    if busy:
        advance += f"""
            UPDATE keldryon.matches SET deadline = now() - interval '1 second'
            WHERE match_id = {busy["match_id"]};
        """
    return while_blocked(
        sql,
        "game",
        f"PERFORM id FROM keldryon.accounts WHERE id = {waiting['id']} FOR UPDATE;",
        advance,
        lambda: call("queue.join", rule, newcomer),
    )


def check_fifo_wait(call, sql, expired, next_player, last, entrant):
    # Synthetic win counts 0, 1, 2 and 1. With gaps 1, 0 and 1, none of the
    # three tickets fit each other but all three fit the entrant.
    sql(f"""
        INSERT INTO keldryon.wallet_ledger (match_id, account_id) VALUES
            (8000000000000001, {next_player["id"]}),
            (8000000000000002, {last["id"]}),
            (8000000000000003, {last["id"]}),
            (8000000000000004, {entrant["id"]})
    """)
    rule = {"region": "fifo", "turn_seconds": 60, "max_win_gap": 1}
    first = call("queue.join", rule, expired["token"])
    second = call("queue.join", {**rule, "max_win_gap": 0}, next_player["token"])
    third = call("queue.join", rule, last["token"])
    assert first["state"] == second["state"] == third["state"] == "queued"
    pair = join_during_expiry(call, sql, rule, entrant["token"], expired, first)
    assert pair["state"] == "ready"
    assert call("match.current", {}, expired["token"]) == IDLE
    assert call("match.current", {}, next_player["token"]) == pair
    assert call("match.current", {}, last["token"]) == third
    match = {"match_id": pair["match_id"]}
    assert call("match.get", match, entrant["token"])["first_id"] == next_player["id"]
    call("match.ready", {**match, "accept": False}, entrant["token"])
    call("queue.cancel", {"queue_id": third["queue_id"]}, last["token"])


def check_queue_wait(call, admin, sql, first, second, waiting, newcomer):
    rule = {"region": "queue-wait", "turn_seconds": 60}
    call("queue.join", rule, first)
    busy = call("queue.join", rule, second)
    assert busy["state"] == "ready" and admin("budget")["active"] == 1
    peer = waiting["token"]
    ticket = call("queue.join", rule, peer)
    assert ticket["state"] == "queued"
    assert call("queue.join", rule, newcomer, status=429) == FULL
    assert call("match.current", {}, peer) == ticket

    joined = join_during_expiry(call, sql, rule, newcomer, waiting, ticket, busy)
    assert joined["state"] == "queued", "Paired with an expired ticket"
    assert joined["queue_id"] != ticket["queue_id"]
    assert call("match.current", {}, newcomer) == joined
    assert call("match.current", {}, peer) == IDLE
    assert admin("budget")["active"] == 0
    assert call("queue.cancel", {"queue_id": ticket["queue_id"]}, peer) == {
        "cancelled": False
    }
    # A new request can now consume the newcomer's live ticket.
    pair = call("queue.join", rule, peer)
    assert pair["state"] == "ready" and call("match.current", {}, newcomer) == pair
    call("match.ready", {"match_id": pair["match_id"], "accept": False}, peer)


def check_admission(call, admin, register, sql, policy, request, receipt):
    owner, guest, a, b = (register() for _ in range(4))
    token, peer = owner["token"], guest["token"]
    first, second = a["token"], b["token"]
    check_queue_wait(call, admin, sql, first, second, owner, peer)
    check_fifo_wait(call, sql, owner, guest, a, b)
    lobby = call("lobby.create", {"capacity": 2}, token)
    call("lobby.invite", {**lobby, "account_id": guest["id"]}, token)
    call("lobby.join", lobby, peer)
    queue = {"region": "budget", "turn_seconds": 60}
    call("queue.join", queue, first)
    pair = call("queue.join", queue, second)
    assert pair["state"] == "ready" and admin("budget")["active"] == 1
    assert call("lobby.start", lobby, token, status=429) == FULL
    assert call("match.current", {}, peer) == IDLE
    call("match.ready", {"match_id": pair["match_id"], "accept": False}, first)
    assert admin("budget")["active"] == 0

    # Both admission paths must compete for the same last slot.
    waiting = call("queue.join", queue, first)
    pair, match = race(
        lambda args: call(*args, status=(200, 429)),
        ("queue.join", queue, second),
        ("lobby.start", lobby, token),
    )
    assert (pair, match).count(FULL) == 1 and admin("budget")["active"] == 1
    if match == FULL:
        call("match.ready", {"match_id": pair["match_id"], "accept": False}, first)
        match = call("lobby.start", lobby, token)
        waiting = call("queue.join", queue, first)
    ready = {**match, "accept": True}
    call("match.ready", ready, token)
    assert call("match.ready", ready, peer)["state"] == "playing"
    assert call("queue.join", queue, second, status=429) == FULL
    assert call("match.current", {}, first) == waiting
    assert call("match.current", {}, second) == IDLE

    check_rollover(admin, sql, policy, request, receipt)
    assert call("queue.join", queue, second, status=429) == FULL
    move = call("match.move", {**match, "version": 0, "take": 2}, token)
    assert move["state"] == "playing" and move["remaining"] == 10
    sql(
        "UPDATE keldryon.matches SET deadline=statement_timestamp() "
        f"WHERE match_id={match['match_id']}"
    )
    assert admin("budget") == policy
    assert call("queue.join", queue, second, status=429) == FULL
    assert call("match.current", {}, first) == waiting
    for member in (peer, token):
        call("lobby.leave", lobby, member)
    return queue, second


def check_races(admin, policy):
    for units, level, total in ((7, 70, 3850), (2, 90, 4950)):
        order = reservation(policy, str(units), units)
        assert admin("reserve", order)["slots_added"] == units
        assert admin("budget") == {
            **policy,
            "threshold": level,
            "slots": total // 550,
            "reserved_cents": total,
            "remaining_cents": 5500 - total,
        }

    def reserve(identifier):
        return admin("reserve", reservation(policy, identifier), status=(200, 409))

    results = race(reserve, "left", "right")
    assert results.count(EXCEEDED) == 1
    winner = next(result for result in results if result != EXCEEDED)
    assert reserve(winner["request_id"]) == winner
    # HA with one unit costs the same as two units but buys only one slot.
    changed = {**reservation(policy, "2", 2), "allocation": {**SHARED, "ha": True}}
    assert admin("reserve", changed, status=409) == CONFLICT
    assert admin("budget") == {
        **policy,
        "reserved_cents": 5500,
        "remaining_cents": 0,
        "threshold": 100,
        "slots": 10,
    }
    for enabled in (True, False):
        lower = {"revision": policy["revision"], "enabled": enabled, "cap_cents": 5499}
        assert admin("limit", lower, status=409) == CONFLICT

    # Either the last purchase commits first, or its quote becomes stale.
    higher = admin(
        "limit", {"revision": policy["revision"], "enabled": True, "cap_cents": 6050}
    )
    order = reservation(higher, "last")
    lower = {"revision": higher["revision"], "enabled": True, "cap_cents": 5500}
    purchase, change = race(
        lambda args: admin(*args, status=(200, 409)),
        ("reserve", order),
        ("limit", lower),
    )
    after = admin("budget")
    if purchase == CONFLICT:
        assert change == after and after["revision"] == higher["revision"] + 1
        assert after["slots"] == 10 and after["cap_cents"] == 5500
    else:
        assert change == CONFLICT and purchase["amount_cents"] == 550
        assert after["revision"] == higher["revision"]
        assert after["slots"] == 11 and after["cap_cents"] == 6050
    assert after["remaining_cents"] == 0 and after["threshold"] == 100
    assert admin("reserve", reservation(policy, winner["request_id"])) == winner


def check_pages(admin):
    events = admin("statement")["events"]
    assert events[0]["period"] != events[-1]["period"]
    revision = events[-1]["revision"]
    for i in range(52 - len(events)):
        policy = admin(
            "limit",
            {"enabled": True, "cap_cents": 100_000_000 - i, "revision": revision},
        )
        revision += 1
        assert policy["revision"] == revision and policy["threshold"] == 0
        if len(events) + i + 1 == 50:
            exact = admin("statement")
            assert len(exact["events"]) == 50 and exact["next"] is None
    first = admin("statement")
    assert first["events"][: len(events)] == events
    assert len(first["events"]) == 50 and first["next"] == first["events"][-1]["id"]
    last = admin("statement", {"after": first["next"]})
    assert len(last["events"]) == 2 and last["next"] is None
    identifiers = [event["id"] for event in first["events"] + last["events"]]
    assert identifiers == sorted(set(identifiers))
    assert admin("statement", {"after": identifiers[-1]}) == {
        "events": [],
        "next": None,
    }


def run(call, register, key, sql):
    def admin(op, body=None, *, status=200):
        return call("admin." + op, {} if body is None else body, key, status=status)

    def limit(revision, cap, enabled=True):
        return admin(
            "limit", {"revision": revision, "enabled": enabled, "cap_cents": cap}
        )

    initial = admin("budget")
    assert initial == {
        "period": sql(
            "SELECT to_char(statement_timestamp() AT TIME ZONE 'UTC','YYYY-MM')"
        ),
        "revision": 0,
        "enabled": False,
        "cap_cents": 0,
        "reserved_cents": 0,
        "remaining_cents": 0,
        "threshold": 0,
        "slots": 0,
        "active": 0,
    }
    check_inputs(call, admin, register(), initial)
    try:
        policy = limit(0, 550)
        assert policy == {
            **initial,
            "revision": 1,
            "enabled": True,
            "cap_cents": 550,
            "remaining_cents": 550,
        }
        assert limit(1, 550) == policy
        stale = {"revision": 0, "enabled": True, "cap_cents": 551}
        assert admin("limit", stale, status=409) == CONFLICT
        request = reservation(policy, "A_-" + "0" * 61)
        for change in ({"revision": 0}, {"expected_cents": 549}):
            assert admin("reserve", {**request, **change}, status=409) == CONFLICT

        receipt, duplicate = race(lambda body: admin("reserve", body), request, request)
        assert (
            receipt
            == duplicate
            == {
                "id": receipt["id"],
                "request_id": request["request_id"],
                "period": policy["period"],
                "amount_cents": 550,
                "slots_added": 1,
            }
        )
        changed = reservation(policy, request["request_id"], 2)
        assert admin("reserve", changed, status=409) == CONFLICT
        assert admin("budget") == {
            **policy,
            "reserved_cents": 550,
            "remaining_cents": 0,
            "slots": 1,
            "threshold": 100,
        }
        queue, second = check_admission(
            call, admin, register, sql, policy, request, receipt
        )
        assert limit(1, 0)["threshold"] == 100
        assert limit(2, 0, False)["threshold"] == 0
        pair = call("queue.join", queue, second)
        assert pair["state"] == "ready"
        call("match.ready", {"match_id": pair["match_id"], "accept": False}, second)
        check_races(admin, limit(3, 5500))
        check_pages(admin)
    finally:
        current = admin("budget")
        disabled = limit(current["revision"], current["cap_cents"], False)
        assert not disabled["enabled"] and disabled["threshold"] == 0
        assert admin("budget") == disabled
