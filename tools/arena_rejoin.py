"""Recover active Arena seats on real loopback WebSockets and disposable PostgreSQL 16."""

from contextlib import ExitStack
from functools import partial
import base64
import http.client
import os
import signal
import socket
import sys
from time import monotonic, sleep

import alpha
import failover
from load import Guest, HOST, frame
import postgres
import projects
from scenarios.dispatch import start
from scenarios.waits import while_blocked


class Seat(Guest):
    def __init__(self, stack, port, key, token, expected=101):
        self.sock = stack.enter_context(socket.create_connection((HOST, port), 4))
        self.reader = stack.enter_context(self.sock.makefile("rb"))
        self.match_id = key["match_id"]
        self.sock.sendall(
            b"GET /arena HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n"
            b"Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: "
            + base64.b64encode(os.urandom(16))
            + b"\r\nAuthorization: Bearer "
            + token.encode("ascii")
            + b"\r\nX-Keldryon-Match: "
            + str(self.match_id).encode()
            + b"\r\n\r\n"
        )
        code = int(self.reader.readline(256).split()[1])
        assert code == expected, f"Arena upgrade expected {expected}, got {code}"
        http.client.parse_headers(self.reader)

    def send(self, seq, run=True):
        self.sock.sendall(frame(dict(seq=seq, run=run)))

    def state(self, **expected):
        event = self.read()
        assert event["event"] == "state" and event["match_id"] == self.match_id
        assert event["ticks"] == len(event["inputs"])
        assert all(0 <= m <= 3 for m in event["inputs"])
        assert event["positions"] == [
            sum(bool(m & bit) for m in event["inputs"]) for bit in (1, 2)
        ]
        assert all(event[k] == v for k, v in expected.items()), (
            f"Unexpected {list(expected)}"
        )
        return event

    def fenced(self, seq):
        try:
            self.send(seq)
            assert self.reader.read(1) in (b"", b"\x88")
        except (BrokenPipeError, ConnectionResetError):
            pass

    def disconnect(self):
        self.sock.shutdown(socket.SHUT_RDWR)


def pair(stack, port, key, tokens):
    a, b = (Seat(stack, port, key, t) for t in tokens)
    a.state(seat=0, ready=False)
    initial = b.state(seat=1, ready=True)
    a.state(seat=0, ready=True)
    return a, b, initial


def wait_for(condition):
    limit = monotonic() + 5
    while not condition():
        assert monotonic() < limit, "Arena synchronization timed out"
        sleep(0.025)


def settle(a, b, key, call, tokens, sql, port):
    # Lane two has one accepted step. Lane one has a move and a no-op.
    for n in range(3, 12):
        a.send(n)
        result = a.state(accepted=[n, 1], positions=[n - 1, 1], terminal=n == 11)
    assert result["winner_id"] == call("auth.me", {}, tokens[0])["id"]
    assert result["inputs"] == [1, 2] + [1] * 9
    while not (other := b.state())["terminal"]:
        pass
    assert other == dict(result, seat=1)
    with ExitStack() as replay:
        for i in (0, 1, 0):
            assert Seat(replay, port, key, tokens[i]).state() == dict(result, seat=i)
    assert call("match.get", key, tokens[1])["winner_id"] == result["winner_id"]
    assert call("wallet.get", {}, tokens[0]) == {"coins": 10}
    assert call("wallet.get", {}, tokens[1]) == {"coins": 0}
    mid = key["match_id"]
    assert (
        sql(f"""SELECT count(*),sum(points),sum(coins) FROM keldryon.wallet_ledger
         JOIN keldryon.arena_results USING(match_id)
         JOIN keldryon.item_grants USING(match_id)
         WHERE match_id={mid} AND ticks=11""")
        == b"1|1|10"
    )
    return {
        k: result[k]
        for k in ("positions", "ticks", "inputs", "accepted", "held", "mode")
    }


def control(game, sql):
    with alpha.start(game) as (port, call, register), ExitStack() as stack:
        key, tokens = start(call, register, "arena")
        a, b, _ = pair(stack, port, key, tokens)
        a.send(1)
        a.state(accepted=[1, 0])
        b.state(accepted=[1, 0])
        b.send(1)
        b.state(accepted=[1, 1])
        a.state(accepted=[1, 1])
        a.send(2, False)
        a.state(accepted=[2, 1])
        return settle(a, b, key, call, tokens, sql, port)


