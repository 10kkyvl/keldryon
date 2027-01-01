"""A standard-library player for the gateway test's separate client container."""

import base64
from contextlib import ExitStack
import http.client
import json
import os
import secrets
import socket
import ssl
import sys


def read(reader):
    head = reader.read(2)
    assert len(head) == 2 and head[0] == 0x81 and head[1] < 127
    count = head[1] if head[1] < 126 else int.from_bytes(reader.read(2), "big")
    assert 0 < count <= 16384
    return json.loads(reader.read(count))


def send(stream, obj):
    data = json.dumps(obj).encode()
    mask = os.urandom(4)
    assert len(data) < 126
    stream.sendall(
        bytes([129, 128 | len(data)])
        + mask
        + bytes(b ^ mask[i % 4] for i, b in enumerate(data))
    )


def play(spec):
    host, port = spec["host"], spec["port"]
    ctx = ssl.create_default_context(cadata=spec["ca"])

    def post(path, body, token=None, expected=200):
        headers = {"Content-Type": "application/json"}
        if token:
            headers["Authorization"] = "Bearer " + token
        client = http.client.HTTPSConnection(host, port, context=ctx, timeout=5)
        try:
            client.request(
                "POST", path, json.dumps(body).encode() if body else b"", headers
            )
            response = client.getresponse()
            assert response.status == expected
            wire = response.read()
            return json.loads(wire) if expected == 200 else wire.decode()
        finally:
            client.close()

    def channel(stack, path, ticket):
        sock = stack.enter_context(socket.create_connection((host, port), 5))
        stream = stack.enter_context(ctx.wrap_socket(sock, server_hostname=host))
        reader = stack.enter_context(stream.makefile("rb"))
        key = base64.b64encode(os.urandom(16)).decode()
        stream.sendall(
            (
                f"GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: Upgrade\r\n"
                f"Upgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: {key}\r\n"
                f"Authorization: Bearer {ticket}\r\n\r\n"
            ).encode()
        )
        assert reader.readline(256).startswith(b"HTTP/1.1 101 ")
        http.client.parse_headers(reader)
        return stream, reader

    with ExitStack() as stack:
        if "tickets" in spec:
            post("/v1/guest", None, expected=404)
            players = [channel(stack, "/arena", t) for t in spec["tickets"]]
            for i, (stream, reader) in enumerate(players):
                assert read(reader)["ticks"] == 0
                send(stream, {"run": i == 0})
            for _ in range(240):
                state = read(players[0][1])
                assert state == read(players[1][1])
                if state["terminal"]:
                    assert state["winner_id"] == spec["winner"]
                    return
            raise AssertionError("No terminal frame")
        account = post(
            "/v1/rpc/auth.register", {"name": "play_" + secrets.token_hex(6)}
        )
        token = post("/v1/rpc/auth.login", {k: account[k] for k in ("name", "secret")})[
            "token"
        ]
        key = {"owner_id": account["id"]}
        post("/v1/rpc/profile.put", dict(key, version=0, data={"level": 1}), token)
        assert post("/v1/rpc/profile.get", key, token)["data"] == {"level": 1}
        ticket = post("/v1/guest", None, expected=201)
        stream, reader = channel(stack, "/v1/ws", ticket)
        assert read(reader)["event"] == "hello"
        send(stream, {"op": "create"})
        assert read(reader)["event"] == "joined"


if __name__ == "__main__":
    play(json.load(sys.stdin))
    print("verified")
