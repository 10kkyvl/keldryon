"""Count actual relay frames and reconcile a dedicated race with its durable receipt."""

from contextlib import ExitStack
from time import perf_counter_ns
import json
import subprocess
import sys

import alpha
import arena
import load

# Two seat inputs in the same order used by arena.play.
COMMANDS = ({"run": True}, {"run": False})


def encode(value):
    return json.dumps(value, separators=(",", ":")).encode()


def relay(port, count):
    with ExitStack() as sockets:
        group = [load.Guest(sockets, port) for _ in range(count)]
        room = group[0].call("create")["room"]
        for peer in group[1:]:
            assert peer.call("join", room=room)["room"] == room
        incoming = outgoing = delivered = expected_in = expected_out = 0
        start = perf_counter_ns()
        for i, action in enumerate(COMMANDS):
            source = group[i % count]
            text = encode(action).decode()
            request = dict(op="say", room=room, text=text)
            packet = load.frame(request)
            source.sock.sendall(packet)
            incoming += len(packet)
            # Independent framing formula for short masked and unmasked JSON.
            assert len(encode(request)) < 126
            expected_in += len(encode(request)) + 6
            event = {"event": "message", "room": room, "from": source.id, "text": text}
            assert len(encode(event)) < 126
            expected_out += (len(encode(event)) + 2) * count
            for peer in group:
                header = peer.reader.read(2)
                assert header[0] == 129 and header[1] < 126
                body = peer.reader.read(header[1])
                assert len(body) == header[1] and json.loads(body) == event
                outgoing += len(header) + len(body)
                delivered += 1
        elapsed = perf_counter_ns() - start
        assert (incoming, outgoing, delivered) == (expected_in, expected_out, count * 2)
        print(
            f"relay recipients={count} in={incoming} out={outgoing} deliveries={delivered} elapsed_ns={elapsed}"
        )


def run_worker(call, allocation, players, pause):
    key = {"match_id": allocation["match_id"]}
    server = allocation["server_token"]
    setup = {k: v for k, v in allocation.items() if k != "server_token"}
    with subprocess.Popen(
        [alpha.BINARY, "arena"],
        env={},
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    ) as child:
        try:
            child.stdin.write(encode(setup) + b"\n")
            child.stdin.close()
            ready = json.loads(child.stdout.readline(256))
            assert ready["event"] == "ready"
            for _ in range(2):
                assert call("server.started", key, server) == {"started": True}
            tickets = [call("arena.ticket", key, t) for t in players]
            assert tickets == [call("arena.ticket", key, t) for t in players]
            assert all(item["server"] == "local" for item in tickets)
            assert [t["ticket"] for t in tickets] == [
                setup["first_ticket"],
                setup["second_ticket"],
            ]
            start = perf_counter_ns()
            state = arena.play(
                ready["port"],
                *(t["ticket"] for t in tickets),
                pause=pause,
                commands=COMMANDS,
            )
            elapsed = perf_counter_ns() - start
            assert child.wait(3) == 0 and not child.stderr.read(1)
            outcome = json.loads(child.stdout.readline(512))
            assert outcome.pop("event") == "result" and not child.stdout.read(1)
            assert outcome["match_id"] == key["match_id"] == state["match_id"]
            assert outcome["winner_id"] == setup["first_id"] == state["winner_id"]
            assert outcome["ticks"] == state["ticks"]
            assert 0 <= outcome["simulation_ns"] <= elapsed
            return outcome, elapsed
        finally:
            if child.poll() is None:
                child.kill()
                child.wait(3)


def main():
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    # Use the same disposable database and RPC contract checks as the full suite.
    sys.argv[1:] = ["dispatch"]
    alpha.postgres.disposable(alpha.suite)


if __name__ == "__main__":
    main()
