"""Exercise private groups, bounded history and concurrent state transitions."""

from concurrent.futures import ThreadPoolExecutor
import time

from scenarios.waits import while_blocked


def run(call, register):
    alice, bob, outsider = (register() for _ in range(3))
    a, b, x = (p["token"] for p in (alice, bob, outsider))
    to_a, to_b, to_x = ({"player_id": p["id"]} for p in (alice, bob, outsider))

    def race(operation, body, token):
        with ThreadPoolExecutor(2) as pool:
            jobs = [pool.submit(call, operation, body, token) for _ in range(2)]
            assert sorted(job.result()["changed"] for job in jobs) == [False, True]

    def notices(token):
        return call("notification.list", {}, token)

    def friends(token):
        return call("friend.list", {}, token)["players"]

    call("friend.find", {"name": bob["name"]}, status=401)
    assert call("friend.find", {"name": bob["name"]}, a) == {
        "id": bob["id"],
        "name": bob["name"],
    }
    for name in (bob["name"].upper(), bob["name"][:-1], "%"):
        call("friend.find", {"name": name}, a, status=404)
    for invalid in (0, -1, 2**53, alice["id"]):
        call("friend.request", {"player_id": invalid}, a, status=400)
    call("friend.request", {"player_id": 2**53 - 1}, a, status=404)
    race("friend.request", to_b, a)
    call("friend.request", to_a, b, status=409)
    assert not call("friend.accept", to_b, a)["changed"]
    assert not call("friend.accept", to_a, x)["changed"]
    assert friends(a) == [{"id": bob["id"], "name": bob["name"], "state": "outgoing"}]
    assert friends(b)[0]["state"] == "incoming" and not friends(x)
    inbox = notices(b)
    assert inbox["unread"] == len(inbox["notifications"]) == 1
    ack = {"id": inbox["notifications"][0]["id"]}
    assert inbox["notifications"] == [
        {
            **ack,
            "kind": "friend.request",
            "sender_id": alice["id"],
            "group_id": None,
            "unread": True,
        }
    ]
    assert not call("notification.ack", ack, x)["changed"] and notices(b) == inbox
    race("notification.ack", ack, b)
    assert notices(b)["unread"] == 0
    assert call("friend.decline", to_a, b)["changed"]
    assert not friends(a) and not friends(b)
    call("friend.request", to_b, a)
    race("friend.accept", to_a, b)
    assert friends(a)[0]["state"] == friends(b)[0]["state"] == "friend"
    assert notices(a)["unread"] == 1
    assert notices(a)["notifications"][0]["kind"] == "friend.accept"
    assert not call("friend.decline", to_a, b)["changed"]

    for invalid in (" ", "test\u0000", "é" * 33):
        call("group.create", {"name": invalid}, a, status=400)
    group = call("group.create", {"name": "Local team"}, a)
    invite = {**group, **to_b}
    call("group.invite", {**group, **to_a}, a, status=403)
    call("group.invite", {**group, **to_x}, a, status=403)
    call("group.invite", invite, x, status=403)
    call("group.leave", group, a, status=403)
    call("group.kick", {**group, **to_a}, a, status=403)
    race("group.invite", invite, a)
    assert notices(b)["notifications"][0]["kind"] == "group.invite"
    pending = {**group, "owner_id": alice["id"], "name": "Local team", "invited": True}
    assert call("group.list", {}, b)["groups"] == [pending]
    assert not call("group.list", {}, x)["groups"]
    assert call("group.members", group, a)["members"][1]["invited"]

    def messages(token):
        return call("chat.list", group, token)["messages"]

    def denied(token):
        call("group.members", group, token, status=403)
        call("chat.list", group, token, status=403)
        call("chat.send", {**group, "text": "outside"}, token, status=403)

    call("chat.send", {**group, "text": "before join"}, a)
    private = call("group.create", {"name": "Local team"}, x)
    call("chat.send", {**private, "text": "other group"}, x)
    denied(b)
    denied(x)
    call("chat.list", private, a, status=403)
    assert call("chat.list", private, x)["messages"][0]["text"] == "other group"
    call("group.accept", group, x, status=403)
    assert call("group.decline", group, b)["changed"]
    call("group.accept", group, b, status=403)

    # Ending a friendship preserves a pending invitation and its eventual membership.
    owner_inbox = notices(a)
    before_invite = notices(b)["notifications"]
    assert call("group.invite", invite, a)["changed"]
    invited = notices(b)
    event = invited["notifications"][0]
    assert event["kind"] == "group.invite" and event["sender_id"] == alice["id"]
    assert event["group_id"] == group["group_id"]
    assert invited["notifications"][1:] == before_invite
    assert call("friend.remove", to_a, b)["changed"]
    assert not friends(a) and not friends(b)
    call("group.invite", invite, x, status=403)
    assert not call("group.invite", invite, a)["changed"]
    assert notices(b) == invited and notices(a) == owner_inbox
    assert call("group.list", {}, b)["groups"] == [pending]
    denied(b)
    race("group.accept", group, b)
    assert not call("group.invite", invite, a)["changed"]
    accepted = notices(a)["notifications"]
    assert accepted[0]["kind"] == "group.accept"
    assert accepted[0]["sender_id"] == bob["id"]
    assert accepted[0]["group_id"] == group["group_id"]
    assert accepted[1:] == owner_inbox["notifications"] and notices(b) == invited
    assert not messages(b) and len(messages(a)) == 1
    assert len(call("group.members", group, b)["members"]) == 2
    call("group.disband", group, b, status=403)
    call("group.kick", {**group, **to_a}, b, status=403)
    call("group.invite", {**group, **to_x}, b, status=403)
    for invalid in ("", "  ", "hello\n", "é" * 513):
        call("chat.send", {**group, "text": invalid}, b, status=400)
    call("chat.send", {**group, "text": "hi", "sender_id": alice["id"]}, b, status=400)
    call("chat.list", {**group, "after": -1}, b, status=400)
    text = "é" * 512
    sent = call("chat.send", {**group, "text": text}, b)
    received = messages(a)[-1]
    assert received["sent_at"] > 0
    assert received == {
        **sent,
        "sender_id": bob["id"],
        "text": text,
        "sent_at": received["sent_at"],
    }
    assert messages(b) == [received]
    assert not call("chat.list", {**group, "after": sent["id"]}, b)["messages"]
    assert not notices(x)["notifications"]
    assert call("group.leave", group, b)["changed"]
    denied(b)
    call("group.invite", invite, a, status=403)
    assert not call("group.list", {}, b)["groups"] and notices(b) == invited
    assert call("friend.request", to_b, a)["changed"]
    assert call("friend.accept", to_a, b)["changed"]
    call("group.invite", invite, a)
    call("group.accept", group, b)
    assert not messages(b)
    with ThreadPoolExecutor(2) as pool:
        kick = pool.submit(call, "group.kick", invite, a)
        send = pool.submit(
            call, "chat.send", {**group, "text": "last"}, b, status=(200, 403)
        )
        assert kick.result()["changed"]
        result = send.result()
    denied(b)
    assert (messages(a)[-1]["text"] == "last") == ("id" in result)
    assert notices(b)["notifications"][0]["kind"] == "group.kick"
    for i in range(51):
        call("chat.send", {**group, "text": str(i)}, a)
    assert [m["text"] for m in messages(a)] == [str(i) for i in range(1, 51)]
    assert call("group.disband", group, a)["changed"]
    denied(a)
    assert len(call("chat.list", private, x)["messages"]) == 1
    assert all(n["group_id"] is None for n in notices(b)["notifications"])
    assert call("friend.remove", to_a, b)["changed"]
    assert not friends(a) and not friends(b)

    with ThreadPoolExecutor(2) as pool:
        jobs = [
            pool.submit(call, "friend.request", target, token, status=(200, 409))
            for target, token in ((to_a, b), (to_b, a))
        ]
        assert sum(job.result().get("changed", False) for job in jobs) == 1
    assert sorted([friends(a)[0]["state"], friends(b)[0]["state"]]) == [
        "incoming",
        "outgoing",
    ]
    call("friend.remove", to_b, a)
    call("friend.remove", to_a, b)
    for _ in range(65):
        call("friend.request", to_b, a)
        call("friend.remove", to_b, a)
    assert notices(b)["unread"] == len(notices(b)["notifications"]) == 64
    for i in range(15):
        call("group.create", {"name": str(i)}, a)
    with ThreadPoolExecutor(2) as pool:
        jobs = [
            pool.submit(call, "group.create", {"name": "last"}, a, status=(200, 409))
            for _ in range(2)
        ]
        assert sum("group_id" in job.result() for job in jobs) == 1
    assert len(call("group.list", {}, a)["groups"]) == 16


