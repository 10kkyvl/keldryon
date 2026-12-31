"""Coordinate one RPC with a synthetic transaction on a disposable database."""

from concurrent.futures import ThreadPoolExecutor
import time


def while_blocked(sql, domain, lock, advance, request):
    """Hold lock, run advance when this RPC is blocked, and return its response."""
    service = {"game": 5, "lobby": 6, "social": 7}[domain]
    # Lock 0 signals fixture readiness. The waiter must hold the expected
    # service lock and be blocked by this exact PostgreSQL backend.
    hold = f"""
        SET LOCAL statement_timeout = '6s';
        DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '5 seconds';
        BEGIN
            {lock}
            PERFORM pg_advisory_xact_lock(384271, 0);
            WHILE NOT EXISTS (
                SELECT FROM pg_locks
                WHERE locktype = 'advisory' AND granted
                  AND classid = 384271 AND objid = {service} AND objsubid = 2
                  AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN
                    RAISE EXCEPTION 'No blocked {domain} request';
                END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            {advance}
        END;
        $$;
    """
    with ThreadPoolExecutor(max_workers=1) as pool:
        held = pool.submit(sql, hold)
        try:
            deadline = time.monotonic() + 5
            while sql("SELECT pg_try_advisory_xact_lock(384271, 0)") == "t":
                if held.done():
                    raise AssertionError("Fixture released before request")
                assert time.monotonic() < deadline, "Fixture never acquired its lock"
                time.sleep(0.01)
            return request()
        finally:
            held.result()
