"""Competing invitations, confirmation invalidation and independent group lifetime."""

from scenarios.game import race


def run(call, register, admin, sql):
    lead, first, second, peer = [register() for _ in range(4)]
    a, b, c, d = [p["token"] for p in (lead, first, second, peer)]
    for p in (first, second, peer):
        call("friend.request", {"player_id": p["id"]}, a)
        call("friend.accept", {"player_id": lead["id"]}, p["token"])
    group = call("group.create", {"name": "Friends"}, a)
    call("group.invite", dict(group, player_id=first["id"]), a)
    call("group.accept", group, b)
    call("chat.send", dict(group, text="Lobby"), b)

    def get(token):
        return call("party.get", {}, token)

    def invite(key, p, t=a, status=200):
        return call("party.invite", dict(key, player_id=p["id"]), t, status=status)

    call("party.create", {"capacity": 9}, a, status=400)
    key = call("party.create", {"capacity": 2}, a)
    invite(key, peer)
    assert call("party.decline", key, d)["changed"]
    # A block must retire the invitation even after unblock.
    invite(key, peer)
    call("friend.block", {"player_id": lead["id"]}, d)
    invite(key, peer, a, 403)
    call("friend.unblock", {"player_id": lead["id"]}, d)
    call("party.accept", key, d, status=404)
    invite(key, peer)
    sql(
        f"UPDATE keldryon.party_invites SET expires_at=now()-interval '1 second' WHERE party_id={key['party_id']}"
    )
    call("party.accept", key, d, status=404)
    for p in (first, second):
        assert invite(key, p)["changed"]
        assert not invite(key, p)["changed"]
        assert (
            call("party.invitations", {}, p["token"])["invites"][0]["party_id"]
            == key["party_id"]
        )
    attempts = race(lambda t: call("party.accept", key, t, status=(200, 409)), b, c)
    assert sum(x.get("changed", False) for x in attempts) == 1
    assert sum(x.get("error") == "conflict" for x in attempts) == 1
    member, free = (first, second) if attempts[0].get("changed") else (second, first)
    t = member["token"]
    assert call("party.accept", key, t) == {"changed": False}
    assert get(free["token"])["party_id"] is None
    conf = dict(key, revision=get(a)["revision"], ready=True)
    call("party.confirm", conf, t)
    assert not get(t)["ready"]
    call("party.confirm", conf, a)
    assert get(t)["ready"]
    call("party.leave", key, t)
    call("party.confirm", conf, a, status=409)
    assert not get(a)["ready"]
    assert call("group.members", group, b)["members"]
    assert call("chat.list", dict(group, after=0), b)["messages"][0]["text"] == "Lobby"
    assert all(x["state"] == "friend" for x in call("friend.list", {}, a)["players"])
    call("party.leave", key, a)
    assert get(a)["party_id"] is None
    key = call("party.create", {"capacity": 4}, a)
    for p in (first, second, peer):
        invite(key, p)
    call("party.accept", key, b)
    call("party.accept", key, c)
    previous = get(b)
    call("party.leave", dict(key, successor_id=None), a, status=400)
    call("party.leave", dict(key, successor_id=peer["id"]), a, status=409)
    call("party.leave", dict(key, successor_id=second["id"]), b, status=403)
    assert get(b) == previous
    call("party.leave", dict(key, successor_id=second["id"]), a)
    assert get(b)["leader_id"] == second["id"]
    invite(key, peer, a, 403)
    call("party.accept", key, d, status=404)
    call("admin.access", {"id": second["id"], "disabled": True}, admin)
    assert get(b)["leader_id"] == first["id"]
    call("party.leave", key, b)
    assert get(b)["party_id"] is None
    call("friend.request", {"player_id": peer["id"]}, b)
    call("friend.accept", {"player_id": first["id"]}, d)
    keys = [call("party.create", {"capacity": 2}, t) for t in (a, b)]
    for k, t in zip(keys, (a, b)):
        invite(k, peer, t)
    result = race(lambda k: call("party.accept", k, d, status=(200, 409)), *keys)
    assert sum(x.get("changed", False) for x in result) == 1
    assert sum(x.get("error") == "conflict" for x in result) == 1
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.party_members WHERE account_id={peer['id']}"
        )
        == "1"
    )
