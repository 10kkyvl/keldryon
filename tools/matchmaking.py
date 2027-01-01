"""Replay two team queues deterministically, then check a small trace against PostgreSQL."""

from collections import Counter
from dataclasses import dataclass, field
from math import ceil
from random import Random
import signal
from statistics import median
import sys

import alpha
import postgres
import recovery
import soak
import team_game

SEED = 77
HORIZON = 1800
TTL = 300
MAX_WAIT_P95 = 120
MAX_UNPAIRED_PERCENT = 10


@dataclass(frozen=True)
class Party:
    name: str
    at: int
    region: str
    rtt: int | None
    wins: tuple[int, int] = (0, 0)
    cancel_at: int | None = None


@dataclass
class Outcome:
    pairs: list[tuple[Party, Party]] = field(default_factory=list)
    waiting: list[Party] = field(default_factory=list)
    cancelled: list[Party] = field(default_factory=list)
    expired: list[Party] = field(default_factory=list)
    skipped: Counter = field(default_factory=Counter)

    def decisions(self):
        # Candidate scans are local diagnostics. The API exposes these decisions.
        return self.pairs, self.cancelled, self.expired, self.waiting


def traffic():
    rng = Random(SEED)
    arrivals = []
    for i in range(1800):
        at = rng.randrange(HORIZON)
        region = rng.choices(["east", "west", "rare"], [65, 33, 2])[0]
        cancel = at + rng.randint(5, 90) if rng.randrange(4) == 0 else None
        wins = (rng.randrange(31), rng.randrange(31))
        arrivals.append(Party(str(i), at, region, rng.randint(1, 150), wins, cancel))
    return arrivals


def events(parties):
    # An expired ticket cannot be cancelled or paired at the same instant.
    order = []
    for index, p in enumerate(parties):
        order.extend([(p.at, 2, index), (p.at + TTL, 0, index)])
        if p.cancel_at is not None:
            order.append((p.cancel_at, 1, index))
    for at, action, index in sorted(order):
        if at >= HORIZON:
            break
        yield at, ("expire", "cancel", "join")[action], parties[index]


def gap(a, b):
    return abs(sum(a.wins) - sum(b.wins)) / 2


