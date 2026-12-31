"""Run the four published HTTP examples against one disposable local game."""

import argparse
from functools import partial
import os
import shutil
import subprocess

import alpha
import backup
import postgres
import recovery


CLIENTS = {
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


def verify(clients, folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "examples")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "examples")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, check=True, capture_output=True, timeout=30
    )
    with alpha.start(game) as (port, _, _):
        for language in clients:
            command = CLIENTS[language]
            if not shutil.which(command[0]):
                raise SystemExit(f"Install {command[0]} to run {language}")
            # No account credentials or database connection strings go to the client.
            allowed = (
                "PATH",
                "HOME",
                "TMPDIR",
                "LUA_PATH",
                "LUA_CPATH",
                "CARGO_HOME",
                "RUSTUP_HOME",
            )
            client_env = {k: os.environ[k] for k in allowed if k in os.environ}
            result = subprocess.run(
                command,
                env=dict(client_env, PORT=str(port)),
                cwd=alpha.ROOT,
                stdout=subprocess.PIPE,
                timeout=240,
                check=True,
            )
            postgres.require(
                result.stdout.strip() == b"level=1", "Unexpected client result"
            )
            print(f"{language} level=1", flush=True)
    count = sql(
        "examples",
        "SELECT count(*) FROM keldryon.player_data WHERE name='' AND data->>'level'='1'",
    )
    postgres.require(int(count) == len(clients), "Incorrect number of saved profiles")
    postgres.require(
        sql("examples", "SELECT count(*) FROM keldryon.sessions") == b"0",
        "Session remained",
    )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("language", choices=CLIENTS, nargs="?")
    language = parser.parse_args().language
    postgres.disposable(partial(verify, [language] if language else list(CLIENTS)))
