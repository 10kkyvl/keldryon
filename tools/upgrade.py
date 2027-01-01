"""Rehearse a signed Alpha to 0.4.0 upgrade and rollback with local builds."""

import argparse
from contextlib import closing, contextmanager
import filecmp
from functools import partial
import hashlib
import http.client
import json
import os
from pathlib import Path
import signal
import sqlite3
import stat
import subprocess
import sys
import tempfile
import tarfile
import tomllib

import alpha
import backup
import byos
import postgres
import recovery
import releases
from releases import ReleaseError, require


NEW = "0.4.0"
JOURNAL = "SELECT version FROM keldryon.schema_migrations ORDER BY version"


def journal(size):
    return b"\n".join(str(i).encode() for i in range(1, size + 1))


TARGET = journal(25)
# Last public source snapshot with all five clients, before the local schema changes.
BASE = "8acfe5ec51d78aba2a6c333a782016e9f169abe8"


def check_build(path, label):
    try:
        info = path.lstat()
    except OSError:
        raise ReleaseError(f"Upgrade unverified. Missing or unreadable {label} build") from None
    require(
        stat.S_ISREG(info.st_mode)
        and info.st_uid == os.geteuid()
        and not info.st_mode & 0o022
        and os.access(path, os.X_OK)
        and 0 < info.st_size <= releases.FILES["keldryon"],
        f"Expected a private, trusted {label} executable",
    )


def stage(root, previous, old):
    workspace = root / "studio"
    first = releases.test_bundle(root, previous, old)
    second = releases.test_bundle(root, alpha.BINARY, NEW)
    require(
        not filecmp.cmp(first / "keldryon", second / "keldryon", shallow=False),
        "Expected two different builds",
    )
    (root / "private.pem").unlink()
    byos.enroll(workspace, root / "public.pem")
    for bundle in (first, second):
        bundle.rename(workspace / "bundles" / bundle.name)
    return workspace


def switch(workspace, op, version, previous=None):
    token = releases.read(workspace / "access.token", 65, 0o400)
    command = {
        "op": op,
        "version": version,
        "request_id": f"{op}-{version.replace('.', '-')}",
    }
    result = byos.request(workspace, token + json.dumps(command).encode())
    assert result == {"current": version, "previous": previous}
    assert releases.status(workspace / "node") == result


def launch(binary, game, *args, reject=False):
    result = subprocess.run(
        [binary, *args],
        env=game,
        stdin=subprocess.DEVNULL,
        capture_output=True,
        timeout=20,
    )
    if reject:
        require(
            result.returncode == 1
            and not result.stdout
            and json.loads(result.stderr)
            == {
                "event": "error",
                "reason": "database unavailable or incompatible schema, check configuration and migrations",
            },
            "Expected an incompatible schema refusal",
        )
    else:
        require(
            result.returncode == 0
            and result.stdout == b'{"event":"migrated"}\n'
            and not result.stderr,
            "Migration failed",
        )


@contextmanager
def ready_game(binary, game):
    # Release probes run without a database. Verify the selected pair as well.
    with alpha.start(game, binary=binary) as (port, call, register):
        with closing(
            http.client.HTTPConnection(releases.HOST, port, timeout=3)
        ) as client:
            client.request("GET", "/readyz")
            reply = client.getresponse()
            require(reply.status == 200 and reply.read(4) == b"ok\n", "Game not ready")
        yield call, register


def verify_rollback(call, snapshot):
    players, profile, private, done, history, playing = snapshot
    a, b = (recovery.sign_in(call, p) for p in players)
    recovery.check_records(call, a, b, profile, private)
    assert recovery.rewards(call, a, b, done) == history
    for match in (done, playing):
        assert call("match.get", {"match_id": match["match_id"]}, a) == match
    for token in (a, b):
        assert call("auth.logout", {}, token) == {"revoked": True}


def isolated_install(root, binary, label):
    # Two unpublished builds can share a version. Never pass them to the
    # installer as a fake pair of different release versions.
    root.mkdir(mode=0o700)
    bundle = releases.test_bundle(root, binary, label)
    (root / "private.pem").unlink()
    workspace = root / "studio"
    byos.enroll(workspace, root / "public.pem")
    bundle.rename(workspace / "bundles" / label)
    return workspace


