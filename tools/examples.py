"""Run published programs on a disposable local server without user credentials."""

import argparse
from functools import partial
import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory

import alpha
import backup
import postgres
import recovery

HTTP = {
    "lua": ["lua", "examples/http/profile.lua"],
    "ts": ["node", "examples/http/profile.mts"],
    "go": ["go", "run", "examples/http/profile.go"],
    "rust": [
        "cargo",
        "run",
        "--locked",
        "--quiet",
        "--manifest-path",
        "examples/http/rust/Cargo.toml",
    ],
}
SDK = {
    "ts": ("sdk", ["node", "examples/{name}.mts"]),
    "go": ("sdk/go", ["go", "run", "./examples/{name}"]),
    "lua": ("sdk/lua", ["lua", "examples/{name}.lua"]),
    "rust": (
        "sdk/rust",
        ["cargo", "run", "--locked", "--quiet", "--example", "{name}"],
    ),
}


def environment(port):
    allowed = (
        "PATH",
        "HOME",
        "TMPDIR",
        "LUA_PATH",
        "LUA_CPATH",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "GOPATH",
        "GOCACHE",
    )
    return dict({k: os.environ[k] for k in allowed if k in os.environ}, PORT=str(port))


def stage_godot(path, engine, script):
    binary = shutil.which(engine)
    if not binary:
        raise SystemExit("Godot not found. Use --engine PATH.")
    (path / "project.godot").write_text("config_version=5\n")
    for file in ("client.gd", "operations.gd", "guest.gd", "rotation.gd"):
        shutil.copyfile(alpha.ROOT / "sdk" / file, path / file)
    (path / "main.gd").write_text(script)
    return [
        str(Path(binary).resolve()),
        "--headless",
        "--path",
        str(path),
        "--script",
        "res://main.gd",
    ]


def example(language, mode, port, engine):
    name = "profile" if mode in ("http", "sdk") else mode
    expected = {
        "profile": "level=1",
        "guest": "guest=ok",
        "resume": "resume=ok",
        "rotation": "rotation=ok",
        "replay": "replay=ok",
    }[name]
    with TemporaryDirectory(prefix="keldryon-example-") as work:
        if language == "godot":
            script = (alpha.ROOT / "sdk/examples" / (name + ".gd")).read_text()
            cwd, command = Path(work), stage_godot(Path(work), engine, script)
        elif mode == "http":
            cwd, command = alpha.ROOT, HTTP[language]
        else:
            directory, template = SDK[language]
            cwd = alpha.ROOT / directory
            command = [arg.format(name=name) for arg in template]
        if not shutil.which(command[0]):
            raise SystemExit(f"Install {command[0]} to run {language}")
        result = subprocess.run(
            command,
            env=environment(port),
            cwd=cwd,
            stdout=subprocess.PIPE,
            timeout=40 if language == "godot" else 240,
            check=True,
        )
        lines = result.stdout.strip().splitlines()
        if language == "godot":
            lines = [
                line for line in lines if line and not line.startswith(b"Godot Engine ")
            ]
        postgres.require(
            lines == [expected.encode()], f"Unexpected result for {language}"
        )
        print(f"{language} {expected}", flush=True)


def verify(clients, mode, engine, folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "examples")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "examples")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, check=True, capture_output=True, timeout=30
    )
    with alpha.start(game) as (port, _, _):
        for language in clients:
            example(language, mode, port, engine)
    if mode == "replay":
        count = sql("examples", "SELECT count(*) FROM keldryon.object_receipts")
        postgres.require(int(count) == len(clients), "Expected one receipt per account")
    elif mode != "rotation":
        count = sql(
            "examples",
            "SELECT count(*) FROM keldryon.player_data WHERE name='' AND data->>'level'='1'",
        )
        postgres.require(
            int(count) == len(clients), "Incorrect number of saved profiles"
        )
    postgres.require(
        sql("examples", "SELECT count(*) FROM keldryon.sessions") == b"0",
        "Session remained",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    modes = parser.add_mutually_exclusive_group()
    for mode in ("sdk", "guest", "resume", "rotation", "replay"):
        modes.add_argument("--" + mode, dest="mode", action="store_const", const=mode)
    parser.set_defaults(mode="http")
    parser.add_argument("language", choices=[*SDK, "godot"], nargs="?")
    parser.add_argument(
        "--engine",
        help="Godot executable. Supply this to include Godot in a multi-language run.",
    )
    args = parser.parse_args()
    clients = list(HTTP if args.mode == "http" else SDK)
    if args.mode != "http" and (args.engine or args.language == "godot"):
        clients.append("godot")
    if args.language:
        if args.language not in clients:
            parser.error(f"No {args.mode} example for {args.language}")
        clients = [args.language]
    if args.mode in ("guest", "resume"):
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            for language in clients:
                example(language, args.mode, port, args.engine or "godot")
    else:
        postgres.disposable(partial(verify, clients, args.mode, args.engine or "godot"))
