"""Close two UTC months on real wins with synthetic finish times, in disposable PG16."""

from collections import Counter
from datetime import datetime
import json
import signal

import alpha
import backup
import postgres
import recovery
from scenarios.game import race
from scenarios.waits import while_blocked
from team_game import migrate


def check_on_postgres(exercise):
    if not __debug__:
        raise SystemExit("Run without Python optimization")

    def suite(folder, root, env):
        run, query, game = recovery.cluster(folder, root, env, "competition")
        run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "competition")
        migrate(game)
        exercise(game, lambda statement: query("competition", statement).decode())

    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(suite)


def win(call, first, second):
    return recovery.finish(call, first, second, recovery.begin(call, first, second))


def exercise(game, sql):
    with alpha.start(game) as (_, call, register):
        players = [register() for _ in range(4)]
        a, b, c, d = [p["token"] for p in players]
        call("season.top", {}, status=401)
        for month in (None, "2020-13", "9999-01", "2020-2", "2020-00", 2020):
            call("season.top", dict(month=month), a, status=400)
        for bad in (
            dict(after=-1),
            dict(limit=None),
            dict(after=None),
            dict(limit=101),
        ):
            call("season.top", bad, a, status=400)
        assert not call("season.top", {}, a)["items"]
        wins = [win(call, a, player) for player in (b, c, c, b, d)]
        assert call("season.top", {}, a)["items"] == [
            dict(rank=i, account_id=p["id"], score=score)
            for i, (p, score) in enumerate(zip(players[1:], (2, 2, 1)), 1)
        ]
        # The close runs independently of the SQL session time zone.
        times = (
            "2020-02-01T00:00:00Z",
            "2020-02-29T23:59:59.999999Z",
            "2020-03-01T00:00:00Z",
            "2020-03-01T00:00:00.000001Z",
            "2020-03-15T12:00:00Z",
        )
        for result, instant in zip(wins, times, strict=True):
            sql(
                f"UPDATE keldryon.match_finishes SET finished_at='{instant}' "
                f"WHERE match_id={result['match_id']}"
            )
        sql(f"UPDATE keldryon.accounts SET disabled=true WHERE id={players[3]['id']}")
        sql("ALTER DATABASE competition SET timezone='Pacific/Auckland'")
        balance = [
            call(op, {}, b) for op in ("wallet.get", "wallet.history", "leaderboard.me")
        ]
        assert balance[0] == {"coins": 20} and balance[-1] == {"rank": 1, "score": 2}
        assert len(balance[1]["items"]) == 2

    # Compute ranks from the journal independently, with no SQL grouping or server view.
    stamps = {
        m["match_id"]: datetime.fromisoformat(t)
        for m, t in zip(wins, times, strict=True)
    }
    ledger = json.loads(
        sql("SELECT json_agg(row_to_json(w)) FROM keldryon.wallet_ledger w")
    )
    assert len(ledger) == 5
    with alpha.start(game) as (_, call, _):
        saved = {}
        for month, end in (("2020-02", "2020-03"), ("2020-03", "2020-04")):
            counts = Counter()
            for item in ledger:
                if (
                    stamps[item["match_id"]].strftime("%Y-%m") == month
                    and item["account_id"] != players[3]["id"]
                ):
                    counts[item["account_id"]] += item["points"]
            items = [
                dict(rank=i, account_id=k, score=counts[k])
                for i, k in enumerate(sorted(counts, key=lambda k: (-counts[k], k)), 1)
            ]
            assert [row["score"] for row in items] == [1, 1]
            expected = dict(
                starts_at=month + "-01T00:00:00Z",
                ends_at=end + "-01T00:00:00Z",
                closed=True,
                items=items,
            )
            assert (
                race(lambda token: call("season.top", dict(month=month), token), a, c)
                == [expected] * 2
            )
            saved[month] = expected
            assert (
                call("season.top", dict(month=month, after=1, limit=1), a)["items"]
                == items[1:]
            )
        fresh = call("season.top", {}, a)
        assert not fresh["closed"] and fresh["items"] == []
        sql(f"UPDATE keldryon.accounts SET disabled=(id={players[2]['id']})")
    migrate(game)
    with alpha.start(game) as (_, call, _):
        for month, expected in saved.items():
            assert call("season.top", dict(month=month), a) == expected
        assert [
            call(op, {}, b) for op in ("wallet.get", "wallet.history", "leaderboard.me")
        ] == balance
        assert sql("SELECT count(*) FROM keldryon.season_results") == "4"
        assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == "5"
        # Simulate a database clock rollback into a closed month. The closure
        # becomes visible while the last move is waiting for its lease.
        mid = recovery.begin(call, a, b)["match_id"]
        for version, take in enumerate((2, 3, 1), 1):
            before = call(
                "match.move",
                dict(match_id=mid, version=version, take=take),
                (a, b)[version % 2],
            )
        final = dict(match_id=mid, version=4, take=3)
        utc_month = (
            "date_trunc('month', statement_timestamp() AT TIME ZONE 'UTC')::date"
        )
        denied = while_blocked(
            sql,
            "game",
            f"PERFORM match_id FROM keldryon.match_leases WHERE match_id={mid} FOR UPDATE;",
            f"INSERT INTO keldryon.closed_seasons VALUES ({utc_month});",
            lambda: call("match.move", final, a, status=409),
        )
        assert denied == {"error": "conflict"}
        assert call("match.get", dict(match_id=mid), a) == before
        assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == "5"
        assert sql("SELECT count(*) FROM keldryon.match_finishes") == "5"
        sql(f"DELETE FROM keldryon.closed_seasons WHERE month={utc_month}")
        assert call("match.move", final, a)["state"] == "finished"
        assert call("season.top", {}, a)["items"] == [
            dict(rank=1, account_id=players[0]["id"], score=1)
        ]
    print("UTC boundary, ledger reconciliation, closed ranks, restart and wallets OK")


if __name__ == "__main__":
    check_on_postgres(exercise)