def drill(previous, old, folder, root, env, *, clients=None):
    source = journal({"0.1.0": 8, "0.2.0": 10, "0.3.0": 15, "0.4.0": 18}[old])
    if clients:
        workspace = isolated_install(root / "before", previous, old)
    else:
        workspace = stage(root, previous, old)
    binary = workspace / "node" / "current" / "keldryon"
    run, sql = backup.local_clients(folder, root, env)
    version = sql("postgres", "SHOW server_version_num", "bootstrap")
    require(int(version) // 10000 == 16, "Use PostgreSQL 16 for this drill")
    sql("postgres", "CREATE ROLE keldryon LOGIN", "bootstrap")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "original")

    def game(name):
        return dict(
            env,
            **releases.PROBE_ENV,
            KELDRYON_DATABASE_URL=(
                f"host={root} port={postgres.PORT} dbname={name} user={backup.ROLE}"
            ),
        )

    switch(workspace, "install", old)
    launch(binary, game("original"), "migrate")
    require(sql("original", JOURNAL) == source, f"Expected the {old} schema")
    with ready_game(binary, game("original")) as (call, register):
        snapshot = recovery.seed(call, register)
    archive = root / "before.dump"
    backup.dump(run, archive, "original")
    releases.private(archive.stat(), 0o600)
    assert sql("original", "SELECT count(*) FROM keldryon.sessions") == b"2"

    def restore(name):
        backup.restore(run, archive, name, "bootstrap")
        assert sql(name, JOURNAL) == source
        assert sql(name, "SELECT count(*) FROM keldryon.sessions") == b"0"
        return game(name)

    rollback = restore("fallback")
    with ready_game(binary, rollback) as (call, _):
        verify_rollback(call, snapshot)
    assert sql("fallback", "SELECT count(*) FROM keldryon.sessions") == b"0"

    if clients:
        fallback, old_binary = workspace, binary
        workspace = isolated_install(root / "after", alpha.BINARY, NEW)
        switch(workspace, "install", NEW)
        binary = workspace / "node" / "current" / "keldryon"
    else:
        switch(workspace, "install", NEW, old)
    candidate = restore("candidate")
    launch(binary, candidate, reject=True)
    assert sql("candidate", JOURNAL) == source

    # Force the final journal check to fail after the embedded DDL runs.
    broken = restore("broken")
    sql("broken", "INSERT INTO keldryon.schema_migrations(version) VALUES (999)")
    launch(binary, broken, "migrate", reject=True)
    assert sql("broken", JOURNAL) == source + b"\n999"
    no_new_tables = """
        SELECT to_regclass('keldryon.staff') IS NULL
           AND to_regclass('keldryon.item_grants') IS NULL
           AND to_regclass('keldryon.party_members') IS NULL
    """
    if old in ("0.1.0", "0.2.0"):
        assert sql("broken", no_new_tables) == b"t"
    unchanged = [
        "match_snapshots",
        "match_commands",
        "request_windows",
        "arena_snapshots",
        "team_games",
        "match_finishes",
        "incidents",
    ]
    if old != "0.4.0":
        unchanged.extend(
            ["cluster_nodes", "secret_rotations", "rule_defaults", "arena_dispatch"]
        )
    for table in unchanged:
        assert sql("broken", f"SELECT to_regclass('keldryon.{table}') IS NULL") == b"t"
    if old == "0.1.0":
        assert (
            sql(
                "broken",
                "SELECT to_regclass('keldryon.match_leases') IS NULL AND to_regclass('keldryon.budget_policy') IS NULL",
            )
            == b"t"
        )

    launch(binary, candidate, "migrate")
    require(sql("candidate", JOURNAL) == TARGET, "Expected the 0.4.0 schema")
    assert (
        sql(
            "candidate",
            "SELECT count(*) FROM keldryon.match_rules WHERE ruleset='sparks' AND revision=1",
        )
        == b"2"
    )
    grants = "SELECT count(*) FROM keldryon.item_grants"
    assert sql("candidate", grants) == b"1"
    with ready_game(binary, candidate) as (call, _):
        recovery.verify(call, snapshot)
    assert sql("candidate", grants) == b"1"

    if clients:
        with alpha.start(candidate, binary=binary) as (port, _, _):
            clients(port)
        assert (
            sql(
                "candidate",
                "SELECT count(*) FROM keldryon.player_data WHERE name='' AND data->>'level'='1'",
            )
            == b"5"
        )
        assert (
            sql(
                "fallback",
                "SELECT count(*) FROM keldryon.player_data WHERE name='' AND data->>'level'='1'",
            )
            == b"0"
        )
        byos.revoke(workspace)
        workspace, binary = fallback, old_binary
    else:
        switch(workspace, "rollback", old)
    byos.revoke(workspace)
    launch(binary, candidate, reject=True)
    with ready_game(binary, rollback) as (call, _):
        verify_rollback(call, snapshot)
    rewards = "SELECT count(*) FROM keldryon.wallet_ledger"
    assert sql("candidate", JOURNAL) == TARGET and sql("candidate", rewards) == b"2"
    for name in ("original", "fallback"):
        assert sql(name, JOURNAL) == source and sql(name, rewards) == b"1"


