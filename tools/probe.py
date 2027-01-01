"""Check whether existing tests reject known faults in a disposable public copy."""

import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
RELAY = "rooms::tests::session_expiry_blocks_sender_before_timer_cleanup"


def snapshot(work):
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf-8"))
    # The server crate excludes standalone SDK inputs used by generation and docs.
    for pattern in [
        *manifest["package"]["include"],
        "sdk/rust/src/operations.rs",
        "sdk/unity/Runtime/Operations.cs",
        "sdk/unity/package.json",
    ]:
        # A leading slash anchors a Cargo glob at the package root.
        pattern = pattern.removeprefix("/")
        if ".." in Path(pattern).parts or Path(pattern).is_absolute():
            raise SystemExit("Unsafe package pattern")
        for source in ROOT.glob(pattern):
            if source.resolve() != source or not source.is_file():
                raise SystemExit("Unsafe package input")
            target = work / source.relative_to(ROOT)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)


def offline_cache(work):
    # Cargo updates its cache metadata even offline. Leave the user's cache alone.
    registry = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")) / "registry"

    def skip_links(parent, names):
        return [name for name in names if (Path(parent) / name).is_symlink()]

    for kind in ("index", "cache"):
        for source in (registry / kind).glob("index.crates.io-*"):
            if not source.is_symlink():
                shutil.copytree(
                    source,
                    work / ".cargo/registry" / kind / source.name,
                    ignore=skip_links,
                )


def probe(work, name, filename, before, after, command, reason, *, live=None):
    relay = command[0] == "cargo"
    path = work / filename
    original = path.read_bytes()
    if original.count(before) != 1:
        raise SystemExit(f"{name} — missing or ambiguous mutation target")

    env = {
        "PATH": os.environ.get("PATH", os.defpath),
        "HOME": str(Path.home()),
        "TMPDIR": str(work),
        "CARGO_HOME": str(work / ".cargo"),
        "CARGO_TARGET_DIR": str(work / "target"),
    }
    if live and "KELDRYON_PG_BIN" in os.environ:
        env["KELDRYON_PG_BIN"] = str(Path(os.environ["KELDRYON_PG_BIN"]).resolve())

    def run(stage):
        try:
            if live:
                build = subprocess.run(
                    ["cargo", "build", "--locked", "--offline", "--jobs", "2"],
                    cwd=work,
                    env=env,
                    capture_output=True,
                    timeout=240,
                )
                if build.returncode:
                    raise SystemExit(
                        f"{name} — {stage} build failed, detection unproven"
                    )
            return subprocess.run(
                command,
                cwd=work,
                capture_output=True,
                timeout=240,
                env=env,
            )
        except (OSError, subprocess.TimeoutExpired):
            raise SystemExit(f"{name} — {stage} could not run or timed out") from None

    def control(stage):
        result = run(stage)
        if (
            result.returncode
            or (relay and f"test {RELAY} ... ok".encode() not in result.stdout)
            or (live and live.encode() not in result.stdout.splitlines())
        ):
            raise SystemExit(f"{name} — {stage} failed or test absent")

    control("baseline")
    try:
        path.write_bytes(original.replace(before, after))
        result = run("mutation")
    finally:
        path.write_bytes(original)
    control("restoration")
    if result.returncode == 0:
        raise SystemExit(f"{name} — mutation survived")
    if relay:
        detected = (
            result.returncode == 101
            and f"test {RELAY} ... FAILED".encode() in result.stdout
            and reason.encode() in result.stdout.splitlines()
        )
    elif live:
        detected = result.returncode == 1 and result.stderr.splitlines()[-1:] == [
            f"AssertionError: {reason}".encode()
        ]
    else:
        detected = result.returncode == 1 and result.stderr.strip() == reason.encode()
    if not detected:
        raise SystemExit(f"{name} — unrelated failure, detection unproven")
    print(f"{name} — baseline OK, caught [{reason}], restored OK", flush=True)


def game_probes(work):
    # Compile each change on its own. The RPC tests and their inputs stay fixed.
    rules = [sys.executable, "-B", "-S", "tools/rules.py"]
    passed = "All 72 games, 469 legal moves, 454 illegal takes, 72 replays and awards after restart OK"
    probe(
        work,
        "fixed opening clock",
        "src/api/game.rs",
        b"+ turn_seconds * interval '1 second'\n                             ELSE deadline",
        b"+ interval '60 seconds'\n                             ELSE deadline",
        rules,
        "('Wrong deadline', 'match.ready', 300)",
        live=passed,
    )
    probe(
        work,
        "absent owner exempt from presence",
        "src/api/game.rs",
        b"AND heartbeat_at > statement_timestamp() - interval '30 seconds'",
        b"AND (account_id = $1 OR heartbeat_at > statement_timestamp() - interval '30 seconds')",
        [sys.executable, "-B", "-S", "tools/alpha.py", "lobby"],
        "Match started with an absent player",
        live="lobby OK",
    )
    probe(
        work,
        "win committed without an award",
        "src/api/game.rs",
        b"super::economy::award(tx, winner, match_id).await?;",
        b"let _ = winner;",
        rules,
        "Wrong balance",
        live=passed,
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--relay",
        action="store_true",
        help="also build and run the offline guest deadline unit test",
    )
    parser.add_argument(
        "--game",
        action="store_true",
        help="also test clock, presence and reward faults using disposable PostgreSQL 16",
    )
    args = parser.parse_args()
    python = [sys.executable, "-I", "-B", "-S"]
    with tempfile.TemporaryDirectory(prefix="kel-probe-") as directory:
        work = Path(directory)
        snapshot(work)
        probe(
            work,
            "match.move.take type",
            "api/game.json",
            b'"take": "number"',
            b'"take": "string"',
            [*python, "sdk/generate.py", "--check"],
            "v1 incompatible: match.move.input.take",
        )
        probe(
            work,
            "README missing /readyz",
            "README.md",
            b"/readyz",
            b"/missing",
            [*python, "tools/docs.py"],
            "Endpoint drift",
        )
        probe(
            work,
            "README stale operation count",
            "README.md",
            b"API includes ",
            b"API includes 0",
            [*python, "tools/docs.py"],
            "README operation count drift",
        )
        probe(
            work,
            "guide missing from index",
            "docs/README.md",
            b"](protocol.md)",
            b"](api.md)",
            [*python, "tools/docs.py"],
            "Unindexed guides: protocol.md",
        )
        if args.relay or args.game:
            offline_cache(work)
        if args.relay:
            probe(
                work,
                "expired sender allowed at deadline",
                "src/rooms.rs",
                b"if deadline > now {",
                b"if deadline >= now {",
                [
                    "cargo",
                    "test",
                    "--locked",
                    "--offline",
                    "--jobs",
                    "2",
                    RELAY,
                    "--",
                    "--exact",
                ],
                "assertion failed: second.rx.is_empty()",
            )
        else:
            print("Relay not run (opt in with --relay)")
        if args.game:
            game_probes(work)
        else:
            print("Game not run (opt in with --game)")


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError):
        sys.exit("Could not prepare or restore the disposable inputs")
