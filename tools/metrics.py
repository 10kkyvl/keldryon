"""Check the bounded operator snapshot and compare matched loopback workloads."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from functools import partial
import json
import secrets
import statistics
import time

import alpha
import load
import postgres
import recovery
import soak
from scenarios.game import FAST


def keys(tree, prefix=""):
    for key, value in tree.items():
        name = prefix + "." + key
        if isinstance(value, dict):
            yield from keys(value, name)
        else:
            assert type(value) is int and value >= 0
            yield name


def blocked(sql, call, accounts, snapshot):
    # Force eight live transactions to queue at the same lock. Only after
    # PostgreSQL sees them do we send the ninth request to the saturated pool.
    condition = "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=384271 AND objid=5 AND NOT granted"

    def until(query, expected):
        end = time.monotonic() + 3
        while sql(query) != expected:
            assert time.monotonic() < end, "Missing advisory lock wait"
            time.sleep(0.005)

    with ThreadPoolExecutor(max_workers=10) as pool:
        lock = pool.submit(
            sql,
            f"""DO $$ DECLARE stop timestamptz := clock_timestamp()+interval '4 seconds';
        BEGIN PERFORM pg_advisory_xact_lock(384271,5);
        WHILE ({condition}) < 8 LOOP
            IF clock_timestamp()>stop THEN RAISE EXCEPTION 'Missing queue'; END IF;
            PERFORM pg_sleep(0.005);
        END LOOP;
        PERFORM pg_sleep(0.35); END $$""",
        )
        until("SELECT pg_try_advisory_xact_lock(384271,5)", b"f")
        jobs = [
            pool.submit(
                call, "queue.join", dict(FAST, region="region-" + str(i)), a["token"]
            )
            for i, a in enumerate(accounts)
        ]
        until(condition, b"8")
        auth = pool.submit(call, "auth.me", {}, accounts[0]["token"])
        deadline = time.monotonic() + 1
        while (stats := snapshot())["pool_waiting"] < 1:
            assert time.monotonic() < deadline and not auth.done(), "Missed pool queue"
        assert stats["pool_active"] == 8 and stats["project"] is None
        lock.result()
        assert auth.result()["id"] == accounts[0]["id"]
        for job in jobs:
            assert job.result()["state"] == "queued"
        waiting = snapshot()
        assert waiting["project"]["waiting"] == 8
        for account, job in zip(accounts, jobs):
            ticket = job.result()
            assert call(
                "queue.cancel", {"queue_id": ticket["queue_id"]}, account["token"]
            )["cancelled"]
        assert waiting["game_lock"]["max_us"] >= 300000
        assert waiting["pool"]["max_us"] >= 150000
        print(
            "Measured lock and pool waits (us)",
            waiting["game_lock"]["max_us"],
            waiting["pool"]["max_us"],
        )


def exercise(folder, root, env):
    game, sql = soak.project(folder, root, env)
    admin = game["KELDRYON_ADMIN_TOKEN"]
    with alpha.start(game) as (port, call, register):
        snapshot = partial(soak.read, port, admin)
        soak.read(port, secrets.token_hex(32), 403)
        initial = snapshot()
        assert initial["rpc"]["count"] == 0
        accounts = [register() for _ in range(8)]
        blocked(sql, call, accounts, snapshot)
        state = soak.wait_empty(snapshot)
        assert state["rpc"]["count"] == state["pool"]["count"] == 25
        assert state["game_lock"]["count"] == 16
        assert state["rpc_errors"] == 0
        call("auth.me", {}, status=401)
        assert snapshot()["rpc_errors"] == 1
        for _ in range(1000):
            with ExitStack() as stack:
                guest = load.Guest(stack, port)
                assert guest.call("create")["event"] == "joined"
        state = soak.wait_empty(snapshot)
        assert state["peak_relay_events"] >= 1 and state["peak_relay_bytes"] > 0
        assert set(keys(state)) == set(keys(initial))
        assert len(json.dumps(state)) < 1500 and len(list(keys(state))) < 40
        a, b = (p["token"] for p in accounts[:2])
        started = recovery.begin(call, a, b)
        mid = started["match_id"]
        assert snapshot()["project"]["playing"] == 1
        sql(
            f"UPDATE keldryon.match_leases SET expires_at=statement_timestamp() WHERE match_id={mid}"
        )
        with alpha.start(game) as (_, other, _):
            recovery.finish(other, a, b, started)
        assert snapshot()["project"]["epoch_changes"] == 1
        print(
            f"Fixed series after 1000 room IDs: {len(list(keys(state)))}; one lease epoch change"
        )
    with alpha.start(dict(game, KELDRYON_RATE_LIMITS="1")) as (port, call, register):
        for _ in range(6):
            register()
        assert call("auth.register", dict(name="excess"), status=429) == {
            "error": "rate_limited"
        }
        assert soak.read(port, admin)["rate_limited"] == 1
    samples = {0: [], 1: []}
    # Same database, player and query mix. Reverse order to reduce warm-cache bias.
    for enabled in (0, 1, 1, 0, 0, 1):
        with alpha.start(dict(game, KELDRYON_METRICS=str(enabled))) as (port, call, _):
            if not enabled:
                soak.read(port, admin, 404)
            for _ in range(30):
                call("auth.me", {}, a)
            times = []
            for _ in range(300):
                before = time.perf_counter_ns()
                assert call("auth.me", {}, a)["id"] == accounts[0]["id"]
                times.append(time.perf_counter_ns() - before)
            if enabled:
                assert soak.read(port, admin)["rpc"]["count"] == 330
            samples[enabled].extend(times)
    for enabled, series in samples.items():
        print(
            f"metrics={enabled} samples={len(series)} p50_ms={statistics.median(series) / 1e6:.3f} p99_ms={soak.p99(series):.3f}"
        )
    print(
        f"Median change: {(statistics.median(samples[1]) / statistics.median(samples[0]) - 1) * 100:.2f}%"
    )
    for params in (
        (soak.MAX_RSS_KIB + 1, 0, 0),
        (soak.MAX_GROWTH_KIB + 2, 1, 0),
        (1, 1, soak.P99_MS + 1),
    ):
        try:
            soak.guard(*params)
        except AssertionError as e:
            assert str(e).startswith("Stop:")
        else:
            raise AssertionError("Load ceiling not enforced")


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    postgres.disposable(exercise)
