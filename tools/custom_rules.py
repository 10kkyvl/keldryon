"""Build a separate Rust game and exercise the real team API on disposable data."""

import argparse
import json
import os
from pathlib import Path
import shutil
import signal
import subprocess
import tempfile
import time

import alpha
import backup
import postgres
import recovery
from scenarios.game import race

SAMPLE = alpha.ROOT / "examples/custom-rules"


def create(project):
    if project.exists():
        raise SystemExit("Choose a new directory for the game")
    project.mkdir()
    (project / "src").mkdir()
    template = (SAMPLE / "Cargo.toml.in").read_text()
    dependency = Path(os.path.relpath(alpha.ROOT, project)).as_posix()
    (project / "Cargo.toml").write_text(
        template.replace('"@KELDRYON@"', json.dumps(dependency, ensure_ascii=False))
    )
    shutil.copyfile(alpha.ROOT / "Cargo.lock", project / "Cargo.lock")
    shutil.copyfile(SAMPLE / "game.rs", project / "src/main.rs")


def build(project):
    create(project)
    # Fault injection is a separate executable, absent from the starter project.
    (project / "src/bin").mkdir()
    shutil.copyfile(SAMPLE / "faults.rs", project / "src/bin/faults.rs")
    target = project / "target"
    subprocess.run(
        ["cargo", "build", "--offline", "--target-dir", target],
        cwd=project,
        check=True,
        timeout=240,
    )
    return target / "debug/beacons", target / "debug/faults"


def join(call, players):
    leader = players[0]
    token = leader["token"]
    key = call("party.create", {"capacity": len(players)}, token)
    for member in players[1:]:
        call("friend.request", {"player_id": member["id"]}, token)
        call("friend.accept", {"player_id": leader["id"]}, member["token"])
        call("party.invite", dict(key, player_id=member["id"]), token)
        call("party.accept", key, member["token"])
    args = dict(key, revision=call("party.get", {}, token)["revision"])
    for member in players:
        call("party.confirm", dict(args, ready=True), member["token"])
    return call("team.join", dict(args, region="local"), token)


def begin(call, register, size):
    players = [register() for _ in range(2 * size)]
    assert join(call, players[:size])["state"] == "queued"
    matched = join(call, players[size:])
    assert matched["state"] == "ready"
    key = {"match_id": matched["match_id"]}
    for player in players:
        board = call("team.ready", dict(key, accept=True), player["token"])
    assert board["state"] == "playing" and board["version"] == 0
    assert [s["team"] for s in board["seats"]] == [1] * size + [2] * size
    assert [s["account_id"] for s in board["seats"]] == [p["id"] for p in players]
    return key, [p["token"] for p in players], board


def beacons(env, binary, other, sql):
    with alpha.start(env, binary=binary) as (_, call, register):
        key, tokens, board = begin(call, register, 3)
        assert (board["ruleset"], board["revision"]) == ("beacons", 1)
        assert board["board"] == {"lit": [False] * 6}
        first = dict(key, command={"beacon": 0}, version=0)
        for invalid in ({"beacon": 1}, {"beacon": "0"}, {"beacon": 0, "actor": 1}):
            assert call(
                "team.move", dict(first, command=invalid), tokens[0], status=409
            ) == {"error": "conflict"}
        assert call("team.get", key, tokens[1]) == board
        first_board = call("team.move", first, tokens[0])
        assert first_board["board"] == {"lit": [True] + [False] * 5}
        assert first_board["version"] == 1
        for version in (0, 1):
            call("team.move", dict(first, version=version), tokens[0], status=409)
        assert call("team.get", key, tokens[3]) == first_board
    # A different ruleset must not reinterpret an in-flight board.
    incompatible = subprocess.run([other], env=env, timeout=8, capture_output=True)
    assert incompatible.returncode != 0 and not incompatible.stdout
    assert json.loads(incompatible.stderr)["event"] == "error"
    with alpha.start(env, binary=binary) as (_, call, _):
        assert call("team.get", key, tokens[5]) == first_board
        for version, seat in enumerate((4, 1), 1):
            state = call(
                "team.move",
                dict(key, command={"beacon": seat}, version=version),
                tokens[seat],
            )
            assert state["version"] == version + 1 and state["winner_team"] is None
        final = dict(key, command={"beacon": 2}, version=3)
        outcomes = race(
            lambda token: call("team.move", final, token, status=(200, 409)),
            tokens[2],
            tokens[2],
        )
        assert outcomes.count({"error": "conflict"}) == 1
        done = next(o for o in outcomes if "version" in o)
        assert done["state"] == "finished" and done["winner_team"] == 1
        assert done["version"] == 4
        assert done["board"] == {"lit": [True, True, True, False, True, False]}
    with alpha.start(env, binary=binary) as (_, call, _):
        call("team.move", final, tokens[2], status=409)
        for seat, token in enumerate(tokens):
            assert call("team.get", key, token) == done
            assert call("wallet.get", {}, token) == {"coins": 10 if seat < 3 else 0}
            assert call("team.history", {}, token)["items"] == [
                dict(
                    key,
                    ruleset="beacons",
                    revision=1,
                    team=seat // 3 + 1,
                    winner_team=1,
                    won=seat < 3,
                )
            ]
    assert (
        sql(
            "SELECT count(*) FROM keldryon.team_games WHERE winner_team=1 AND version=4"
        )
        == b"1"
    )
    assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == b"3"


def failures(env, binary):
    with alpha.start(env, binary=binary) as (_, call, register):
        key, tokens, initial = begin(call, register, 4)
        assert initial["ruleset"] == "probe" and initial["revision"] == 7

        def probe(name, status, version=0):
            return call(
                "team.move",
                dict(key, version=version, command={"test": name}),
                tokens[4],
                status=status,
            )

        # {"test":""} contributes 11 UTF-8 bytes. Test bytes, not characters.
        assert probe("é" * 507, 409) == {"error": "conflict"}
        for name in (
            "fail",
            "crash",
            "foreign",
            "unreadable",
            "overflow",
            "flood",
            "slow",
        ):
            start = time.monotonic()
            assert probe(name, 503) == {"error": "unavailable"}, name
            assert time.monotonic() - start < 2
            assert call("team.get", key, tokens[7]) == initial
        assert probe("x" * 1013, 200)["board"] == {"data": "x" * 1013}
        assert probe("boundary", 200, 1)["board"] == {"data": "x" * 8181}
        assert probe("finish", 200, 2)["winner_team"] == 2


def suite(folder, root, env, binary, faults):
    run, sql, game = recovery.cluster(folder, root, env, "custom")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "custom")
    subprocess.run(
        [binary, "migrate"], env=game, check=True, timeout=20, capture_output=True
    )
    beacons(game, binary, faults, lambda statement: sql("custom", statement))
    failures(game, faults)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--create", type=Path, help="write the starter into a new directory and exit"
    )
    args = parser.parse_args()
    if args.create:
        create(args.create.resolve())
        return
    with tempfile.TemporaryDirectory(prefix="studio game ") as work:
        binary, faults = build(Path(work).resolve() / "project")
        bad = subprocess.run([faults, "incompatible"], timeout=5, capture_output=True)
        assert bad.returncode != 0 and not bad.stdout
        assert json.loads(bad.stderr) == {
            "event": "error",
            "reason": "incompatible game registration",
        }
        postgres.disposable(lambda *args: suite(*args, binary, faults))
    print("Custom rules OK: 3v3, 4v4, restart, limits, failures and one result")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    main()
