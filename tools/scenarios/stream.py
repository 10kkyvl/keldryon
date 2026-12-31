"""A long poll holds no player lock. Every returned snapshot is session-scoped."""

from concurrent.futures import ThreadPoolExecutor, as_completed
from threading import Event


def run(call, register, sql):
    a, b, c = register(), register(), register()
    first = b["token"]
    second = call("auth.login", {"name": b["name"], "secret": b["secret"]})["token"]
    op = "notification.wait"
    call(op, {"after": 0}, status=401)
    call(op, {"after": -1}, first, status=400)
    call(op, {"after": 0, "recipient_id": b["id"]}, c["token"], status=400)
    started = Event()

    def read(t, after=0, status=200):
        started.set()
        return call(op, {"after": after}, t, status=status)

    with ThreadPoolExecutor(2) as pool:
        pending = pool.submit(read, first)
        assert started.wait(2)
        call("friend.request", {"player_id": b["id"]}, a["token"])
        page = pending.result(timeout=5)
        assert not page["reset"] and len(page["events"]) == 1
        cursor = page["cursor"]
        assert (
            page["events"][0]["id"] == cursor
            and page["events"][0]["sender_id"] == a["id"]
        )
        assert read(second) == page
        assert read(c["token"], cursor) == {"cursor": 0, "reset": True, "events": []}
        assert call("notification.ack", {"id": cursor}, second)["changed"]
        assert not call("notification.ack", {"id": cursor}, first)["changed"]
        # The first 429 proves that 32 permits are outstanding. Revoke
        # before any success and verify every admitted wait checks again.
        with ThreadPoolExecutor(33) as waiters:
            replies = [
                waiters.submit(read, first, cursor, (401, 429)) for _ in range(33)
            ]
            first_reply = next(as_completed(replies, timeout=5))
            assert first_reply.result() == {"error": "rate_limited"}
            call("auth.logout", {}, first)
            for result in replies:
                if result is not first_reply:
                    assert result.result(timeout=5) == {"error": "unauthorized"}
        call("friend.request", {"player_id": b["id"]}, c["token"])
        newer = read(second, cursor)
        assert [x["sender_id"] for x in newer["events"]] == [c["id"]]
        assert newer["cursor"] > cursor
    # Fill exactly one history window, then force real trimming with a new event.
    sql(f"""INSERT INTO keldryon.notifications(recipient_id,sender_id,kind)
        SELECT {b["id"]},{a["id"]},'friend.request' FROM generate_series(1,62)""")
    assert not read(second, cursor)["reset"]
    call("friend.request", {"player_id": b["id"]}, register()["token"])
    gap = read(second, cursor)
    assert gap["reset"] and not gap["events"]
    latest = call("notification.list", {}, second)["notifications"]
    assert len(latest) == 64 and gap["cursor"] == latest[0]["id"]