def interrupted(game, sql):
    with (
        failover.node(game) as (process, owner),
        alpha.start(dict(game, KELDRYON_ARENA_RESUME="fixed")) as (
            target,
            peer,
            register,
        ),
        ExitStack() as stack,
    ):
        port = owner.args[0]
        accounts = [register(), register()]
        key, tokens = start(owner, iter(accounts).__next__, "arena")
        mid = key["match_id"]
        Seat(stack, port, key, register()["token"], 404)
        Seat(stack, port, key, "invalid", 401)
        a, b, first = pair(stack, port, key, tokens)
        owner(
            "admin.allocate",
            dict(key, server="local"),
            game["KELDRYON_ADMIN_TOKEN"],
            status=409,
        )
        Seat(stack, target, key, tokens[0], 409)
        saved = sql(f"SELECT deadline FROM keldryon.matches WHERE match_id={mid}")
        a.disconnect()
        b.state(ready=False)
        b.send(1)
        b.state(ready=False, accepted=[0, 0])
        a = Seat(stack, port, key, tokens[0])
        a.state(ready=True, accepted=[0, 0], ticks=0)
        b.state(ready=True)
        a.send(2)
        a.state(accepted=[0, 0])
        a.send(1)
        # Observe the durable write on the other connection, discard the sender's response.
        b.state(accepted=[1, 0], positions=[1, 0])
        a.disconnect()
        b.state(ready=False)
        a = Seat(stack, port, key, tokens[0])
        a.state(accepted=[1, 0], ticks=1)
        b.state(ready=True)
        a.send(1)
        a.state(accepted=[1, 0], ticks=1)
        replaced = a
        a = Seat(stack, port, key, tokens[0])
        a.state(ready=True, accepted=[1, 0])
        replaced.fenced(2)
        old = tokens[0]
        login = {k: accounts[0][k] for k in ("name", "secret")}
        tokens[0] = owner("auth.login", login)["token"]
        fresh = Seat(stack, port, key, tokens[0])
        fresh.state(accepted=[1, 0], ready=True)
        a.fenced(2)
        Seat(stack, port, key, old, 401)
        b.send(1)
        b.state(accepted=[1, 1], positions=[1, 1])
        fresh.state(accepted=[1, 1])
        failover.stop(process, signal.SIGSTOP, monotonic())
        try:
            fresh.send(2)
            wait_for(lambda: peer("match.route", key, tokens[1])["owner"] is None)
            new = Seat(stack, target, key, tokens[0])
            snapshot = new.state(
                ready=False, seat=0, accepted=[1, 1], positions=[1, 1], mode="turn"
            )
            assert snapshot["epoch"] > first["epoch"]
            new.send(2)
            new.state(ready=False, accepted=[1, 1])
            neighbor = Seat(stack, target, key, tokens[1])
            neighbor.state(ready=True, accepted=[1, 1], seat=1)
            new.state(ready=True)
        finally:
            process.send_signal(signal.SIGCONT)
        Seat(stack, port, key, tokens[0], 409)
        assert (
            sql(f"SELECT deadline FROM keldryon.matches WHERE match_id={mid}") == saved
        )
        # Repeat both loss boundaries under the replacement owner.
        new.disconnect()
        neighbor.state(ready=False, accepted=[1, 1])
        new = Seat(stack, target, key, tokens[0])
        new.state(accepted=[1, 1], ready=True)
        neighbor.state(ready=True)
        new.send(2, False)
        neighbor.state(accepted=[2, 1], positions=[1, 1])
        new.disconnect()
        neighbor.state(ready=False)
        new = Seat(stack, target, key, tokens[0])
        new.state(accepted=[2, 1], positions=[1, 1], ready=True)
        new.send(2)
        new.state(accepted=[2, 1], positions=[1, 1])
        result = settle(new, neighbor, key, peer, tokens, sql, target)
    with alpha.start(game) as (port, call, _), ExitStack() as replay:
        Seat(replay, port, key, tokens[0]).state(
            terminal=True, accepted=[11, 1], positions=[10, 1]
        )
        assert call("wallet.get", {}, tokens[0]) == {"coins": 10}
    return result


