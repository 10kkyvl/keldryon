"""Exercise request admission across local workers with disposable accounts."""

from concurrent.futures import ThreadPoolExecutor
from functools import partial
import http.client
import json
import signal
import sys
import time

import alpha
import postgres
import projects


def request(port, op, params, *, source=None, token=None, expected=200, retry=None):
    conn = http.client.HTTPConnection("127.0.0.1", port, timeout=5)
    headers = {"Content-Type": "application/json"}
    if source:
        headers["X-Forwarded-For"] = source
    if token:
        headers["Authorization"] = "Bearer " + token
    path = "/v1/rpc/" + op if op else "/v1/guest"
    try:
        conn.request("POST", path, json.dumps(params) if op else b"", headers)
        result = conn.getresponse()
        raw = result.read()
        assert result.status in (
            expected if isinstance(expected, tuple) else (expected,)
        ), (op, result.status, expected)
        if retry:
            assert result.getheader("Retry-After") == str(retry)
            if op:
                assert json.loads(raw) == {"error": "rate_limited"}
            else:
                assert raw == b"rate_limited"
        if not op:
            return None
        return json.loads(raw)
    finally:
        conn.close()


def check_lock_timeout(sql, call, player):
    # Wait for an actual RPC blocked behind this fixture. The service must
    # abandon its SQL statement while the blocker still owns the row.
    hold = """
        SET LOCAL statement_timeout='7s';
        CREATE FUNCTION pg_temp.wait_for_admission() RETURNS text LANGUAGE plpgsql AS $$
        DECLARE
            deadline timestamptz := clock_timestamp() + interval '5 seconds';
            waiter integer;
        BEGIN
            PERFORM 1 FROM keldryon.request_windows WHERE subject=-1 FOR UPDATE;
            PERFORM pg_advisory_xact_lock(384271, 70);
            LOOP
                SELECT pid INTO waiter FROM pg_locks
                 WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
                 LIMIT 1;
                EXIT WHEN waiter IS NOT NULL;
                IF clock_timestamp() > deadline THEN RETURN 'missing'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            deadline := clock_timestamp() + interval '3 seconds';
            WHILE pg_backend_pid() = ANY(pg_blocking_pids(waiter)) LOOP
                IF clock_timestamp() > deadline THEN RETURN 'leaked'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            RETURN 'released';
        END $$;
        SELECT pg_temp.wait_for_admission();
    """
    counter = "SELECT used FROM keldryon.request_windows WHERE subject=-1"
    before = sql(counter)
    with ThreadPoolExecutor(1) as pool:
        blocked = pool.submit(sql, hold)
        deadline = time.monotonic() + 4
        while sql("SELECT pg_try_advisory_xact_lock(384271,70)") == b"t":
            assert time.monotonic() < deadline and not blocked.done()
            time.sleep(0.01)
        denied = call("auth.me", {}, player["token"], status=(200, 503))
        outcome = blocked.result(8)
        assert outcome == b"released", outcome
        assert denied == {"error": "unavailable"}
    assert sql(counter) == before
    assert call("auth.me", {}, player["token"])["id"] == player["id"]


def drill(folder, root, env):
    _, query, project, _ = projects.provision(folder, root, env)
    sql = partial(query, "first", user=projects.A)
    game = dict(project("first", projects.A), KELDRYON_RATE_LIMITS="1")
    proxy = dict(game, KELDRYON_TRUSTED_PROXY="127.0.0.1")
    neighbor = dict(project("second", projects.B), KELDRYON_RATE_LIMITS="1")
    with (
        alpha.start(game) as (direct, call, register),
        alpha.start(proxy) as (other, _, _),
        alpha.start(neighbor) as (_, _, register_other),
    ):
        # Forwarding fields from an ordinary peer cannot change the source bucket.
        for n in range(24):
            request(direct, None, {}, source=f"192.0.2.{n + 1}", expected=201)
        request(direct, None, {}, source="192.0.2.50", expected=429, retry=10)
        request(other, None, {}, source="192.0.2.1, 192.0.2.2", expected=400)
        request(other, None, {}, expected=400)
        request(other, None, {}, source="192.0.2.1", expected=201)
        player = register()
        login = dict(name=player["name"], secret=player["secret"])
        for _ in range(5):
            call("auth.login", login)
        count = "SELECT count(*) FROM keldryon.sessions"
        before = sql(count)
        request(direct, "auth.login", login, expected=429, retry=10)
        assert sql(count) == before
        check_lock_timeout(sql, call, player)
        second = request(other, "auth.login", login, source="192.0.2.2")
        peer = request(other, "auth.register", {"name": "neighbor"}, source="192.0.2.3")
        # Fill only the synthetic fixture up to the boundary. Race two live
        # requests from distinct sessions for the same player's final permit.
        aid = player["id"]
        call("auth.me", {}, player["token"])
        sql(f"UPDATE keldryon.request_windows SET used=239 WHERE subject={aid}")
        with ThreadPoolExecutor(2) as pool:
            pending = [
                pool.submit(
                    alpha.request,
                    direct,
                    "auth.me",
                    {},
                    player["token"],
                    status=(200, 429),
                ),
                pool.submit(
                    request,
                    other,
                    "auth.me",
                    {},
                    token=second["token"],
                    expected=(200, 429),
                    source="192.0.2.4",
                ),
            ]
            results = [job.result(8) for job in pending]
        assert sum(r.get("id") == aid for r in results) == 1
        assert results.count({"error": "rate_limited"}) == 1
        assert (
            sql(f"SELECT used FROM keldryon.request_windows WHERE subject={aid}")
            == b"240"
        )
        request(
            other,
            "auth.me",
            {},
            source="192.0.2.5",
            token=second["token"],
            expected=429,
            retry=60,
        )
        call("auth.me", {}, peer["token"])
        # Cross the expiry without a minute-long wall-clock delay.
        sql(
            f"UPDATE keldryon.request_windows SET expires_at=statement_timestamp() WHERE subject={aid}"
        )
        call("auth.me", {}, player["token"])
        assert (
            sql(f"SELECT used FROM keldryon.request_windows WHERE subject={aid}")
            == b"1"
        )

        sql("UPDATE keldryon.request_windows SET used=119 WHERE subject=-2")
        request(other, "auth.login", login, source="192.0.2.6")
        before = sql(count)
        request(other, "auth.login", login, source="192.0.2.7", expected=429, retry=60)
        assert sql(count) == before
        sql("UPDATE keldryon.request_windows SET used=5999 WHERE subject=-1")
        call("auth.me", {}, peer["token"])
        request(
            other,
            "auth.me",
            {},
            source="192.0.2.8",
            token=peer["token"],
            expected=429,
            retry=60,
        )
        assert register_other()["id"] > 0
        sql("UPDATE keldryon.request_windows SET expires_at=statement_timestamp()")
        deadline = time.monotonic() + 5
        while sql("SELECT count(*) FROM keldryon.request_windows") != b"0":
            assert time.monotonic() < deadline, "Expired windows retained"
            time.sleep(0.05)
        call("auth.me", {}, peer["token"])
    print(
        "Admission OK: source, proxy, two sessions, two workers, isolated game, cleanup"
    )


if __name__ == "__main__":
    postgres.require(
        __debug__ and len(sys.argv) == 1, "Usage: python3 tools/admission.py"
    )
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(drill)
