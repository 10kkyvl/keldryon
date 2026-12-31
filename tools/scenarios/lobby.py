"""Check private invitations, seat races, presence and the handoff to match ready."""

from concurrent.futures import ThreadPoolExecutor
from threading import Barrier

from scenarios.waits import while_blocked


def race(call, operation, body, accounts):
    barrier = Barrier(len(accounts))

    def request(account):
        barrier.wait(timeout=5)
        return call(operation, body, account["token"], status=(200, 409))

    with ThreadPoolExecutor(len(accounts)) as pool:
        return list(pool.map(request, accounts))


def run(call, register):
    owner, a, b, outsider = (register() for _ in range(4))
    token = owner["token"]
    call("lobby.current", {}, status=401)
    for capacity in (1, 9, True, "2"):
        call("lobby.create", {"capacity": capacity}, token, status=400)
    for invalid in (0, -1, 2**53):
        call("lobby.get", {"lobby_id": invalid}, token, status=400)
    key = call("lobby.create", {"capacity": 2}, token)
    assert call("lobby.current", {}, token) == key
    call("lobby.create", {"capacity": 2}, token, status=409)
    call("lobby.start", key, token, status=409)
    call("lobby.invite", {**key, "account_id": owner["id"]}, token, status=400)
    call("lobby.invite", {**key, "account_id": 2**53 - 1}, token, status=404)
    call("lobby.join", {**key, "account_id": a["id"]}, outsider["token"], status=400)
    for player in (a, b):
        invite = {**key, "account_id": player["id"]}
        assert call("lobby.invite", invite, token) == {"invited": True}
        assert call("lobby.invite", invite, token) == {"invited": False}
        (entry,) = call("lobby.invitations", {}, player["token"])["invitations"]
        assert entry == {
            **key,
            "owner_id": owner["id"],
            "expires_at": entry["expires_at"],
        }
        assert entry["expires_at"] > 0
        call("lobby.get", key, player["token"], status=403)
    assert call("lobby.invitations", {}, outsider["token"]) == {"invitations": []}
    for operation in ("get", "join", "start", "heartbeat"):
        call("lobby." + operation, key, outsider["token"], status=403)
    assert call("lobby.leave", key, outsider["token"]) == {"left": False}

    results = race(call, "lobby.join", key, (a, b))
    assert results.count(key) == results.count({"error": "conflict"}) == 1
    guest, waiting = (a, b) if results[0] == key else (b, a)
    peer = guest["token"]
    assert call("lobby.join", key, peer) == key
    assert call("lobby.invitations", {}, peer) == {"invitations": []}
    assert call("lobby.get", key, peer) == {
        **key,
        "capacity": 2,
        "owner_id": owner["id"],
        "members": [
            {"account_id": owner["id"], "present": True},
            {"account_id": guest["id"], "present": True},
        ],
    }
    call("lobby.invite", {**key, "account_id": guest["id"]}, token, status=409)
    call("lobby.invite", {**key, "account_id": outsider["id"]}, peer, status=403)
    call("lobby.start", key, peer, status=403)
    starts = race(call, "lobby.start", key, (owner, owner))
    assert starts.count({"error": "conflict"}) == 1
    match = next(entry for entry in starts if "match_id" in entry)
    assert call("match.current", {}, peer)["match_id"] == match["match_id"]
    state = call("match.get", match, peer)
    assert state["state"] == "ready"
    assert (state["first_id"], state["second_id"]) == (owner["id"], guest["id"])
    call("match.ready", {**match, "accept": False}, peer)

    assert call("lobby.leave", key, peer) == {"left": True}
    assert call("lobby.leave", key, peer) == {"left": False}
    call("lobby.join", key, peer, status=403)
    # Neither a full lobby nor occupying another seat consumes an invitation.
    separate = call("lobby.create", {"capacity": 8}, waiting["token"])
    call("lobby.join", key, waiting["token"], status=409)
    assert call("lobby.current", {}, waiting["token"]) == separate
    assert call("lobby.leave", separate, waiting["token"]) == {"left": True}
    assert call("lobby.join", key, waiting["token"]) == key
    assert call("lobby.leave", separate, waiting["token"]) == {"left": False}
    call("lobby.invite", {**key, "account_id": outsider["id"]}, token)
    assert call("lobby.leave", key, token) == {"left": True}
    assert call("lobby.get", key, waiting["token"])["owner_id"] == waiting["id"]
    call("lobby.join", key, outsider["token"], status=403)
    call("lobby.leave", key, waiting["token"])