def check_disabled_target(sql, call, register):
    sender, target = register(), register()
    a, b = sender["token"], target["token"]
    player = target["id"]
    to_b = {"player_id": player}

    def reject(operation, body, status, code):
        before = call("notification.list", {}, b)
        # Simulate admin.access changing the flag while a request is waiting.
        result = while_blocked(
            sql,
            "social",
            f"PERFORM id FROM keldryon.accounts WHERE id={player} FOR UPDATE;",
            f"UPDATE keldryon.accounts SET disabled=true WHERE id={player};",
            lambda: call(operation, body, a, status=status),
        )
        assert result == {"error": code}
        # This fixture changes only the flag, leaving sessions available after reset.
        sql(f"UPDATE keldryon.accounts SET disabled=false WHERE id={player}")
        assert call("notification.list", {}, b) == before

    reject("friend.request", to_b, 404, "not_found")
    assert not call("friend.list", {}, a)["players"]
    assert not call("friend.list", {}, b)["players"]
    assert call("friend.request", to_b, a)["changed"]
    assert call("friend.accept", {"player_id": sender["id"]}, b)["changed"]
    group = call("group.create", {"name": "Team"}, a)
    invite = {**group, **to_b}
    reject("group.invite", invite, 403, "forbidden")
    assert not call("group.list", {}, b)["groups"]
    assert call("group.invite", invite, a)["changed"]
    reject("group.invite", invite, 403, "forbidden")
    assert call("group.accept", group, b)["changed"]