def candidate(engine):
    check_build(alpha.BINARY, NEW)
    with tempfile.TemporaryDirectory(prefix="previous game ") as tmp:
        source = Path(tmp)
        archive = source / "before.tar"
        subprocess.run(
            ["git", "archive", "--output", archive, BASE],
            cwd=alpha.ROOT,
            check=True,
            timeout=30,
        )
        with tarfile.open(archive) as previous:
            previous.extractall(source, filter="data")
        old = tomllib.loads((source / "Cargo.toml").read_text())["package"]["version"]
        require(old == "0.4.0", "Check the pinned source version")
        env = {k: v for k, v in os.environ.items() if not k.startswith("KELDRYON_")}
        env["CARGO_TARGET_DIR"] = str(source / "target")
        subprocess.run(
            ["cargo", "build", "--locked"], cwd=source, env=env, check=True, timeout=360
        )
        previous = source / "target/debug/keldryon"
        check_build(previous, old)
        require(
            not filecmp.cmp(previous, alpha.BINARY, shallow=False), "Identical builds"
        )
        clients = ["ts", "go", "rust", "lua", "godot"]

        def test(port):
            subprocess.run(
                [
                    sys.executable,
                    "-B",
                    "-c",
                    "import sys, examples; [examples.example(lang,'sdk',int(sys.argv[1]),sys.argv[2]) for lang in sys.argv[3:]]",
                    str(port),
                    engine,
                    *clients,
                ],
                cwd=source / "tools",
                env=env,
                timeout=450,
                check=True,
            )

        postgres.disposable(partial(drill, previous, old, clients=test))

        def digest(path):
            return hashlib.sha256(path.read_bytes()).hexdigest()

        return {
            "status": "verified",
            "source_commit": BASE,
            "source_archive_sha256": digest(archive),
            "previous": {"version": old, "schema": 18, "sha256": digest(previous)},
            "candidate": {
                "version": NEW,
                "schema": int(TARGET.splitlines()[-1]),
                "sha256": digest(alpha.BINARY),
            },
            "previous_clients": clients,
            "published_release": False,
            "rollback": "previous binary with its pre-migration backup, retain later writes separately",
        }


def main():
    require(__debug__, "Run without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path, nargs="?")
    parser.add_argument("--candidate", action="store_true")
    parser.add_argument("--engine")
    parser.add_argument("--report", type=Path)
    parser.add_argument(
        "--from-version", choices=("0.1.0", "0.2.0", "0.3.0"), default="0.1.0"
    )
    args = parser.parse_args()
    old, previous = args.from_version, args.previous
    releases.user()
    if args.candidate:
        if previous or not args.engine or not args.report:
            parser.error(
                "--candidate needs --engine and a new --report file, without a binary"
            )
        with args.report.open("x") as report:
            try:
                evidence = candidate(args.engine)
            except BaseException:
                json.dump({"status": "unverified", "source_commit": BASE}, report)
                raise
            json.dump(evidence, report, indent=2)
        print("Previous clients, migration and rollback verified")
        return
    if not previous or args.engine or args.report:
        parser.error(
            "Upgrade unverified. Provide a trusted previous binary or use --candidate"
        )
    check_build(previous, old)
    require(
        not filecmp.cmp(previous, alpha.BINARY, shallow=False),
        "Upgrade unverified. Identical binaries",
    )
    check_build(alpha.BINARY, NEW)
    postgres.disposable(partial(drill, previous, old))
    print(
        f"Signed {old} -> {NEW} -> {old} OK, failed migration rolled back, later writes isolated"
    )


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        main()
    except KeyboardInterrupt:
        sys.exit("Upgrade drill interrupted")
    except ReleaseError as error:
        sys.exit(str(error))
    except subprocess.TimeoutExpired:
        sys.exit("Upgrade drill timed out")
    except (OSError, sqlite3.Error, subprocess.SubprocessError):
        sys.exit(
            "Upgrade drill failed. Check local builds, permissions and PostgreSQL tools."
        )
    except (AssertionError, ValueError, KeyError, http.client.HTTPException):
        sys.exit("Upgrade drill failed a schema, game or rollback check")