def boundaries(game, sql):
    with alpha.start(game) as (port, call, register), ExitStack() as stack:
        key, tokens = start(call, register, "sparks")
        Seat(stack, port, key, tokens[0], 409)
        key, tokens = start(call, register, "arena")
        call("admin.allocate", dict(key, server="local"), game["KELDRYON_ADMIN_TOKEN"])
        Seat(stack, port, key, tokens[0], 409)
        key, tokens = start(call, register, "arena")
        mid = key["match_id"]
        a, b, _ = pair(stack, port, key, tokens)
        call("auth.logout", {}, tokens[0])
        a.fenced(1)
        b.state(ready=False, ticks=0)
        Seat(stack, port, key, tokens[0], 401)
        sql(f"UPDATE keldryon.match_rules SET revision=999 WHERE match_id={mid}")
        Seat(stack, port, key, tokens[1], 409)
        sql(f"UPDATE keldryon.match_rules SET revision=1 WHERE match_id={mid}")
        sql(f"UPDATE keldryon.matches SET deadline=now() WHERE match_id={mid}")
        Seat(stack, port, key, tokens[1], 410)
        assert call("match.get", key, tokens[1])["state"] == "expired"
        assert call("wallet.get", {}, tokens[1]) == {"coins": 0}
        key, tokens = start(call, register, "arena")
        Seat(stack, port, key, tokens[0]).state(ready=False)
        sql(
            f"UPDATE keldryon.arena_snapshots SET checksum=sha256('bad') WHERE match_id={key['match_id']}"
        )
        Seat(stack, port, key, tokens[1], 503)


def expire_before_claim(game, sql):
    with alpha.start(game) as (port, call, register), ExitStack() as stack:
        accounts = [register(), register()]
        key, tokens = start(call, iter(accounts).__next__, "arena")
        mid = key["match_id"]
        actor = accounts[0]["id"]
        while_blocked(
            lambda query: sql(query).decode(),
            "game",
            f"PERFORM 1 FROM keldryon.matches WHERE match_id={mid} FOR UPDATE;",
            f"UPDATE keldryon.sessions SET expires_at=clock_timestamp() WHERE account_id={actor};",
            lambda: Seat(stack, port, key, tokens[0], 401),
        )
        assert (
            sql(f"""SELECT dispatched, s.body IS NULL FROM keldryon.match_rules
            LEFT JOIN keldryon.arena_snapshots s USING(match_id) WHERE match_id={mid}""")
            == b"f|t"
        )
        login = {k: accounts[0][k] for k in ("name", "secret")}
        tokens[0] = call("auth.login", login)["token"]
        _, _, first = pair(stack, port, key, tokens)
        assert first["accepted"] == [0, 0]


def fixed(game):
    with (
        alpha.start(dict(game, KELDRYON_ARENA_RESUME="fixed")) as (
            port,
            call,
            register,
        ),
        ExitStack() as stack,
    ):
        key, tokens = start(call, register, "arena")
        a, b, first = pair(stack, port, key, tokens)
        assert first["mode"] == "fixed"
        a.send(1)
        while not (event := a.state())["held"][0]:
            assert not event["terminal"]
        a.disconnect()
        while (paused := b.state())["ready"]:
            pass
        assert not paused["terminal"] and paused["accepted"] == [1, 0]
        sleep(0.25)
        restored = Seat(stack, port, key, tokens[0])
        restored.state(ready=True, held=[True, False], inputs=paused["inputs"])
        while not (event := restored.state())["terminal"]:
            pass
        assert event["positions"] == [10, 0] and event["inputs"][-10:] == [1] * 10
        assert call("wallet.get", {}, tokens[0]) == {"coins": 10}


def drill(folder, root, env):
    _, query, project, _ = projects.provision(folder, root, env)
    game = project("first", projects.A)
    sql = partial(query, "first")
    with alpha.start(game) as (port, call, register), ExitStack() as stack:
        key, tokens = start(call, register, "arena")
        Seat(stack, port, key, tokens[0], 404)
    game["KELDRYON_ARENA_RESUME"] = "1"
    assert control(game, sql) == interrupted(game, sql)
    boundaries(game, sql)
    expire_before_claim(game, sql)
    fixed(game)
    print("Arena rejoin OK, both clocks, fenced takeover and one award")


if __name__ == "__main__":
    postgres.require(
        __debug__ and len(sys.argv) == 1, "Usage: python3 -B tools/arena_rejoin.py"
    )
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(drill)