def run_moderation(call, register, key, sql):
    owner, reader, peer, outside = (register() for _ in range(4))
    a, b, c, x = (p["token"] for p in (owner, reader, peer, outside))
    to_a = {"player_id": owner["id"]}
    to_b = {"player_id": reader["id"]}
    team = call("group.create", {"name": "Social"}, a)

    def send(token, text):
        return call("chat.send", {**team, "text": text}, token)["id"]

    def visible(token):
        return [m["id"] for m in call("chat.list", team, token)["messages"]]

    def inbox(token):
        return call("notification.list", {}, token)

    def report(ident):
        return {**team, "message_id": ident}

    early = send(a, "before admission")
    for person in (reader, peer):
        target = {"player_id": person["id"]}
        call("friend.request", target, a)
        call("friend.accept", to_a, person["token"])
        call("group.invite", {**team, **target}, a)
        call("group.accept", team, person["token"])

    call("chat.report", report(early), b, status=403)
    first = send(a, "visible")
    assert visible(b) == [first]
    call("chat.report", report(first), x, status=403)
    call("chat.report", report(first), a, status=403)
    call("chat.report", {**report(first), "text": "replaced"}, b, status=400)
    off_topic = call("group.create", {"name": "Other"}, b)
    call("chat.report", {**off_topic, "message_id": first}, b, status=403)
    assert not call("admin.reports", {}, key)["reports"]
    with ThreadPoolExecutor(3) as pool:
        jobs = [pool.submit(call, "chat.report", report(first), t) for t in (b, b, c)]
        assert all(j.result() == {"received": True} for j in jobs)
    assert (
        sql(f"SELECT count(*) FROM keldryon.chat_reports WHERE message_id={first}")
        == "1"
    )
    operator = call("admin.grant", {"role": "operator"}, key)
    support = call("admin.grant", {"role": "support"}, key)
    op = operator["token"]
    dismiss = {"message_id": first, "decision": "dismiss"}
    for token, status in ((a, 401), (b, 401), (x, 401), (support["token"], 403)):
        for action, body in (("reports", {}), ("resolve", dismiss)):
            call("admin." + action, body, token, status=status)
    entries = call("admin.reports", {}, op)["reports"]
    assert len(entries) == 1 and entries[0] == {
        "message_id": first,
        "sender_id": owner["id"],
        "text": "visible",
        "created_at": entries[0]["created_at"],
    }
    assert call("admin.resolve", dismiss, op)["changed"]
    assert not call("admin.resolve", dismiss, op)["changed"]
    call("admin.resolve", {**dismiss, "decision": "remove"}, op, status=409)
    assert call("chat.report", report(first), b) == {"received": True}
    assert not call("admin.reports", {}, key)["reports"] and visible(b) == [first]

    second = send(a, "remove me")
    call("chat.report", report(second), b)
    remove = {"message_id": second, "decision": "remove"}
    revoke_during_review(sql, call, key, operator, remove)
    assert second not in visible(a) and visible(b) == visible(c) == [first]
    assert (
        sql(f"SELECT body FROM keldryon.group_messages WHERE id={second}")
        == "[removed]"
    )
    call("chat.report", report(second), b, status=403)
    assert call("admin.revoke_staff", {"id": support["id"]}, key)["changed"]
    for staff in (support, operator):
        call("admin.reports", {}, staff["token"], status=401)
    call("admin.resolve", remove, op, status=401)

    # A personal mute alone does not prevent invitations. Preserve an unrelated
    # pair's notifications, membership and message visibility across the block.
    assert call("chat.mute", to_a, b)["changed"]
    assert not visible(b) and first in visible(c)
    call("chat.report", report(first), b, status=403)
    other_group = call("group.create", {"name": "Second group"}, a)
    kicked = {**other_group, **to_b}
    assert call("group.invite", kicked, a)["changed"]
    assert call("group.accept", other_group, b)["changed"]
    group = call("group.create", {"name": "Invitation"}, a)
    invite = {**group, **to_b}
    assert call("group.invite", invite, a)["changed"]
    lobby = call("lobby.create", {"capacity": 3}, a)
    seat = {**lobby, "account_id": reader["id"]}
    assert call("lobby.invite", seat, a)["invited"]
    party = call("party.create", {"capacity": 3}, a)
    assert call("party.invite", {**party, **to_b}, a)["changed"]
    assert call("friend.remove", to_a, b)["changed"]
    assert call("friend.request", to_b, a)["changed"]
    inboxes = [inbox(t) for t in (a, b)]
    assert call("chat.unmute", to_a, b)["changed"]
    prior = send(a, "just before block")
    assert visible(b) == [prior]
    with ThreadPoolExecutor(2) as pool:
        pending = pool.submit(call, "friend.block", to_a, b)
        racing = pool.submit(send, a, "concurrent")
        assert pending.result()["changed"] and racing.result() in visible(c)
    assert not call("friend.block", to_a, b)["changed"]
    assert call("friend.blocks", {}, b)["players"] == [
        {**to_a, "blocked": True, "muted": False}
    ]
    assert not call("friend.blocks", {}, a)["players"]
    assert not call("lobby.invitations", {}, b)["invitations"]
    assert not call("party.invitations", {}, b)["invites"]
    call("party.accept", party, b, status=404)
    for operation, body, token in (
        ("lobby.invite", seat, a),
        ("party.invite", {**party, **to_b}, a),
        ("lobby.join", lobby, b),
        ("friend.accept", to_a, b),
        ("friend.request", to_b, a),
        ("friend.request", to_a, b),
        ("group.invite", invite, a),
        ("group.accept", group, b),
    ):
        call(operation, body, token, status=403)
    assert call("group.kick", kicked, a)["changed"]
    call("group.members", other_group, b, status=403)
    hidden = send(a, "blocked")
    control = send(c, "control")
    assert visible(b) == [control] and visible(c)[-2:] == [hidden, control]
    assert [inbox(t) for t in (a, b)] == inboxes
    call("chat.report", report(hidden), b, status=403)
    assert call("friend.unblock", to_a, b)["changed"]
    assert visible(b) == [control]
    assert [inbox(t) for t in (a, b)] == inboxes
    assert not call("friend.accept", to_a, b)["changed"]
    call("group.accept", group, b, status=403)
    call("lobby.join", lobby, b, status=403)
    call("party.accept", party, b, status=404)
    assert call("lobby.invite", seat, a)["invited"]
    assert call("friend.request", to_b, a)["changed"]
    assert inbox(b)["unread"] == inboxes[1]["unread"] + 1
    sent = send(a, "new")
    assert visible(b) == [control, sent]
    call("chat.report", report(sent), b)
    for i in range(50):
        send(a, str(i))
    call("chat.report", report(sent), b, status=403)
    assert not call("admin.reports", {}, key)["reports"]
    assert (
        sql(
            f"SELECT count(*) FROM keldryon.message_hides WHERE viewer_id={reader['id']}"
        )
        == "0"
    )
    last = visible(b)[-1]
    call("chat.report", report(last), b)
    assert call("group.disband", team, a)["changed"]
    assert not call("admin.reports", {}, key)["reports"]

    # A still-accepted friendship cannot bypass a block. Each player owns
    # their settings and the explicit mute survives both directions clearing.
    assert call("friend.accept", to_a, b)["changed"]
    assert call("friend.block", to_b, a)["changed"]
    assert call("friend.block", to_a, b)["changed"]
    assert call("chat.mute", to_a, b)["changed"]
    assert call("friend.unblock", to_a, b)["changed"]
    assert call("friend.blocks", {}, b)["players"] == [
        {**to_a, "blocked": False, "muted": True}
    ]
    before = inbox(b)
    call("group.invite", invite, a, status=403)
    call("party.invite", {**party, **to_b}, a, status=403)
    assert inbox(b) == before
    assert call("friend.unblock", to_b, a)["changed"]
    assert call("group.invite", invite, a)["changed"]
    assert call("party.invite", {**party, **to_b}, a)["changed"]
    assert call("chat.unmute", to_a, b)["changed"]
    assert not call("friend.blocks", {}, b)["players"]


