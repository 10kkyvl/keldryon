"""Exercise private lobby sockets on loopback with disposable PostgreSQL 16."""

import base64
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack, closing
from functools import partial
import http.client
import os
import signal
import socket
import sys
import time

import alpha
import load
import postgres
import projects


class Player(load.Guest):
    def __init__(
        self, stack, port, account, lobby, status=101, *, extra="", path="/lobby"
    ):
        self.sock = stack.enter_context(socket.create_connection((load.HOST, port), 5))
        self.reader = stack.enter_context(self.sock.makefile("rb"))
        key = base64.b64encode(os.urandom(16)).decode()
        self.sock.sendall(
            (
                f"GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n"
                f"Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n"
                f"Authorization: Bearer {account['token']}\r\n"
                f"X-Keldryon-Lobby: {lobby}\r\n{extra}\r\n"
            ).encode()
        )
        actual = int(self.reader.readline(256).split()[1])
        assert actual == status, f"Upgrade expected {status}, received {actual}"
        headers = http.client.parse_headers(self.reader)
        if status != 101:
            if status == 429:
                assert headers["Retry-After"] == "60"
            return
        self.id = account["id"]
        assert self.read() == {"event": "joined", "lobby_id": lobby, "id": self.id}

    def ended(self):
        # No application frame, even when it was queued before the check.
        try:
            first = self.reader.read(1)
        except ConnectionResetError:
            return
        assert first in (b"", b"\x88"), "Unexpected delivery after losing access"


def say(sender, text, *peers):
    message = {"event": "message", "from": sender.id, "text": text}
    assert sender.call("say", text=text) == message
    for peer in peers:
        assert peer.read() == message


def expire_during_upgrade(sql, connect, account, lobby):
    # This is the only socket attempt. Wait for the actual shared-lock request
    # before moving the deadline into the past, then let the upgrade proceed.
    hold = f"""
        DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '4 seconds';
        BEGIN
            PERFORM pg_advisory_xact_lock(384271, 6);
            WHILE NOT EXISTS (
                SELECT FROM pg_locks WHERE locktype = 'advisory' AND NOT granted
                  AND classid = 384271 AND objid = 6 AND mode = 'ShareLock'
                  AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'No upgrade'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            UPDATE keldryon.sessions SET expires_at = now() WHERE account_id = {account["id"]};
        END $$;
    """
    with ThreadPoolExecutor(1) as pool:
        blocked = pool.submit(sql, hold)
        deadline = time.monotonic() + 4
        while sql("SELECT pg_try_advisory_xact_lock(384271, 6)") == b"t":
            assert not blocked.done() and time.monotonic() < deadline
            time.sleep(0.01)
        connect(account, lobby, 401)
        blocked.result(5)


