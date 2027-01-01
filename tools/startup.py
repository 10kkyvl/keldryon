"""Exercise the real binary with synthetic configuration."""

import base64
import json
import os
import signal
import socket
import subprocess
from pathlib import Path
from concurrent.futures import ThreadPoolExecutor

binary = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug" / "keldryon"
env = dict(
    {k: v for k, v in os.environ.items() if not k.startswith("KELDRYON_")},
    KELDRYON_HOST="127.0.0.1",
    KELDRYON_PORT="0",
)
for key, value in [
    ("KELDRYON_HOST", "0.0.0.0"),
    ("KELDRYON_PORT", "65536"),
    ("KELDRYON_PORT", "abc"),
    ("KELDRYON_ADMIN_TOKEN", "synthetic"),
    ("KELDRYON_CONTAINER", "true"),
    ("KELDRYON_RATE_LIMITS", "yes"),
    ("KELDRYON_METRICS", "1"),
    ("KELDRYON_METRICS", "yes"),
    ("KELDRYON_ARENA_RESUME", "on"),
    ("KELDRYON_ARENA_RESUME", "1"),
    ("KELDRYON_TRUSTED_PROXY", "127.0.0.1"),
]:
    result = subprocess.run(
        [binary], env={**env, key: value}, capture_output=True, timeout=5
    )
    assert result.returncode and key.encode() in result.stderr and not result.stdout


def active_socket(port):
    with socket.create_connection(("127.0.0.1", port), 3) as client:
        client.sendall(
            b"POST /v1/guest HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n"
        )
        headers, token = client.makefile("rb").read().split(b"\r\n\r\n", 1)
        assert (
            headers.startswith(b"HTTP/1.1 201 ")
            and b"cache-control: no-store" in headers.lower()
        )
        assert len(token) == 32
    ws = socket.create_connection(("127.0.0.1", port), 3)
    try:
        key = base64.b64encode(os.urandom(16))
        ws.sendall(
            b"GET /v1/ws HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\n"
            b"Connection: Upgrade\r\nSec-WebSocket-Version: 13\r\n"
            b"Sec-WebSocket-Key: "
            + key
            + b"\r\nAuthorization: Bearer "
            + token
            + b"\r\n\r\n"
        )
        assert ws.makefile("rb").readline().startswith(b"HTTP/1.1 101 ")
        return ws
    except BaseException:
        ws.close()
        raise


def start():
    with subprocess.Popen(
        [binary], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
    ) as p:
        with ThreadPoolExecutor(1) as worker:
            try:
                ready = json.loads(worker.submit(p.stdout.readline).result(5))
                port = ready["port"]
                assert ready == {"event": "ready", "port": port}
                with (
                    socket.create_connection(("127.0.0.1", port), 3) as half,
                    active_socket(port),
                ):
                    half.sendall(b"GET /")
                    with socket.create_connection(("127.0.0.1", port), 3) as client:
                        client.sendall(
                            b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n"
                        )
                        response = client.makefile("rb").read()
                        assert response.startswith(
                            b"HTTP/1.1 200 "
                        ) and response.endswith(b"\r\n\r\nok\n")
                    p.send_signal(signal.SIGTERM)
                    assert (
                        p.wait(5) == 0 and p.stdout.read() == b'{"event":"stopped"}\n'
                    )
                    assert not p.stderr.read()
            finally:
                if p.poll() is None:
                    p.kill()
                    p.wait(5)


start()
print("config, health and shutdown OK")
