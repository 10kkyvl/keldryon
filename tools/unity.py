"""Check the checkout-only C# runtime or pair a Unity scene with real Godot."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from pathlib import Path
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
from time import monotonic, sleep

import alpha
import examples
import postgres
import soak
from scenarios.dispatch import start

PACKAGE = alpha.ROOT / "sdk/unity"


def build(work):
    # Keep obj, bin, NuGet and SDK first-run files out of the Unity package.
    source = work / "sdk"
    shutil.copytree(PACKAGE, source)
    checks = source / "Tests~"
    env = dict(
        examples.environment(0),
        DOTNET_CLI_HOME=str(work),
        DOTNET_CLI_TELEMETRY_OPTOUT="1",
        DOTNET_GENERATE_ASPNET_CERTIFICATE="false",
        DOTNET_NOLOGO="1",
        DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE="1",
    )
    config = work / "NuGet.Config"
    config.write_text(
        "<configuration><packageSources><clear/></packageSources></configuration>"
    )
    subprocess.run(
        [
            "dotnet",
            "build",
            "--verbosity",
            "quiet",
            "--disable-build-servers",
            "--configfile",
            config,
        ],
        cwd=checks,
        env=env,
        check=True,
        timeout=90,
    )
    command = ["dotnet", checks / "bin/Debug/net10.0/Checks.dll"]
    subprocess.run(command, cwd=checks, env=env, check=True, timeout=15)
    return partial(
        subprocess.run, cwd=checks, env=env, check=True, timeout=45, capture_output=True
    ), command


def play(work, engine, dotnet, port):
    command = examples.stage_godot(
        work, engine, (PACKAGE / "Tests~/Peer.gd").read_text()
    )
    with (
        ThreadPoolExecutor(1) as pool,
        subprocess.Popen(
            command,
            cwd=work,
            env=examples.environment(port),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as peer,
    ):
        try:

            def queued():
                header = peer.stdout.readline(256)
                assert header.startswith(b"Godot Engine v4.8.")
                assert peer.stdout.readline(256) == b"\n"
                assert peer.stdout.readline(256) == b"queued\n"

            pool.submit(queued).result(15)
            if dotnet is None:
                print("Godot queued. Enter Play mode with SparksScene now.", flush=True)
            else:
                run, command = dotnet
                result = run([*command, str(port)])
                assert result.stdout == b"finished v6 second\n" and not result.stderr
            out, err = peer.communicate(timeout=90 if dotnet is None else 10)
            assert peer.returncode == 0 and out == b"finished v6 second\n" and not err
        finally:
            if peer.poll() is None:
                peer.kill()


def cancel_after_commit(game, sql, dotnet):
    run, command = dotnet
    admin = game["KELDRYON_ADMIN_TOKEN"]
    with alpha.start(game) as (port, call, register):
        key, tokens = start(call, register, "sparks")
        before = soak.read(port, admin)["rpc"]["count"]
        result = run(
            [*command, str(port), "cancel"],
            input=f"{key['match_id']}\n{tokens[0]}\n".encode("ascii"),
        )
        assert result.stdout == b"cancelled\n" and not result.stderr
        assert soak.read(port, admin)["rpc"]["count"] == before + 1
        state = call("match.get", key, tokens[1])
        assert state["version"] == 1 and state["remaining"] == 9
    assert sql("SELECT count(*), sum(version) FROM keldryon.matches") == b"2|7"
    assert sql("SELECT count(*) FROM keldryon.wallet_ledger") == b"1"
    print("C# cancellation after commit OK, one RPC, version 1, no late result.")


def verify(work, args, dotnet, folder, root, env):
    game, sql = soak.project(folder, root, env)
    if args.scene:
        game["KELDRYON_PORT"] = "8031"
    with alpha.start(game) as (port, _, _):
        play(work, args.engine, dotnet, port)
        # In Play mode Godot can finish before the scene reads its final snapshot.
        # Wait for both clients to confirm that read by logging out.
        deadline = monotonic() + 8
        while sql("SELECT count(*) FROM keldryon.sessions") != b"0":
            assert monotonic() < deadline, "Final read and logout missed"
            sleep(0.05)
    assert (
        sql(
            """
        SELECT m.state, m.version, m.remaining, a.name, b.name, m.winner_id=m.second_id
        FROM keldryon.match_state m
        JOIN keldryon.accounts a ON a.id=m.first_id
        JOIN keldryon.accounts b ON b.id=m.second_id
    """,
        )
        == b"finished|6|0|sparks_godot|sparks_csharp|t"
    )
    assert (
        sql(
            """
        SELECT a.name, w.coins, w.points FROM keldryon.wallet_ledger w
        JOIN keldryon.accounts a ON a.id=w.account_id
    """,
        )
        == b"sparks_csharp|10|1"
    )
    if args.scene:
        print("Godot and PostgreSQL OK. Verify 'Sparks v6 won' in the Unity scene.")
    else:
        cancel_after_commit(game, sql, dotnet)
        print(
            ".NET + Godot OK, version 6, second player won, one reward. Unity Editor not run."
        )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--engine", default="godot", help="Godot 4.8 executable")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--scene",
        action="store_true",
        help="wait for SparksScene on loopback port 8031",
    )
    mode.add_argument(
        "--types", action="store_true", help="only .NET fixtures, no server or Godot"
    )
    args = parser.parse_args()
    postgres.require(__debug__, "Assertions required")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    subprocess.run(
        [sys.executable, "-B", alpha.ROOT / "sdk/generate_unity.py", "--check"],
        check=True,
    )
    with TemporaryDirectory(prefix="Keldryon CSharp ") as path:
        work = Path(path)
        dotnet = None if args.scene else build(work)
        if not args.types:
            postgres.disposable(partial(verify, work, args, dotnet))


if __name__ == "__main__":
    main()
