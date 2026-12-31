"""Bounded loopback relay benchmark. See docs/benchmarks.md."""

import base64
import hashlib
import http.client
import json
import os
import signal
import socket
import subprocess
import sys
from contextlib import ExitStack, closing
from itertools import cycle
from pathlib import Path
from time import perf_counter_ns

HOST = "127.0.0.1"
BINARY = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "release" / "keldryon"
WARMUP = 100
ROUNDS = 1000
MEMBERS = 8


def check(condition):
    if not condition:
        raise ValueError("unexpected relay response")


def frame(command):
    data = json.dumps(command, separators=(",", ":")).encode()
    mask = os.urandom(4)
    length = len(data)
    header = bytes([128 + length]) if length < 126 else b"\xfe" + length.to_bytes(2)
    return b"\x81" + header + mask + bytes(a ^ b for a, b in zip(data, cycle(mask)))


class Guest:
    def __init__(self, stack, port):
        with closing(http.client.HTTPConnection(HOST, port, timeout=2)) as connection:
            connection.request("POST", "/v1/guest", body=b"")
            with connection.getresponse() as reply:
                token = reply.read(33)
                check(reply.status == 201 and len(token) == 32)

        self.sock = stack.enter_context(socket.create_connection((HOST, port), 2))
        self.reader = stack.enter_context(self.sock.makefile("rb"))
        key = base64.b64encode(os.urandom(16))
        self.sock.sendall(
            b"GET /v1/ws HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n"
            b"Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: "
            + key
            + b"\r\nAuthorization: Bearer "
            + token
            + b"\r\n\r\n"
        )
        check(self.reader.readline(256).startswith(b"HTTP/1.1 101 "))
        headers = http.client.parse_headers(self.reader)
        digest = hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest()
        check(headers["Sec-WebSocket-Accept"] == base64.b64encode(digest).decode())
        hello = self.read()
        self.id = hello["id"]
        check(type(self.id) is int and hello == {"event": "hello", "id": self.id})

    def read(self):
        # These short events are always single, unmasked text frames.
        opcode, size = self.reader.read(2)
        check(opcode == 0x81 and size <= 126)
        if size == 126:
            size = int.from_bytes(self.reader.read(2))
            check(126 <= size <= 4096)
        data = self.reader.read(size)
        check(len(data) == size)
        return json.loads(data)

    def call(self, op, **body):
        self.sock.sendall(frame({"op": op, **body}))
        return self.read()


def setup(stack, port):
    rooms = {}
    for _ in range(2):
        guests = [Guest(stack, port) for _ in range(MEMBERS)]
        joined = guests[0].call("create")
        room = joined["room"]
        check(isinstance(room, str) and room and room not in rooms)
        check(joined == {"event": "joined", "room": room})
        for guest in guests[1:]:
            check(guest.call("join", room=room) == joined)
        rooms[room] = guests
    extra = Guest(stack, port)
    ids = {g.id for members in rooms.values() for g in members}
    check(len(ids) == 2 * MEMBERS and extra.id not in ids)
    return rooms, extra


def broadcast(rooms, sequence):
    text = str(sequence).zfill(128)
    sends = []
    for room, guests in rooms.items():
        sender = guests[sequence % MEMBERS]
        message = {"event": "message", "room": room, "from": sender.id, "text": text}
        sends.append(
            (sender, frame({"op": "say", "room": room, "text": text}), guests, message)
        )

    start = perf_counter_ns()
    for sender, data, _, _ in sends:
        sender.sock.sendall(data)
    for _, _, guests, message in sends:
        for guest in guests:
            check(guest.read() == message)
    return perf_counter_ns() - start


def overload(rooms, extra):
    room, guests = next(iter(rooms.items()))
    check(extra.call("join", room=room) == {"event": "error", "code": "room_full"})
    broadcast(rooms, ROUNDS + WARMUP)
    check(
        extra.call("say", room=room, text="probe")
        == {"event": "error", "code": "not_member"}
    )
    previous = guests[0]
    check(previous.call("leave") == {"event": "left"})
    check(extra.call("join", room=room) == {"event": "joined", "room": room})
    guests[0] = extra
    broadcast(rooms, 0)
    # The previous guest must still be responsive with no queued broadcast.
    check(previous.call("leave") == {"event": "left"})
    for members in rooms.values():
        for guest in members:
            check(guest.call("leave") == {"event": "left"})


def deadline(*_):
    raise TimeoutError


def main():
    stage = "startup"
    times = []
    signal.signal(signal.SIGALRM, deadline)
    signal.signal(signal.SIGTERM, deadline)
    start = perf_counter_ns()
    try:
        with subprocess.Popen(
            [BINARY],
            env={"KELDRYON_HOST": HOST, "KELDRYON_PORT": "0"},
            stdout=subprocess.PIPE,
            stderr=subprocess.DEVNULL,
        ) as proc:
            try:
                signal.alarm(30)
                ready = json.loads(proc.stdout.readline(256))
                port = ready["port"]
                check(ready == {"event": "ready", "port": port} and 0 < port <= 65535)
                stage = "setup"
                with ExitStack() as stack:
                    rooms, extra = setup(stack, port)
                    stage = "warmup"
                    for i in range(WARMUP):
                        broadcast(rooms, i)
                    stage = "delivery"
                    measured = perf_counter_ns()
                    for i in range(WARMUP, WARMUP + ROUNDS):
                        times.append(broadcast(rooms, i))
                    elapsed = perf_counter_ns() - measured
                    stage = "overload"
                    overload(rooms, extra)
                stage = "shutdown"
                proc.terminate()
                check(
                    proc.wait(5) == 0 and proc.stdout.read() == b'{"event":"stopped"}\n'
                )
            finally:
                signal.alarm(0)
                if proc.poll() is None:
                    proc.kill()
                    proc.wait(5)
    except (Exception, KeyboardInterrupt) as error:
        # Never include response data, tokens, addresses or filesystem paths.
        print(
            f"stage={stage} samples={len(times)} errors=1 cause={type(error).__name__}"
        )
        return 1

    times.sort()
    stats = {p: times[(ROUNDS * p + 99) // 100 - 1] / 1000 for p in (50, 95, 99)}
    print(
        f"samples={ROUNDS} deliveries={ROUNDS * 2 * MEMBERS} errors=0 "
        f"elapsed_ms={elapsed / 1e6:.2f} total_ms={(perf_counter_ns() - start) / 1e6:.2f} "
        f"p50_us={stats[50]:.2f} p95_us={stats[95]:.2f} p99_us={stats[99]:.2f} "
        "room_full=1 recovery=ok"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
