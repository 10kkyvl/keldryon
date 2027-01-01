"""Read-only developer checks. Use the binary's doctor command on a deployed node."""

import json
import os
from pathlib import Path
import re
import socket
import subprocess
import sys
import tempfile

import alpha


def tools():
    for name in ("rustc", "cargo"):
        try:
            result = subprocess.run(
                [name, "--version"],
                capture_output=True,
                timeout=8,
                env={
                    k: v for k, v in os.environ.items() if not k.startswith("KELDRYON_")
                },
            )
        except (OSError, subprocess.TimeoutExpired):
            raise SystemExit(
                f"Install stable Rust with {name}, then run {name} --version"
            ) from None
        version = re.match(rb"\w+ (\d+\.\d+\.\d+)", result.stdout)
        if result.returncode or not version:
            raise SystemExit(f"Check {name} --version")
        print(name, version[1].decode(), flush=True)
    if not alpha.BINARY.is_file():
        raise SystemExit("Build first with cargo build --locked")


def diagnose(env, cwd=None):
    return subprocess.run(
        [alpha.BINARY, "doctor"], env=env, cwd=cwd, capture_output=True, timeout=10
    )


def test():
    import postgres
    import projects

    def check(env, expected):
        with tempfile.TemporaryDirectory(prefix="game folder ") as new:
            result = diagnose(env, new)
            assert not list(Path(new).iterdir())
        assert (result.returncode == 0) == (expected in ("guest", "accounts"))
        report = json.loads(result.stdout or result.stderr)
        assert expected in report.get("mode", report.get("reason", ""))
        assert all(
            t not in (result.stdout + result.stderr)
            for t in (b"private_value", b"password=", b"host=", b"127.0.0.1")
        )
        return report

    def database(folder, root, env):
        _, query, config, _ = projects.provision(folder, root, env)
        game = dict(
            config("first", projects.A),
            KELDRYON_NODE_NAME="not-registered",
            KELDRYON_NODE_REGION="demo",
            KELDRYON_NODE_SLOTS="2",
        )
        stamp = (
            "SELECT version,applied_at FROM keldryon.schema_migrations ORDER BY version"
        )
        saved = query("first", stamp, projects.A)
        for _ in range(2):
            assert check(game, "accounts")["postgres"] // 10000 == 16
        assert query("first", stamp, projects.A) == saved
        assert (
            query("first", "SELECT count(*) FROM keldryon.cluster_nodes", projects.A)
            == b"0"
        )
        query(
            "first",
            "INSERT INTO keldryon.schema_migrations(version) VALUES(999)",
            projects.A,
        )
        check(game, "unexpected schema")
        query(
            "first",
            "DELETE FROM keldryon.schema_migrations WHERE version >= "
            "(SELECT max(version) FROM keldryon.schema_migrations WHERE version < 999)",
            projects.A,
        )
        check(game, "back up first")
        assert query("first", stamp, projects.A) == saved.rsplit(b"\n", 1)[0]

    env = {k: v for k, v in os.environ.items() if not k.startswith("KELDRYON_")}
    with socket.socket() as taken:
        taken.bind(("127.0.0.1", 0))
        taken.listen()
        check(dict(env, KELDRYON_PORT=str(taken.getsockname()[1])), "port busy")
    guest = dict(env, KELDRYON_PORT="0")
    for _ in range(2):
        check(guest, "guest")
    check(dict(guest, KELDRYON_PORT="private_value"), "KELDRYON_PORT")
    check(dict(guest, KELDRYON_DATABASE_URL="private_value"), "invalid database")
    check(dict(guest, KELDRYON_RATE_LIMITS="private_value"), "KELDRYON_RATE_LIMITS")
    postgres.disposable(database)
    print(
        "Doctor OK, clean folder, guest, busy port, settings and read-only schema checks"
    )


if __name__ == "__main__":
    tools()
    if sys.argv[1:] == ["--test"] and __debug__:
        test()
    elif len(sys.argv) == 1:
        result = diagnose(os.environ)
        print((result.stdout or result.stderr).decode().strip())
        sys.exit(result.returncode)
    else:
        sys.exit("Usage: python3 -B tools/doctor.py [--test]")
