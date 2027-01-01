"""Local two-seat race and bounded worker drill. See docs/arena.md."""

import base64
import hashlib
import http.client
import json
import os
import secrets
import signal
import socket
import subprocess
import sys
from contextlib import ExitStack, contextmanager
from pathlib import Path
from time import perf_counter_ns, sleep


# Trusted pressure fixture, started only with Python's isolated standard library.
# Keep the child path independent of the project, host configuration and clients.
def pressure_fixture():
    import resource

    if (
        not sys.flags.isolated
        or not sys.flags.no_site
        or any(key.startswith("KELDRYON_") for key in os.environ)
    ):
        return 1
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    resource.setrlimit(resource.RLIMIT_CPU, (1, 1))
    if resource.getrlimit(resource.RLIMIT_CPU) != (1, 1):
        return 1
    os.write(1, b"R")
    command = sys.stdin.buffer.readline(65)
    if len(command) > 64:
        return 10
    if command == b"probe\n":
        return 0
    if command == b"memory\n":
        # One fixed allocation. Keep it resident until the supervisor stops us.
        pages = bytearray(64 * 1024 * 1024)
        os.write(1, b"A")
        sys.stdin.buffer.read(1)
        del pages
        return 1
    if command == b"time\n":
        os.write(1, b"A")
        until = perf_counter_ns() + 2_000_000_000
        while perf_counter_ns() < until:
            pass
        return 1
    if command == b"output\n":
        os.write(1, b"A" + b"x" * 63)
        sys.stdin.buffer.read(1)
        return 1
    return 1


if __name__ == "__main__" and sys.argv[1:] == ["--fixture"]:
    sys.exit(pressure_fixture())


if __package__:
    from .load import Guest, HOST, frame
else:
    from load import Guest, HOST, frame

BINARY = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug" / "keldryon"


def check(ok):
    if not ok:
        raise ValueError("unexpected arena response")


