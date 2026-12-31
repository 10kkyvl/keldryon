"""HTTP interface checks on an isolated instance with a throwaway administrator key."""

import http.client
import json
from pathlib import Path


def run(port, key, call, register):
    def exchange(method, path, status, pairs=(), body=None):
        conn = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
        try:
            conn.putrequest(method, path, skip_host=any(h == "Host" for h, _ in pairs))
            for name, value in pairs:
                conn.putheader(name, value)
            if body is not None:
                conn.putheader("Content-Length", str(len(body)))
            conn.endheaders(body)
            res = conn.getresponse()
            payload = res.read()
            assert res.status == status, f"HTTP status {res.status} expected {status}"
            assert res.getheader("Cache-Control") == "no-store"
            assert res.getheader("X-Content-Type-Options") == "nosniff"
            assert not res.getheader("Access-Control-Allow-Origin")
            assert key.encode() not in payload
            if status == 200 and path.startswith("/console/"):
                assert "frame-ancestors 'none'" in res.getheader(
                    "Content-Security-Policy"
                )
                assert res.getheader("Referrer-Policy") == "no-referrer"
            return payload
        finally:
            conn.close()

    for path in ("/healthz", "/readyz"):
        assert exchange("GET", path, 200) == b"ok\n"
    for file, marker in (
        ("", b"<html"),
        ("index.html", b"<html"),
        ("app.js", b"admin."),
        ("style.css", b"{"),
    ):
        payload = exchange("GET", "/console/" + file, 200)
        assert marker in payload
        asset = Path(__file__).resolve().parents[2] / "console" / (file or "index.html")
        assert payload == asset.read_bytes(), "Rebuild the server after console changes"
    exchange("GET", "/console/index.html?ignored", 404)
    exchange("GET", "/console/", 404, [("Host", "foreign.invalid")])
    exchange("GET", "/console/private", 404)
    admin = "/v1/rpc/admin.overview"
    auth = ("Authorization", "Bearer " + key)
    mime = ("Content-Type", "application/json")
    allowed = [auth, mime]
    exchange("POST", admin, 415, [auth], b"{}")
    exchange("POST", admin, 400, [auth, mime, mime], b"{}")
    exchange("POST", admin, 400, [auth, auth, mime], b"{}")
    exchange("POST", admin, 403, [*allowed, ("Host", "foreign.invalid")], b"{}")
    exchange(
        "POST", admin, 403, [*allowed, ("Origin", "http://foreign.invalid")], b"{}"
    )
    origin = ("Origin", f"http://127.0.0.1:{port}")
    exchange("POST", admin, 200, [*allowed, origin], b"{}")
    exchange("POST", admin + "?ignored", 400, allowed, b"{}")
    for body in (b"{", b"null", b"[]", b'{"id":1}'):
        exchange("POST", admin, 400, allowed, body)
    exchange("POST", admin, 200, allowed, b"{}" + b" " * 16382)
    result = exchange("POST", admin, 413, allowed, b"{}" + b" " * 16383)
    assert json.loads(result) == {"error": "too_large"}

    player = register()
    # All sign-in methods share one window. Protected reads remain available.
    for _ in range(121):
        result = call("auth.register", {"name": "!"}, status=(400, 429))
        if result["error"] == "rate_limited":
            break
    else:
        raise AssertionError("Registration failed to throttle")
    assert call("auth.login", {}, status=429) == {"error": "rate_limited"}
    assert call("auth.login_external", {}, status=429) == {"error": "rate_limited"}
    assert call("auth.me", {}, player["token"])["id"] == player["id"]
    call("admin.overview", {}, key)


def outage(port, sql, call, token):
    # Only called with the disposable cluster owned by this test.
    def maintenance(statement):
        return sql(statement, database="postgres", user="bootstrap")

    def probe(path, status):
        client = http.client.HTTPConnection("127.0.0.1", port, timeout=3)
        try:
            client.request("GET", path)
            reply = client.getresponse()
            assert reply.status == status
            reply.read()
        finally:
            client.close()

    maintenance("ALTER DATABASE alpha ALLOW_CONNECTIONS false")
    try:
        maintenance(
            "SELECT pg_terminate_backend(pid, 2000) FROM pg_stat_activity "
            "WHERE datname = 'alpha' AND backend_type = 'client backend'"
        )
        probe("/readyz", 503)
        assert call("auth.me", {}, token, status=503) == {"error": "unavailable"}
        probe("/healthz", 200)
    finally:
        maintenance("ALTER DATABASE alpha ALLOW_CONNECTIONS true")
    probe("/readyz", 200)
    call("auth.me", {}, token)
