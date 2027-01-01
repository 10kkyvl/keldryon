"""Install only the local Go SDK and measure the first message and game."""

from functools import partial
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
from time import perf_counter_ns
from zipfile import ZipFile

import alpha
import doctor
import pack_modules
import postgres
import recovery


def timed(report, name, action, *args, **kwargs):
    started = perf_counter_ns()
    value = action(*args, **kwargs)
    report[name + "_ms"] = round((perf_counter_ns() - started) / 1e6, 2)
    return value


def play(report, client, game, expected):
    with alpha.start(game) as (port, _, _):
        result = subprocess.run(
            [client],
            env={"PORT": str(port), "MEASURE_GUEST": "1"},
            check=True,
            timeout=30,
            capture_output=True,
        )
        elapsed, marker = result.stdout.splitlines()
        assert marker == expected and not result.stderr
        report["first_message_ms" if expected == b"guest=ok" else "first_move_ms"] = (
            int(elapsed) / 1000
        )


def accounts(client, report, folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "demo")
    run("createdb", "-w", "-U", "bootstrap", "--owner", "keldryon", "demo")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=30
    )
    assert doctor.diagnose(game).returncode == 0
    play(report, client, game, b"first=ok")
    assert (
        sql(
            "demo", "SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger"
        )
        == b"1|10|1"
    )


def run():
    if not __debug__:
        sys.exit("Use normal Python")
    if not shutil.which("go"):
        sys.exit("Install Go 1.26 or later and check go version")
    postgres.binaries()
    report = {}
    env = {k: v for k, v in os.environ.items() if not k.startswith("KELDRYON_")}
    build = partial(
        subprocess.run, env=env, check=True, capture_output=True, timeout=360
    )
    timed(report, "server_build", build, ["cargo", "build", "--locked"], cwd=alpha.ROOT)
    with tempfile.TemporaryDirectory(prefix="first game ") as folder:
        workspace = Path(folder)
        with ZipFile(pack_modules.build(workspace, "go")) as package:
            package.extractall(workspace)
        module = workspace / "keldryon-go"
        go = partial(build, cwd=module)
        timed(report, "go_dependencies", go, ["go", "mod", "download"])
        go(["go", "mod", "verify"])
        for name in ("guest", "first"):
            shutil.copyfile(
                alpha.ROOT / "sdk/go/examples" / name / "main.go",
                workspace / (name + ".go"),
            )
            timed(
                report,
                name + "_build",
                go,
                [
                    "go",
                    "build",
                    "-mod=readonly",
                    "-o",
                    workspace / name,
                    workspace / (name + ".go"),
                ],
            )
        game = dict(env, KELDRYON_PORT="0")
        assert doctor.diagnose(game).returncode == 0
        timed(
            report,
            "guest_session",
            play,
            report,
            workspace / "guest",
            game,
            b"guest=ok",
        )
        timed(
            report,
            "persistent_drill",
            postgres.disposable,
            partial(accounts, workspace / "first", report),
        )
    print(json.dumps(report, sort_keys=True))
    print("First game OK, two guests, six moves, one reward")


if __name__ == "__main__":
    try:
        run()
    except (OSError, subprocess.SubprocessError, AssertionError):
        sys.exit(
            "First game failed. Run python3 -B tools/doctor.py and check PostgreSQL 16 and go version."
        )