def skip(a, b, measured):
    if a.region != b.region:
        return "region"
    if measured:
        if (a.rtt is None) != (b.rtt is None):
            return "mode"
        if a.rtt is not None:
            if abs(a.rtt - b.rtt) > 50:
                return "rtt"
            if gap(a, b) > min(10, 2 + 2 * ((b.at - a.at) // 30)):
                return "rating"
    return None


def simulate(parties, measured):
    result = Outcome()
    pending = {}
    for _, action, p in events(parties):
        if action != "join":
            if pending.pop(p.name, None):
                bucket = result.expired if action == "expire" else result.cancelled
                bucket.append(p)
            continue
        for other in pending.values():
            reason = skip(other, p, measured)
            if not reason:
                break
            result.skipped[p.region, reason] += 1
        else:
            assert len(pending) < 512, "Stop: team queue capacity exceeded"
            pending[p.name] = p
            continue
        del pending[other.name]
        result.pairs.append((other, p))
    result.waiting = list(pending.values())
    paired = [p for pair in result.pairs for p in pair]
    all_parties = paired + result.waiting + result.cancelled + result.expired
    assert Counter(all_parties) == Counter(parties), "Lost or duplicated party"
    for a, b in result.pairs:
        age = b.at - a.at
        assert a.region == b.region and 0 <= age < TTL
        assert a.cancel_at is None or b.at < a.cancel_at
        if measured:
            if a.rtt is None or b.rtt is None:
                assert a.rtt is b.rtt is None
            else:
                assert abs(a.rtt - b.rtt) <= 50
                # Check the widening schedule independently at each boundary.
                allowed = 2 + 2 * sum(age >= t for t in (30, 60, 90, 120))
                assert abs(sum(a.wins) - sum(b.wins)) <= 2 * allowed
    return result


def p95(values):
    return sorted(values)[ceil(0.95 * len(values)) - 1]


def spread(values):
    return f"{median(values):g}/{p95(values):g}/{max(values):g}"


def report(outcome, measured, region):
    def include(p):
        return region == "all" or region == p.region

    pairs = [(a, b) for a, b in outcome.pairs if include(a)]
    waits = [t for a, b in pairs for t in (b.at - a.at, 0)]
    ratings = [gap(a, b) for a, b in pairs]
    delays = [abs(a.rtt - b.rtt) for a, b in pairs]
    waiting, cancelled, expired = [
        sum(map(include, bucket))
        for bucket in (outcome.waiting, outcome.cancelled, outcome.expired)
    ]
    missed = waiting + cancelled + expired
    total = len(waits) + missed
    skips = Counter()
    for (source, reason), count in outcome.skipped.items():
        if source == region or region == "all":
            skips[reason] += count
    print(
        f"{'measured' if measured else 'fifo'} region={region} arrivals={total} "
        f"pairs={len(pairs)} wait_s={median(waits):g}/{p95(waits)} "
        f"unpaired={missed} waiting={waiting} cancelled={cancelled} expired={expired} "
        f"rating_gap={spread(ratings)} rtt_gap_ms={spread(delays)} "
        f"skipped_region={skips['region']} skipped_rtt={skips['rtt']} "
        f"skipped_rating={skips['rating']} skipped_mode={skips['mode']}"
    )
    return p95(waits), missed * 100 / total, p95(ratings)


# The unmeasured seats F and H must never meet a measured ticket. C can
# pick A or B and must pick A. D initially misses B by half a rating point.
HAND = [
    Party("A", 0, "east", 20),
    Party("B", 1, "east", 71),
    Party("C", 2, "east", 45),
    Party("D", 3, "east", 70, (2, 3)),
    Party("E", 4, "east", 100),
    Party("F", 5, "east", None, (2, 3)),
    Party("G", 6, "east", 120, (2, 3)),
    Party("H", 7, "east", None),
    Party("I", 8, "rare", 50, cancel_at=10),
    Party("J", 10, "rare", 50),
    Party("L", 11, "east", 40),
    Party("M", 41, "east", 40, (4, 4)),
    Party("N", 42, "east", 40),
    Party("O", 162, "east", 40, (10, 10)),
    Party("Y", 200, "east", 40),
    Party("K", 310, "rare", 50),
    Party("Z", 350, "east", 40, (10, 11)),
    Party("Q", 1799, "rare", 50),
]


def check_hand(result, measured):
    pairs = [a.name + b.name for a, b in result.pairs]
    expected = "AC BE DG FH LM NO" if measured else "AB CD EF GH LM NO YZ"
    assert pairs == expected.split(), "Wrong pair order"
    assert [p.name for p in result.cancelled] == ["I"]
    expired = ["J", "Y", "K", "Z"] if measured else ["J", "K"]
    assert [p.name for p in result.expired] == expired
    assert [p.name for p in result.waiting] == ["Q"]


def compare():
    parties = traffic()
    print(f"seed={SEED} seconds={HORIZON} wait=p50/p95 gap=p50/p95/max")
    baseline = {}
    for measured in (False, True):
        check_hand(simulate(HAND, measured), measured)
        outcome = simulate(parties, measured)
        assert outcome == simulate(traffic(), measured), "Replay drift"
        for region in ("all", "east", "west", "rare"):
            wait, missed, rating = report(outcome, measured, region)
            if measured:
                quality = (
                    wait <= MAX_WAIT_P95
                    and missed <= MAX_UNPAIRED_PERCENT
                    and rating < baseline[region]
                )
                print(
                    f"region={region} quality_target={'met' if quality else 'missed'}"
                )
            else:
                baseline[region] = rating


def prepare(call, register):
    # Earn the input scores through real duel settlements. The only fixture
    # edits in the database below are ticket timestamps in this private cluster.
    loser = register()["token"]
    players = {}
    settings = {}
    for p in HAND:
        players[p] = pair = [register(), register()]
        for player, wins in zip(pair, p.wins, strict=True):
            token = player["token"]
            for _ in range(wins):
                duel = recovery.begin(call, loser, token)
                recovery.finish(call, loser, token, duel)
            assert call("leaderboard.me", {}, token)["score"] == wins
        settings[p] = dict(team_game.prepare(call, pair), region=p.region)
    return players, settings


def observe(call, sql, players, settings, measured):
    result = Outcome()
    pending = {}
    for at, action, p in events(HAND):
        leader, member = [player["token"] for player in players[p]]
        if action != "join" and p not in pending:
            continue
        # Align each ticket to virtual time without waiting five real minutes.
        if pending:
            times = ",".join(f"({qid},{at - old.at})" for old, qid in pending.items())
            sql(f"""
                UPDATE keldryon.team_queue q SET
                    queued_at=statement_timestamp()-age_s*interval '1 second',
                    deadline=statement_timestamp()+(300-age_s)*interval '1 second'
                FROM (VALUES {times}) t(id,age_s) WHERE q.queue_id=t.id
            """)
        if action != "join":
            receipt = call("team.cancel", {"queue_id": pending.pop(p)}, member)
            assert receipt["cancelled"] is (action == "cancel")
            assert call("team.current", {}, leader)["state"] == "idle"
            bucket = result.expired if action == "expire" else result.cancelled
            bucket.append(p)
            continue
        args = settings[p].copy()
        if measured and p.rtt is not None:
            args["latency_ms"] = p.rtt
        state = call("team.join", args, leader)
        assert call("team.current", {}, member) == state
        if state["state"] == "queued":
            pending[p] = state["queue_id"]
            assert (
                sql(f"""
                SELECT deadline-queued_at BETWEEN interval '299.999 seconds' AND interval '300 seconds'
                FROM keldryon.team_queue WHERE queue_id={state["queue_id"]}
            """)
                == b"t"
            )
            continue
        assert state["state"] == "ready"
        key = {"match_id": state["match_id"]}
        match = call("team.get", key, member)
        ids = [seat["account_id"] for seat in match["seats"]]
        other = next(old for old in pending if players[old][0]["id"] == ids[0])
        assert ids == [account["id"] for account in players[other] + players[p]]
        assert match["region"] == p.region and match["state"] == "ready"
        result.pairs.append((other, p))
        del pending[other]
        assert (
            call("team.ready", dict(key, accept=False), leader)["state"] == "declined"
        )
    result.waiting = list(pending)
    for p, ticket in pending.items():
        token = players[p][0]["token"]
        assert call("team.current", {}, token)["queue_id"] == ticket
        assert call("team.cancel", {"queue_id": ticket}, token)["cancelled"]
    assert sql("SELECT count(*) FROM keldryon.team_queue WHERE deadline>now()") == b"0"
    return result


def live(folder, root, env):
    game, sql = soak.project(folder, root, env)
    with alpha.start(game) as (_, call, register):
        players, settings = prepare(call, register)
        for measured in (False, True):
            result = observe(call, sql, players, settings, measured)
            check_hand(result, measured)
            expected = simulate(HAND, measured)
            assert result.decisions() == expected.decisions(), (
                "Server and simulation disagree"
            )


if __name__ == "__main__":
    postgres.require(
        __debug__ and len(sys.argv) == 1, "Usage: python3 -B tools/matchmaking.py"
    )
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    compare()
    postgres.disposable(live)
    print(
        "Matchmaking OK, repeatable stream and both hand traces verified on PostgreSQL"
    )