class Player(Guest):
    def __init__(self, stack, port, ticket, reject=False):
        self.sock = stack.enter_context(socket.create_connection((HOST, port), 2))
        self.reader = stack.enter_context(self.sock.makefile("rb"))
        key = base64.b64encode(os.urandom(16))
        self.sock.sendall(
            b"GET /arena HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\n"
            b"Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: "
            + key
            + b"\r\nAuthorization: Bearer "
            + ticket.encode("ascii")
            + b"\r\n\r\n"
        )
        status = self.reader.readline(256)
        if reject:
            check(status.startswith(b"HTTP/1.1 401 "))
            return
        check(status.startswith(b"HTTP/1.1 101 "))
        headers = http.client.parse_headers(self.reader)
        digest = hashlib.sha1(key + b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11").digest()
        check(headers["Sec-WebSocket-Accept"] == base64.b64encode(digest).decode())


def snapshot(peers, tick, positions):
    a, b = (peer.read() for peer in peers)
    check(a == b and a["event"] == "state" and a["ticks"] == tick)
    check(a["positions"] == positions and a["terminal"] == (10 in positions))
    if not a["terminal"]:
        check(a["winner_id"] is None and "inputs" not in a)
    return a


def play(port, first_ticket, second_ticket, winner=0, pause=0, commands=None):
    """Connect the two real clients and return their common final state."""
    with ExitStack() as stack:
        peers = [Player(stack, port, key) for key in (first_ticket, second_ticket)]
        initial = snapshot(peers, 0, [0, 0])
        if pause:
            sleep(pause)
        if commands is None:
            commands = ({"run": True}, {"run": False})
        peers[winner].sock.sendall(frame(commands[0]))
        peers[1 - winner].sock.sendall(frame(commands[1]))
        moving = False
        positions = [0, 0]
        inputs = []
        for tick in range(1, 241):
            a, b = (peer.read() for peer in peers)
            check(a == b and a["event"] == "state" and a["ticks"] == tick)
            check(a["match_id"] == initial["match_id"])
            moving |= a["positions"][winner] > 0
            positions[winner] += int(moving)
            inputs.append((1 << winner) if moving else 0)
            check(a["positions"] == positions and a["terminal"] == (10 in positions))
            if a["terminal"]:
                check(a["inputs"] == inputs and a["winner_id"] is not None)
                return a
            check(a["winner_id"] is None)
    raise ValueError("race did not finish")


@contextmanager
def arena(*, assignment=None, **options):
    setup = assignment or dict(
        match_id=7,
        first_id=8,
        second_id=9,
        first_ticket=secrets.token_hex(16),
        second_ticket=secrets.token_hex(16),
        **options,
    )
    tickets = [setup["first_ticket"], setup["second_ticket"]]
    with subprocess.Popen(
        [BINARY, "arena"],
        env={},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as process:
        try:
            process.stdin.write(json.dumps(setup).encode() + b"\n")
            process.stdin.close()
            ready = json.loads(process.stdout.readline(256))
            port = ready["port"]
            check(ready == {"event": "ready", "port": port} and 0 < port <= 65535)
            yield process, port, tickets
            check(process.wait(2) == 0)
            check(not process.stdout.read(1) and not process.stderr.read(1))
            with socket.socket() as test:
                test.settimeout(1)
                check(test.connect_ex((HOST, port)) != 0)
        finally:
            if process.poll() is None:
                process.kill()
                process.wait(2)


def receipt(process, ticks, reason=None, winner=8):
    check(process.wait(2) == 0)
    result = json.loads(process.stdout.readline(256))
    elapsed = result.pop("simulation_ns")
    check(type(elapsed) is int and elapsed >= 0)
    expected = {"match_id": 7, "ticks": ticks}
    if reason:
        expected.update(event="stopped", reason=reason)
    else:
        expected.update(event="result", winner_id=winner)
    check(result == expected)
    return elapsed


def functional():
    for seat, pause in enumerate([0, 0.25]):
        with arena() as (process, port, tickets):
            final = play(port, *tickets, winner=seat, pause=pause)
            check(final["winner_id"] == 8 + seat and final["match_id"] == 7)
            if pause:
                check(final["ticks"] >= 14)
            measured = receipt(process, final["ticks"], winner=8 + seat)
            check(0 < measured < 100_000_000)

    # Reject a foreign credential and a replay without displacing the pair.
    with arena(mode="turn") as (process, port, keys), ExitStack() as stack:
        Player(stack, port, secrets.token_hex(16), reject=True)
        other = Player(stack, port, keys[1])
        Player(stack, port, keys[1], reject=True)
        first = Player(stack, port, keys[0])
        peers = [first, other]
        snapshot(peers, 0, [0, 0])
        first.sock.sendall(frame({"run": True, "winner_id": 8}))
        receipt(process, 0, "protocol")

    for data, reason in [
        (frame([True]), "protocol"),
        (frame({"run": "x" * 129}), "input_limit"),
        (frame({"run": False}) * 513, "input_limit"),
    ]:
        with arena(mode="turn") as (process, port, keys), ExitStack() as stack:
            peers = [Player(stack, port, key) for key in keys]
            snapshot(peers, 0, [0, 0])
            peers[0].sock.sendall(data)
            receipt(process, 0, reason)

    with arena(mode="turn", wall_ms=150) as (process, port, keys), ExitStack() as stack:
        peers = [Player(stack, port, key) for key in keys]
        snapshot(peers, 0, [0, 0])
        check(receipt(process, 0, "time_limit") == 0)

    # Pause only our own child. The controlled-clock test checks the exact
    # catch-up bound independently of wall-clock jitter in this measurement.
    with arena(journal_bytes=4) as (process, port, keys), ExitStack() as stack:
        peers = [Player(stack, port, key) for key in keys]
        snapshot(peers, 0, [0, 0])
        process.send_signal(signal.SIGSTOP)
        try:
            pid, status = os.waitpid(process.pid, os.WUNTRACED)
            check(pid == process.pid and os.WIFSTOPPED(status))
            start = perf_counter_ns()
            with arena() as (other, local, tickets):
                final = play(local, *tickets)
                neighbor_ns = perf_counter_ns() - start
                check(final["winner_id"] == 8)
                receipt(other, final["ticks"])
        finally:
            process.send_signal(signal.SIGCONT)
        for tick in range(1, 5):
            snapshot(peers, tick, [0, 0])
        check(0 < receipt(process, 4, "memory_limit") < neighbor_ns)
    print(
        "arena fixed=3 turn_idle=ok tickets=ok time=ok journal=ok",
        f"paused_neighbor_ms={neighbor_ns / 1e6:.2f}",
    )


def resident_kib(pid):
    sample = subprocess.run(
        ["/bin/ps", "-o", "rss=", "-p", str(pid)],
        env={},
        capture_output=True,
        timeout=1,
        check=True,
    )
    return int(sample.stdout)


FIXTURE = [sys.executable, "-I", "-S", __file__, "--fixture"]


def require_isolation():
    if sys.platform not in ("darwin", "linux"):
        raise RuntimeError("isolation unavailable")
    check(resident_kib(os.getpid()) > 0)
    # Verify the limits can actually be installed before starting a live race.
    probe = subprocess.run(
        FIXTURE, input=b"probe\n", env={}, capture_output=True, timeout=2, check=True
    )
    check(probe.stdout == b"R" and not probe.stderr)


def pressure(command, neighbor):
    import select

    with subprocess.Popen(
        FIXTURE,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        env={},
        bufsize=0,
    ) as child:
        try:
            check(select.select([child.stdout], [], [], 2)[0])
            check(child.stdout.read(1) == b"R")
            check(0 < resident_kib(child.pid) < 48 * 1024)
            started = perf_counter_ns()
            check(child.stdin.write(command) == len(command))
            if not select.select([child.stdout], [], [], 0.25)[0]:
                return "time_limit"
            marker = child.stdout.read(1)
            if not marker:
                check(child.wait(1) == 10)
                neighbor()
                return "input_limit"
            check(marker == b"A")
            neighbor()
            deadline = started + 250_000_000
            remaining = 64 - 2
            while perf_counter_ns() < deadline:
                check(child.poll() is None)
                if resident_kib(child.pid) > 48 * 1024:
                    return "memory_limit"
                if select.select([child.stdout], [], [], 0.01)[0]:
                    data = child.stdout.read(remaining + 1)
                    check(data)
                    remaining -= len(data)
                    if remaining < 0:
                        return "output_limit"
            return "time_limit"
        finally:
            if child.poll() is None:
                child.kill()
            child.wait(2)


def isolation():
    require_isolation()
    cases = [
        (b"time\n", "time_limit"),
        (b"memory\n", "memory_limit"),
        (b"x" * 65, "input_limit"),
        (b"output\n", "output_limit"),
    ]
    timings = []
    outcomes = []
    with arena(mode="turn") as (process, port, keys), ExitStack() as stack:
        peers = [Player(stack, port, key) for key in keys]
        snapshot(peers, 0, [0, 0])

        def advance():
            tick = len(timings) + 1
            start = perf_counter_ns()
            peers[0].sock.sendall(frame({"run": True}))
            event = snapshot(peers, tick, [tick, 0])
            timings.append(perf_counter_ns() - start)
            check(event["match_id"] == 7)
            return event

        advance()
        for command, expected in cases * 2:
            actual = pressure(command, advance)
            check(actual == expected)
            outcomes.append(actual)
        final = advance()
        check(final["inputs"] == [1] * 10 and final["winner_id"] == 8)
        receipt(process, 10)
    print(
        "isolation",
        *(f"{name}={outcomes.count(name)}" for _, name in cases),
        f"neighbor_steps={len(timings)} neighbor_max_us={max(timings) / 1000:.1f}",
    )


def deadline(*_):
    raise TimeoutError


if __name__ == "__main__":
    if sys.argv[1:] not in ([], ["--isolation"]):
        sys.exit("usage: python3 -B tools/arena.py [--isolation]")
    try:
        signal.signal(signal.SIGALRM, deadline)
        signal.alarm(30)
        if sys.argv[1:]:
            isolation()
        else:
            functional()
    except (Exception, KeyboardInterrupt) as error:
        stage = "isolation" if sys.argv[1:] else "arena"
        sys.exit(f"{stage} failed or unavailable ({type(error).__name__})")
    finally:
        signal.alarm(0)