def check_start_wait(sql, call, key, owner, peer, absent_id, seat):
    # One player loses presence before the ticket expires. No instant allows a start.
    ticket = call("queue.join", {"region": "lobby-wait", "turn_seconds": 60}, peer)
    assert ticket["state"] == "queued"
    assert call("lobby.start", key, owner, status=409) == {"error": "conflict"}
    # Simulate both deadlines passing only after the start is waiting for the game lock.
    result = while_blocked(
        sql,
        "lobby",
        "PERFORM pg_advisory_xact_lock(384271, 5);",
        f"""
            UPDATE keldryon.lobby_members SET heartbeat_at = now() - interval '32 seconds'
            WHERE account_id = {absent_id};
            UPDATE keldryon.game_queue SET deadline = now() - interval '1 second'
            WHERE queue_id = {ticket["queue_id"]};
        """,
        lambda: call("lobby.start", key, owner, status=(200, 409)),
    )
    assert result == {"error": "conflict"}, "Match started with an absent player"
    roster = call("lobby.get", key, owner)["members"]
    assert roster[seat] == {"account_id": absent_id, "present": False}
    assert roster[1 - seat]["present"]
    for token in (owner, peer):
        assert call("match.current", {}, token)["state"] == "idle"
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.matches WHERE {absent_id} IN (first_id, second_id)"
        )
        == "0"
    )
    assert call("lobby.heartbeat", key, (owner, peer)[seat]) == {"present": True}


def check_expiry(sql, call, register):
    owner, guest, other = (register() for _ in range(3))
    token = owner["token"]
    key = call("lobby.create", {"capacity": 3}, token)
    lobby = key["lobby_id"]
    invite = {**key, "account_id": other["id"]}
    call("lobby.invite", invite, token)
    sql(f"UPDATE keldryon.lobby_invites SET expires_at=now() WHERE lobby_id={lobby}")
    call("lobby.join", key, other["token"], status=403)
    assert call("lobby.invitations", {}, other["token"]) == {"invitations": []}
    call("lobby.invite", invite, token)
    call("lobby.invite", {**key, "account_id": guest["id"]}, token)
    call("lobby.join", key, guest["token"])
    call("auth.logout", {}, guest["token"])
    call("lobby.heartbeat", key, guest["token"], status=401)
    peer = call("auth.login", {"name": guest["name"], "secret": guest["secret"]})[
        "token"
    ]
    sql(
        "UPDATE keldryon.lobby_members SET heartbeat_at=now()-interval '31 seconds' "
        f"WHERE account_id={guest['id']}"
    )
    assert call("lobby.current", {}, peer) == key
    assert not call("lobby.get", key, token)["members"][1]["present"]
    call("lobby.start", key, token, status=409)
    assert call("lobby.heartbeat", key, peer) == {"present": True}
    assert call("lobby.get", key, token)["members"][1]["present"]
    check_start_wait(sql, call, key, token, peer, guest["id"], 1)
    check_start_wait(sql, call, key, token, peer, owner["id"], 0)
    match = call("lobby.start", key, token)
    assert call("match.current", {}, peer)["match_id"] == match["match_id"]
    call("match.ready", {**match, "accept": False}, peer)
    call("lobby.join", key, other["token"])
    call("lobby.start", key, token, status=409)

    def expire(account):
        sql(
            "UPDATE keldryon.lobby_members SET heartbeat_at=now()-interval '90 seconds' "
            f"WHERE account_id={account['id']}"
        )

    expire(owner)
    call("lobby.heartbeat", key, token, status=403)
    assert call("lobby.get", key, peer)["owner_id"] == guest["id"]
    assert call("lobby.current", {}, token) == {"lobby_id": None}
    call("lobby.invite", {**key, "account_id": owner["id"]}, peer)
    expire(guest)
    assert call("lobby.invitations", {}, token) == {"invitations": []}
    assert call("lobby.get", key, other["token"])["owner_id"] == other["id"]
    expire(other)
    assert call("lobby.current", {}, other["token"]) == {"lobby_id": None}
    assert sql(f"SELECT count(*) FROM keldryon.lobbies WHERE lobby_id={lobby}") == "0"

    # Fill the bounded invitation list without issuing 17 unused credentials.
    key = call("lobby.create", {"capacity": 2}, token)
    ids = sql(
        "INSERT INTO keldryon.accounts(name) "
        f"SELECT 'invite_{key['lobby_id']}_' || i FROM generate_series(1,17) i RETURNING id"
    ).splitlines()
    assert len(ids) == 17
    for target in ids[:16]:
        call("lobby.invite", {**key, "account_id": int(target)}, token)
    duplicate = {**key, "account_id": int(ids[0])}
    assert call("lobby.invite", duplicate, token) == {"invited": False}
    call("lobby.invite", {**key, "account_id": int(ids[16])}, token, status=409)
    call("lobby.leave", key, token)
    for table in ("lobbies", "lobby_members", "lobby_invites"):
        assert (
            sql(
                f"SELECT count(*) FROM keldryon.{table} WHERE lobby_id={key['lobby_id']}"
            )
            == "0"
        )
