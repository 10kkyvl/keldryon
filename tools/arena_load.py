"""Concurrent API-hosted Arena matches on loopback and disposable PostgreSQL 16."""

import argparse
from concurrent.futures import ThreadPoolExecutor, wait
from contextlib import ExitStack
from functools import partial
import math
import secrets
import signal
from threading import Barrier
from time import perf_counter_ns

import alpha
from arena_rejoin import Seat
import failover
import load
import postgres
from scenarios.dispatch import start
import soak

P99_MS = 400
MAX_RSS_KIB = 128 * 1024


def play(seat, lane, winner, winner_id, launch, finish):
    """Drive both lanes independently, reserving the last step for one player."""
    launch.wait()
    samples = []
    history = []

    def receive():
        nonlocal history
        state = seat.state(seat=lane, mode="turn", held=[False, False])
        inputs = state["inputs"]
        assert inputs[: len(history)] == history and all(m in (1, 2) for m in inputs)
        assert state["accepted"] == state["positions"]
        assert state["ready"] == (not state["terminal"])
        history = inputs
        return state

    for seq in range(1, 11):
        if seq == 10:
            finish.wait()
            if lane != winner:
                break
        before = perf_counter_ns()
        seat.send(seq)
        # A peer update can arrive before the local acknowledgement.
        while (state := receive())["accepted"][lane] < seq:
            assert not state["terminal"]
        assert state["accepted"][lane] == seq and state["terminal"] == (seq == 10)
        samples.append(perf_counter_ns() - before)
    while not state["terminal"]:
        state = receive()
    assert state["winner_id"] == winner_id and state["ticks"] == 19
    assert state["positions"][winner] == 10 and state["inputs"][-1] == 1 << winner
    return samples, state


def reconcile(sql, winners):
    # Include warmup. Each pair uses fresh accounts, so every win grants a pin.
    rows = sql("""
        SELECT m.match_id,m.winner_id,r.winner_id,r.ticks,w.account_id,w.coins,w.points,
               g.account_id,g.achievement,g.item,g.quantity
        FROM keldryon.match_state m
        FULL JOIN keldryon.arena_results r USING(match_id)
        FULL JOIN keldryon.wallet_ledger w USING(match_id)
        FULL JOIN keldryon.item_grants g USING(match_id)
        ORDER BY m.match_id
    """)
    assert rows.decode().splitlines() == [
        f"{mid}|{uid}|{uid}|19|{uid}|10|1|{uid}|first_win|victory_pin|1"
        for mid, uid in sorted(winners.items())
    ], "Arena receipt, ledger or grant mismatch"


def batch(process, call, snapshot, sql, winners, count, phase):
    port = call.args[0]
    setup = perf_counter_ns()
    launch = Barrier(2 * count + 1, timeout=8)
    matches = []
    with ExitStack() as stack, ThreadPoolExecutor(2 * count) as workers:
        for index in range(count):
            accounts = [
                call("auth.register", {"name": "load_" + secrets.token_hex(8)})
                for _ in range(2)
            ]
            key, tokens = start(call, iter(accounts).__next__, "arena")
            winner = index % 2
            uid = accounts[winner]["id"]
            assert key["match_id"] not in winners
            winners[key["match_id"]] = uid
            seats = [Seat(stack, port, key, token) for token in tokens]
            matches.append((key, tokens, winner, uid, seats))
        jobs = []
        for _, _, winner, uid, seats in matches:
            finish = Barrier(2, timeout=4)
            for lane, seat in enumerate(seats):
                while not seat.state(seat=lane, accepted=[0, 0], terminal=False)[
                    "ready"
                ]:
                    pass
                jobs.append(
                    workers.submit(play, seat, lane, winner, uid, launch, finish)
                )
        snapshot_before = snapshot()
        assert snapshot_before["connections"] == count * 2
        assert snapshot_before["project"]["playing"] == count
        memory = [soak.rss(process.pid)]
        begin = perf_counter_ns()
        launch.wait()
        while wait(jobs, timeout=0.05).not_done:
            assert perf_counter_ns() - begin < 25_000_000_000, "Stop: Arena timed out"
            memory.append(soak.rss(process.pid))
            assert 0 < memory[-1] <= MAX_RSS_KIB, "Stop: server RSS above budget"
        results = [job.result() for job in jobs]
        end = perf_counter_ns()
        for (_, a), (_, b) in zip(results[::2], results[1::2], strict=True):
            assert b == dict(a, seat=1), "Players disagree on terminal state"

    drained = soak.wait_empty(snapshot)
    closed = perf_counter_ns()
    memory.append(soak.rss(process.pid))
    assert closed - end <= 3_000_000_000, "Stop: Arena did not drain in three seconds"
    assert 0 < min(memory) <= max(memory) <= MAX_RSS_KIB
    assert all(
        drained[key] == 0
        for key in (
            "rpc_errors",
            "queue_overflows",
            "connection_refusals",
            "rate_limited",
        )
    )
    for key, tokens, winner, uid, _ in matches:
        state = call("match.get", key, tokens[1 - winner])
        assert state["state"] == "finished" and state["winner_id"] == uid
        for lane, token in enumerate(tokens):
            assert call("wallet.get", {}, token) == {
                "coins": 10 if lane == winner else 0
            }
    reconcile(sql, winners)
    soak.wait_empty(snapshot)
    times = sorted(t for samples, _ in results for t in samples)
    assert len(times) == count * 19
    print(
        f"phase={phase} matches={count} sockets={2 * count} acks={len(times)} "
        f"setup_ms={(begin - setup) / 1e6:.1f} play_ms={(end - begin) / 1e6:.1f} "
        f"drain_ms={(closed - end) / 1e6:.1f} rss_peak_kib={max(memory)} "
        f"rss_end_kib={memory[-1]} errors=0 drained=1",
        flush=True,
    )
    print(
        " ".join(
            f"p{p}_ms={times[math.ceil(len(times) * p / 100) - 1] / 1e6:.3f}"
            for p in (50, 95, 99)
        )
    )
    # Pool checkout is timed only for RPCs in a stock build. A separate
    # profiling build can supply the same counter for Arena (docs/multiload.md).
    for name in ("game_lock", "pool"):
        old, new = snapshot_before[name], drained[name]
        n = new["count"] - old["count"]
        if name == "game_lock":
            assert n >= len(times), "Missing Arena lock samples"
        if n:
            print(
                f"{name}_samples={n} mean_wait_us={(new['total_us'] - old['total_us']) / n:.1f}"
            )
    assert soak.p99(times) <= P99_MS, "Stop: Arena acknowledgement p99 above budget"


def run(folder, root, env, smoke):
    game, sql = soak.project(folder, root, env)
    game["KELDRYON_ARENA_RESUME"] = "1"
    with failover.node(game) as (process, call):
        snapshot = partial(soak.read, call.args[0], game["KELDRYON_ADMIN_TOKEN"])
        soak.wait_empty(snapshot)
        winners = {}
        if not smoke:
            batch(process, call, snapshot, sql, winners, 8, "warmup")
        batch(process, call, snapshot, sql, winners, 4 if smoke else 32, "play")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--smoke", action="store_true", help="four debug matches")
    args = parser.parse_args()
    postgres.require(__debug__, "Run without Python optimization")
    if not args.smoke:
        alpha.BINARY = load.BINARY.resolve()
    postgres.require(alpha.BINARY.is_file(), "Build the selected binary first")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(partial(run, smoke=args.smoke))
    print("Arena load OK, both seats and all awards verified")
