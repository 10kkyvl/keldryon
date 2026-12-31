"""Play through an application restart using two independent sessions."""


def begin(call, owner, guest):
    a, b = owner["token"], guest["token"]
    call("friend.request", {"player_id": guest["id"]}, a)
    call("friend.accept", {"player_id": owner["id"]}, b)
    group = call("group.create", {"name": "First pair"}, a)
    call("group.invite", {**group, "player_id": guest["id"]}, a)
    call("group.accept", group, b)
    call("chat.send", {**group, "text": "Play?"}, a)
    lobby = call("lobby.create", {"capacity": 2}, a)
    call("lobby.invite", {**lobby, "account_id": guest["id"]}, a)
    call("lobby.join", lobby, b)
    match = call("lobby.start", lobby, a)
    for player in (a, b):
        call("match.ready", {**match, "accept": True}, player)
    move = call("match.move", {**match, "version": 0, "take": 3}, a)
    assert move["turn_id"] == guest["id"]
    return group, lobby, match, move


def resume(call, owner, guest, journey):
    group, lobby, match, move = journey
    a, b = owner["token"], guest["token"]
    assert call("lobby.current", {}, a) == lobby
    assert call("lobby.heartbeat", lobby, b)["present"]
    assert call("chat.list", group, b)["messages"][-1]["text"] == "Play?"
    assert call("match.get", match, a) == move
    for version, take in enumerate((2, 3, 2, 1, 1), 1):
        args = {**match, "version": version, "take": take}
        result = call("match.move", args, b if version % 2 == 1 else a)
    assert result["state"] == "finished" and result["winner_id"] == guest["id"]
    call("match.move", args, b, status=409)
    assert call("wallet.get", {}, a) == {"coins": 0}
    assert call("wallet.get", {}, b) == {"coins": 10}
    assert call("leaderboard.me", {}, b)["score"] == 1
    history = call("wallet.history", {}, b)["items"]
    assert len(history) == 1 and history[0]["match_id"] == match["match_id"]