def revoke_during_review(sql, call, key, operator, decision):
    # Hold the report after the reviewer locks their grant. Release it only
    # when PostgreSQL sees the owner's DELETE waiting behind that reviewer.
    def race():
        with ThreadPoolExecutor(1) as pool:
            review = pool.submit(call, "admin.resolve", decision, operator["token"])
            deadline = time.monotonic() + 4
            while sql("SELECT pg_try_advisory_xact_lock(384271, 7)") == "t":
                assert not review.done() and time.monotonic() < deadline
                time.sleep(0.01)
            assert call("admin.revoke_staff", {"id": operator["id"]}, key)["changed"]
            assert review.result() == {"changed": True}

    while_blocked(
        sql,
        "social",
        "LOCK TABLE keldryon.chat_reports IN ACCESS EXCLUSIVE MODE;",
        """
        WHILE NOT EXISTS (
            SELECT FROM pg_locks reviewer JOIN pg_locks owner
              ON reviewer.pid = ANY(pg_blocking_pids(owner.pid))
            WHERE reviewer.locktype='advisory' AND reviewer.granted
              AND reviewer.classid=384271 AND reviewer.objid=7 AND reviewer.objsubid=2
              AND owner.relation='keldryon.staff'::regclass AND owner.mode='RowExclusiveLock'
        ) LOOP
            IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'Missing staff wait'; END IF;
            PERFORM pg_sleep(0.01);
        END LOOP;
        """,
        race,
    )
