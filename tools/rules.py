"""Check every complete Twelve Sparks game against the rules, then reconcile awards."""

import signal
import subprocess
import time

import alpha
import backup
import postgres
import recovery


def games(prefix=()):
    """Enumerate from the published rules, independent of any server state."""
    left = 12 - sum(prefix)
    if not left:
        yield prefix
    for take in range(1, min(left, 3) + 1):
        if left > 1 and prefix and prefix[-1] == take:
            continue
        yield from games((*prefix, take))


def timed(call, operation, body, token, seconds):
    # The server and the disposable database share this host's wall clock.
    # Deadlines are truncated to whole milliseconds. Bound them by the RPC
    # itself instead of allowing a fixed amount of clock drift.
    start = time.time_ns() // 1_000_000
    result = call(operation, body, token)
    end = time.time_ns() // 1_000_000
    if seconds is None:
        assert result["expires_at"] is None
    else:
        deadline = result["expires_at"]
        assert start + 1000 * seconds <= deadline <= end + 1000 * seconds, (
            "Wrong deadline",
            operation,
            seconds,
        )
    return result


def play(call, other, tokens, ids, moves, index):
    settings = {"region": "rules", "turn_seconds": (60, 300)[index % 2]}
    ticket = timed(other, "queue.join", settings, tokens[0], 300)
    assert ticket["state"] == "queued"
    pair = timed(call, "queue.join", settings, tokens[1], 30)
    assert pair["state"] == "ready"
    key = {"match_id": pair["match_id"]}
    cancel = {"queue_id": ticket["queue_id"]}
    assert other("queue.cancel", cancel, tokens[0]) == {"cancelled": False}

    ready = {**key, "accept": True}
    a, b = tokens if index % 2 else reversed(tokens)
    first = call("match.ready", ready, a)
    assert first["state"] == "ready" and call("match.ready", ready, a) == first
    assert first["expires_at"] == pair["expires_at"]
    turn = settings["turn_seconds"]
    state = timed(call, "match.ready", ready, b, turn)
    assert (
        ticket["turn_seconds"] == pair["turn_seconds"] == state["turn_seconds"] == turn
    )
    assert [state["first_id"], state["second_id"]] == ids
    assert state["state"] == "playing" and state["turn_id"] == ids[0]
    assert state["version"] == 0 and state["remaining"] == 12
    denied = 0
    for v, take in enumerate(moves):
        actor, peer = tokens[v % 2], tokens[1 - v % 2]
        left = 12 - sum(moves[:v])
        body = {**key, "version": v, "take": take}
        for bad in (1, 2, 3):
            if bad > left or (v and left > 1 and bad == moves[v - 1]):
                assert call("match.move", {**body, "take": bad}, actor, status=409) == {
                    "error": "conflict"
                }
                assert other("match.get", key, peer) == state, (moves, v, bad)
                denied += 1
        done = v + 1 == len(moves)
        state = timed(call, "match.move", body, actor, None if done else turn)
        assert state["state"] == ("finished" if done else "playing"), (moves, v)
        assert state["remaining"] == left - take and state["last_take"] == take
        assert state["version"] == v + 1
        assert state["turn_id"] == (None if done else ids[1 - v % 2])
        assert state["winner_id"] == (ids[v % 2] if done else None), (moves, v)
    assert call("match.move", body, actor, status=409) == {"error": "conflict"}
    assert other("match.get", key, peer) == state
    return pair["match_id"], denied


def reconcile(call, tokens, ids, wins):
    ranking = sorted(range(2), key=lambda i: (-len(wins[i]), ids[i]))
    for i, token in enumerate(tokens):
        earned = len(wins[i])
        assert call("wallet.get", {}, token) == {"coins": 10 * earned}, "Wrong balance"
        assert call("leaderboard.me", {}, token) == {
            "rank": 1 + ranking.index(i),
            "score": earned,
        }
        grants = call("inventory.history", {}, token)["grants"]
        assert len(grants) == 1 and grants[0]["match_id"] == wins[i][0]
        assert grants[0]["achievement"] == "first_win"
        assert call("inventory.list", {}, token)["items"] == [
            {"item": "victory_pin", "quantity": 1}
        ]
        history = []
        page = {"limit": 7}
        while rows := call("wallet.history", page, token)["items"]:
            assert len(rows) <= 7
            assert all(row["coins"] == 10 and row["points"] == 1 for row in rows)
            history.extend(row["match_id"] for row in rows)
            assert len(history) <= earned
            page["before"] = rows[-1]["id"]
        assert history == wins[i][::-1], "Awards do not match the player's wins"


def suite(folder, root, env):
    paths = list(games())
    # Independent counts by final move number, including a repeated last spark.
    assert len(set(paths)) == len(paths) == 72
    assert sum(map(len, paths)) == 469
    run, sql, game = recovery.cluster(folder, root, env, "rules")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "rules")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )
    wins = [[], []]
    denied = 0
    with alpha.start(game) as (_, call, register), alpha.start(game) as (_, other, _):
        players = register(), register()
        ids = [p["id"] for p in players]
        tokens = [p["token"] for p in players]
        for index, moves in enumerate(paths):
            match, rejected = play(call, other, tokens, ids, moves, index)
            wins[(len(moves) - 1) % 2].append(match)
            denied += rejected
    assert [len(matches) for matches in wins] == [33, 39]
    assert denied == 454
    with alpha.start(game) as (_, call, _):
        reconcile(call, tokens, ids, wins)
        assert int(sql("rules", "SELECT count(*) FROM keldryon.wallet_ledger")) == len(
            paths
        )
        assert int(
            sql(
                "rules",
                """
            SELECT count(*) FROM keldryon.matches m
            JOIN keldryon.wallet_ledger w USING(match_id)
            WHERE m.winner_id=w.account_id AND w.coins=10 AND w.points=1
        """,
            )
        ) == len(paths)
    print(
        "All 72 games, 469 legal moves, 454 illegal takes, 72 replays and awards after restart OK"
    )


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(suite)
