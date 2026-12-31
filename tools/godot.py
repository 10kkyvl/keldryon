"""Check generated Godot models and run two clients against a fresh loopback game."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from hashlib import sha256
import json
import os
import re
from pathlib import Path
import shutil
import signal
import subprocess
import sys
from tempfile import TemporaryDirectory
import examples

import alpha
import backup
import postgres
import recovery

ROOT = alpha.ROOT


def scene(engine, project, env, show, account):
    command = [engine, "--path", project]
    if show:
        command.extend(["--position", "40,100" if account["host"] else "610,100"])
        desktop = ("DISPLAY", "XAUTHORITY", "WAYLAND_DISPLAY", "XDG_RUNTIME_DIR")
        env = dict(
            env, **{name: os.environ[name] for name in desktop if name in os.environ}
        )
    else:
        command.append("--headless")
    command.extend(["--", "--pair"])
    if show:
        command.append("--show")
    result = subprocess.run(
        command,
        cwd=project,
        env=env,
        input=json.dumps(account).encode() + b"\n",
        capture_output=True,
        timeout=30,
    )
    reports = [
        line[8:] for line in result.stdout.splitlines() if line.startswith(b"PAIR_OK ")
    ]
    if result.returncode or result.stderr or len(reports) != 1 or len(reports[0]) != 64:
        raise SystemExit("Godot scene did not confirm a completed game")
    return reports[0]


def play(engine, show, folder, root, env):
    run, _, game = recovery.cluster(folder, root, env, "pair")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "pair")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, timeout=20, check=True
    )
    project = root / "Keldryon Pair"
    project.mkdir()
    for source in (
        "examples/godot/project.godot",
        "examples/godot/pair.tscn",
        "examples/godot/pair.gd",
        "sdk/client.gd",
        "sdk/operations.gd",
    ):
        shutil.copyfile(ROOT / source, project / Path(source).name)
    with alpha.start(game) as (port, call, register):
        a, b = register(), register()
        players = [
            dict(
                port=port,
                host=own is a,
                name=own["name"],
                secret=own["secret"],
                id=own["id"],
                peer=other["id"],
            )
            for own, other in ((a, b), (b, a))
        ]
        with ThreadPoolExecutor(2) as pool:
            reports = list(
                pool.map(partial(scene, engine, project, env, show), players)
            )
        history = call("wallet.history", {}, b["token"])["items"]
        assert len(history) == 1
        key = {"match_id": history[0]["match_id"]}
        final = call("match.get", key, a["token"])
        assert final["state"] == "finished" and final["winner_id"] == b["id"]
        assert final["version"] == 6 and final["remaining"] == 0
        wire = json.dumps(final, sort_keys=True, separators=(",", ":")).encode()
        assert reports == [sha256(wire).hexdigest().encode()] * 2, (
            "Godot/server snapshots differ"
        )
    with alpha.start(game) as (_, call, _):
        assert call("match.get", key, b["token"]) == final
        assert recovery.rewards(call, a["token"], b["token"], final) == history
        assert call("wallet.history", {}, a["token"])["items"] == []
    print(
        "Two Godot clients, private lobby, max ID/null, stale version, restored sessions, equal state and one award after restart OK"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--engine", default="godot", help="Godot 4.8 stable or 4.7.2 executable"
    )
    parser.add_argument("--require-engine", action="store_true")
    parser.add_argument(
        "--show", action="store_true", help="show both automated game windows"
    )
    args = parser.parse_args()
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    subprocess.run(
        [sys.executable, "-B", "sdk/generate.py", "--check"],
        cwd=ROOT,
        check=True,
        timeout=15,
    )
    print("Generation checked for all five SDKs", flush=True)
    engine = shutil.which(args.engine)
    if not engine:
        reason = "SKIPPED Godot scene: engine unavailable"
        if args.require_engine or args.show or args.engine != "godot":
            raise SystemExit(reason)
        print(reason)
        return
    engine = Path(engine).resolve()
    version = (
        subprocess.check_output([engine, "--version"], timeout=10).decode().strip()
    )
    # The first stable release omits the patch number (4.8.stable).
    stable = re.match(r"^(4\.8(?:\.\d+)?|4\.7\.2)\.stable(?:\.|$)", version)
    if not stable:
        raise SystemExit("Expected Godot 4.8 stable or 4.7.2 stable")
    print(f"Running Godot {stable[1]}", flush=True)
    with TemporaryDirectory(prefix="keldryon-guest-") as work:
        script = (ROOT / "sdk/tests/guest.gd").read_text()
        command = examples.stage_godot(Path(work), engine, script)
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            output = subprocess.run(
                command,
                env=examples.environment(port),
                cwd=work,
                check=True,
                stdout=subprocess.PIPE,
                timeout=25,
            )
        postgres.require(
            b"guest checks OK" in output.stdout.splitlines(), "Guest checks failed"
        )
        print("Godot event validation, idle wait and disconnect OK", flush=True)
    postgres.disposable(partial(play, engine, args.show))


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    main()
