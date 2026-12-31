"""Read-only player APIs and server-side rewards on a disposable cluster."""

from concurrent.futures import ThreadPoolExecutor
from datetime import datetime
import time


def run(call, register):
    player, other = register(), register()
    token = player["token"]
    assert call("wallet.get", {}, token) == {"coins": 0}
    assert call("wallet.history", {}, token) == {"items": []}
    assert call("leaderboard.me", {}, token) == {"rank": None, "score": 0}
    top = call("leaderboard.top", {"limit": 1}, token)
    assert len(top["items"]) <= 1

    for op in ("wallet.get", "wallet.history", "leaderboard.me", "leaderboard.top"):
        assert call(op, {}, status=401) == {"error": "unauthorized"}
        assert call(op, {"account_id": other["id"]}, token, status=400) == {
            "error": "invalid_input"
        }
    for op in ("wallet.history", "leaderboard.top"):
        for limit in (0, 101, 1.5, True, None):
            call(op, {"limit": limit}, token, status=400)
    for cursor in (0, -1, 2**53, None):
        call("wallet.history", {"before": cursor}, token, status=400)
    call("wallet.award", {"match_id": 1}, token, status=404)
    call("leaderboard.submit", {"score": 1}, token, status=404)
    assert call("wallet.get", {}, token) == {"coins": 0}


def race(sql, match_id, winner, challenger):
    # Signal only after inserting. Commit once the competing insert is blocked.
    hold = f"""
        DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '5 seconds';
        BEGIN
            IF NOT keldryon.award_match({winner}, {match_id}) THEN
                RAISE EXCEPTION 'Initial award failed';
            END IF;
            PERFORM pg_advisory_xact_lock({match_id});
            WHILE NOT EXISTS (
                SELECT FROM pg_locks
                WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN
                    RAISE EXCEPTION 'No competing insert';
                END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
        END;
        $$;
    """
    with ThreadPoolExecutor(max_workers=1) as pool:
        first = pool.submit(sql, hold)
        deadline = time.monotonic() + 5
        while sql(f"SELECT pg_try_advisory_xact_lock({match_id})") == "t":
            if first.done():
                first.result()
                raise AssertionError("Initial award already committed")
            if time.monotonic() > deadline:
                raise AssertionError("Initial award timed out")
            time.sleep(0.01)
        second = sql(f"SELECT keldryon.award_match({challenger}, {match_id})")
        first.result()
    assert second == ("t" if winner == challenger else "f")


def check_awards(sql, call, register):
    player, other = register(), register()
    a, b = player["id"], other["id"]
    token, other_token = player["token"], other["token"]
    game = 9_000_000_000_000_000
    race(sql, game, a, a)
    race(sql, game + 1, a, b)
    assert sql(f"SELECT keldryon.award_match({a}, {game})") == "t"
    assert sql(f"SELECT keldryon.award_match({b}, {game})") == "f"
    sql(f"BEGIN; SELECT keldryon.award_match({b}, {game + 2}); ROLLBACK")
    assert call("wallet.get", {}, token) == {"coins": 20}
    assert call("wallet.get", {}, other_token) == {"coins": 0}
    assert call("wallet.history", {}, other_token) == {"items": []}
    assert call("leaderboard.me", {}, other_token) == {"rank": None, "score": 0}

    entries = call("wallet.history", {}, token)["items"]
    assert [item["match_id"] for item in entries] == [game + 1, game]
    for item in entries:
        assert item["coins"] == 10 and item["points"] == 1
        assert item["created_at"].endswith("Z")
        datetime.strptime(item["created_at"], "%Y-%m-%dT%H:%M:%S.%fZ")
    assert call("wallet.history", {"limit": 1}, token)["items"] == entries[:1]
    cursor = {"before": entries[0]["id"]}
    assert call("wallet.history", cursor, token)["items"] == entries[1:]
    assert call("wallet.history", cursor, other_token)["items"] == []

    for offset in (2, 3):
        assert sql(f"SELECT keldryon.award_match({b}, {game + offset})") == "t"
    top = call("leaderboard.top", {"limit": 100}, token)["items"]
    place = call("leaderboard.me", {}, token)
    rank = place["rank"]
    assert place["score"] == 2 and rank > 0
    assert top[rank - 1 : rank + 1] == [
        {"rank": rank, "account_id": a, "name": player["name"], "score": 2},
        {"rank": rank + 1, "account_id": b, "name": other["name"], "score": 2},
    ]
    assert sql(f"SELECT keldryon.award_match({b}, {game + 4})") == "t"
    assert call("leaderboard.me", {}, other_token)["rank"] <= rank
    assert call("leaderboard.me", {}, token) == {"rank": rank + 1, "score": 2}
    sql(f"UPDATE keldryon.accounts SET disabled = true WHERE id = {b}")
    call("wallet.get", {}, other_token, status=401)
    assert call("leaderboard.me", {}, token) == place
    top = call("leaderboard.top", {"limit": 100}, token)["items"]
    assert all(row["account_id"] != b for row in top)
