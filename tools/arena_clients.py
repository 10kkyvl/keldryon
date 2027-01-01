"""Play with real SDK processes, then reconcile the worker receipt and durable award."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
from functools import partial
import json
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
from tempfile import TemporaryDirectory

import alpha
import arena
import backup
import examples
import postgres
import recovery
from scenarios.dispatch import start

SDK = alpha.ROOT / "sdk"


def prepare(language, work, engine):
    # Finish compilation before consuming either admission window.
    if language == "go":
        binary = work / "go-arena"
        subprocess.run(
            ["go", "build", "-o", binary, "./examples/arena"],
            cwd=SDK / "go",
            check=True,
            timeout=180,
        )
        return work, [binary]
    if language == "rust":
        root = SDK / "rust"
        subprocess.run(
            ["cargo", "build", "--locked", "--example", "arena"],
            cwd=root,
            check=True,
            timeout=240,
        )
        metadata = subprocess.check_output(
            ["cargo", "metadata", "--format-version=1", "--no-deps", "--locked"],
            cwd=root,
            timeout=20,
        )
        return work, [
            Path(json.loads(metadata)["target_directory"]) / "debug/examples/arena"
        ]
    if language == "godot":
        shutil.copyfile(SDK / "arena.gd", work / "arena.gd")
        return work, examples.stage_godot(
            work, engine, (SDK / "examples/arena.gd").read_text()
        )
    if language == "lua":
        return SDK / "lua", ["lua", "examples/arena.lua"]
    return SDK, ["node", "examples/arena.mts"]


def play(program, port, token, key, worker, run):
    cwd, cmd = program
    env = dict(
        examples.environment(port),
        MATCH_ID=str(key["match_id"]),
        ARENA_PORT=str(worker),
        RUN=str(int(run)),
        ACTIVE=str(int(not worker)),
    )
    result = subprocess.run(
        cmd,
        cwd=cwd,
        env=env,
        input=token.encode("ascii") + b"\n",
        capture_output=True,
        timeout=20,
    )
    lines = [
        line
        for line in result.stdout.splitlines()
        if line and not line.startswith(b"Godot Engine ")
    ]
    # Never forward raw SDK diagnostics or the player's session.
    if result.returncode or result.stderr or lines != [b"arena=ok"]:
        raise AssertionError(
            f"Arena example failed: {Path(cmd[0]).name}, exit {result.returncode}"
        )


def pair(programs, port, tokens, key, worker=0):
    with ThreadPoolExecutor(2) as pool:
        players = [
            pool.submit(play, program, port, token, key, worker, i == 0)
            for i, (program, token) in enumerate(zip(programs, tokens, strict=True))
        ]
        for player in players:
            player.result()


def standalone(programs, port, call, key, tokens, admin):
    issued = call("admin.allocate", dict(key, server="local"), admin)
    server = issued.pop("server_token")
    with arena.arena(assignment=issued) as (child, worker, _):
        assert call("server.started", key, server) == {"started": True}
        pair(programs, port, tokens, key, worker)
        assert child.wait(3) == 0
        receipt = json.loads(child.stdout.readline(512))
        assert receipt.pop("event") == "result"
        assert (
            receipt["match_id"] == key["match_id"]
            and receipt["winner_id"] == issued["first_id"]
        )
        assert 10 <= receipt["ticks"] <= 240
        assert call("server.result", receipt, server) == {"recorded": True}
        assert call("server.result", receipt, server) == {"recorded": False}


def boundary(port, key, token, worker, case):
    result = subprocess.run(
        ["node", "arena.mjs"],
        cwd=SDK,
        env=dict(
            examples.environment(port),
            ARENA_PORT=str(worker),
            MATCH_ID=str(key["match_id"]),
            CASE=case,
        ),
        input=token.encode("ascii") + b"\n",
        capture_output=True,
        timeout=8,
    )
    assert (
        not result.returncode
        and not result.stderr
        and result.stdout == b"boundary=ok\n"
    ), case


def boundaries(port, call, register, admin, sql):
    # The first seat is occupied before the SDK joins. A rejected attempt must
    # leave both participants eligible to receive their initial snapshot.
    foreign = register()["token"]
    for case in ("cancelled", "transport"):
        key, tokens = start(call, register, "arena")
        issued = call("admin.allocate", dict(key, server="local"), admin)
        server = issued.pop("server_token")
        # No tick can race the pending read after the initial snapshot.
        issued["mode"] = "turn"
        with arena.arena(assignment=issued) as (child, worker, _), ExitStack() as stack:
            call("server.started", key, server)
            assert call("arena.ticket", key, foreign, status=404) == {
                "error": "not_found"
            }
            first, second = [call("arena.ticket", key, t)["ticket"] for t in tokens]
            assert (
                first == issued["first_ticket"]
                and second == issued["second_ticket"]
                and first != second
            )
            a = arena.Player(stack, worker, first)
            arena.Player(stack, worker, first, reject=True)
            with ThreadPoolExecutor(1) as pool:
                client = pool.submit(boundary, port, key, tokens[1], worker, case)
                assert a.read()["ticks"] == 0
                if case == "transport":
                    assert a.read()["positions"] == [0, 1]
                    a.sock.shutdown(2)
                client.result()
            assert child.wait(3) == 0
            stopped = json.loads(child.stdout.readline(512))
            assert stopped["event"] == "stopped" and stopped["ticks"] == int(
                case == "transport"
            )
        assert all(call("wallet.get", {}, t) == {"coins": 0} for t in tokens)
        sql(
            f"UPDATE keldryon.arena_dispatch SET issued_at=statement_timestamp()-interval '11 seconds' WHERE match_id={key['match_id']}"
        )
        boundary(port, key, tokens[0], worker, "expired")
        assert call("arena.ticket", key, foreign, status=404) == {"error": "not_found"}


def check(programs, full, folder, root, env):
    run, query, game = recovery.cluster(folder, root, env, "clients")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "clients")
    admin = secrets.token_hex(32)
    game["KELDRYON_ADMIN_TOKEN"] = admin
    sql = partial(query, "clients")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=30
    )
    names = list(programs)
    pairs = list(zip(names, names[1:] + names[:1]))
    if not full:
        pairs = pairs[:1]
    for mode in ("0", "1", "fixed") if full else ("0",):
        with alpha.start(dict(game, KELDRYON_ARENA_RESUME=mode)) as (
            port,
            call,
            register,
        ):
            for left, right in pairs:
                key, tokens = start(call, register, "arena")
                first = call("match.get", key, tokens[0])["first_id"]
                clients = (programs[left], programs[right])
                if mode == "0":
                    standalone(clients, port, call, key, tokens, admin)
                else:
                    pair(clients, port, tokens, key)
                for token, coins in zip(tokens, [10, 0], strict=True):
                    state = call("match.get", key, token)
                    assert state["state"] == "finished" and state["winner_id"] == first
                    assert call("wallet.get", {}, token) == {"coins": coins}
                assert (
                    sql(
                        f"SELECT count(*),sum(points),sum(coins) FROM keldryon.wallet_ledger JOIN keldryon.arena_results USING(match_id) WHERE match_id={key['match_id']}"
                    )
                    == b"1|1|10"
                )
                label = {"0": "worker", "1": "turn", "fixed": "fixed"}[mode]
                print(f"{left} + {right} {label} arena=ok", flush=True)
            if full and mode == "0":
                boundaries(port, call, register, admin, sql)


def installed(programs):
    """Use the installed SDK and its actual import paths in a fresh consumer."""
    postgres.disposable(partial(check, programs, False))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("language", choices=[*examples.SDK, "godot"], nargs="?")
    cli.add_argument("--engine", default="godot")
    args = cli.parse_args()
    names = ["ts", "go", "lua", "rust", "godot"]
    if args.language:
        names = [args.language, "lua" if args.language == "ts" else "ts"]
    with TemporaryDirectory(prefix="Arena SDK ") as tmp:
        programs = {name: prepare(name, Path(tmp), args.engine) for name in names}
        postgres.disposable(partial(check, programs, True))


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    main()