def drill(folder, root, env):
    _, query, project, _ = projects.provision(folder, root, env)
    sql = partial(query, "first", user=projects.A)
    game = project("first", projects.A)
    with (
        alpha.start(game) as (port, call, register),
        alpha.start(dict(game, KELDRYON_RATE_LIMITS="1")) as (second, remote, _),
        ExitStack() as stack,
    ):
        connect = partial(Player, stack, port)
        owner, member, outsider, other = (register() for _ in range(4))
        key = call("lobby.create", {"capacity": 2}, owner["token"])
        lobby = key["lobby_id"]
        neighbor = call("lobby.create", {"capacity": 2}, other["token"])["lobby_id"]
        invitation = {**key, "account_id": member["id"]}
        call("lobby.invite", invitation, owner["token"])
        connect(member, lobby, 403)
        assert call("lobby.join", key, member["token"]) == key
        expire_during_upgrade(sql, connect, member, lobby)
        call("auth.me", {}, member["token"], status=401)
        member.update(
            call("auth.login", {"name": member["name"], "secret": member["secret"]})
        )
        assert call("lobby.current", {}, member["token"]) == key
        connect(outsider, lobby, 403)
        connect(other, lobby, 403)
        connect(owner, 0, 400)
        connect(owner, lobby, 400, extra="X-Keldryon-Lobby: 1\r\n")
        connect(owner, lobby, 401, extra="Authorization: Bearer invalid\r\n")
        connect(owner, lobby, 401, path="/v1/ws")
        with closing(http.client.HTTPConnection(load.HOST, port, timeout=3)) as conn:
            conn.request("POST", "/v1/guest", b"")
            ticket = conn.getresponse().read().decode()
        connect({"token": ticket}, lobby, 401)

        a, b, c = (
            connect(owner, lobby),
            connect(member, lobby),
            connect(other, neighbor),
        )
        guests = [load.Guest(stack, port) for _ in range(2)]
        room = guests[0].call("create")["room"]
        assert guests[1].call("join", room=room) == {"event": "joined", "room": room}
        for body in ({"from": owner["id"]}, {"lobby_id": neighbor}, {"room": room}):
            assert b.call("say", text="test", **body) == {
                "event": "error",
                "code": "invalid_command",
            }
        for text in ("", "é" * 513):
            assert b.call("say", text=text) == {
                "event": "error",
                "code": "invalid_text",
            }
        say(b, "é" * 512, a)
        say(a, "reply", b)
        say(c, "separate")
        load.broadcast({room: guests}, 1)

        # A replacement wins. Dropping the old socket cannot remove the new one.
        replacement = connect(member, lobby)
        b.ended()
        say(a, "replacement", replacement)
        assert remote("lobby.leave", key, member["token"]) == {"left": True}
        connect(member, lobby, 403)
        call("lobby.invite", invitation, owner["token"])
        call("lobby.join", key, member["token"])
        say(a, "new seat only")
        replacement.ended()
        b = connect(member, lobby)
        say(b, "returned", a)

        session = call("auth.sessions", {}, member["token"])["sessions"][0]
        next_session = call(
            "auth.login", {"name": member["name"], "secret": member["secret"]}
        )
        assert remote("auth.revoke", {"id": session["id"]}, next_session["token"]) == {
            "revoked": True
        }
        say(a, "after revocation")
        b.ended()
        connect(member, lobby, 401)
        fresh = connect(next_session, lobby)
        say(fresh, "fresh", a)
        rotated = remote(
            "auth.rotate", {"secret": member["secret"]}, next_session["token"]
        )
        fresh.ended()
        connect(next_session, lobby, 401)
        active = connect(rotated, lobby)
        say(a, "rotated", active)
        sql(
            f"UPDATE keldryon.lobby_members SET heartbeat_at=now()-interval '90 seconds' "
            f"WHERE account_id={member['id']}"
        )
        active.sock.sendall(load.frame({"op": "say", "text": "expired"}))
        active.ended()
        connect(rotated, lobby, 403)
        assert call("lobby.current", {}, rotated["token"]) == {"lobby_id": None}
        say(a, "still seated")
        say(c, "still separate")

        # Check shared account admission on a second listener with limits enabled.
        sql(
            f"UPDATE keldryon.request_windows SET used=240 WHERE subject={member['id']}"
        )
        Player(stack, second, rotated, lobby, 429)
        remote(
            "admin.access",
            {"id": other["id"], "disabled": True},
            game["KELDRYON_ADMIN_TOKEN"],
        )
        c.ended()
        connect(other, neighbor, 401)
        say(a, "owner")

        def admin(statement):
            return query("postgres", statement, "bootstrap")

        admin("ALTER DATABASE first ALLOW_CONNECTIONS false")
        try:
            admin(
                "SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname='first'"
            )
            a.sock.sendall(load.frame({"op": "say", "text": "offline"}))
            a.ended()
            connect(owner, lobby, 503)
            load.broadcast({room: guests}, 0)
        finally:
            admin("ALTER DATABASE first ALLOW_CONNECTIONS true")
        say(connect(owner, lobby), "reconnected")
    print(
        "Lobby room OK: membership, replacement, revocation, isolation, outage and recovery"
    )


if __name__ == "__main__":
    postgres.require(
        __debug__ and len(sys.argv) == 1, "Usage: python3 tools/lobby_room.py"
    )
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(drill)
