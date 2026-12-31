"""Rehearse a signed Alpha to 0.4.0 upgrade and rollback with local builds."""

import argparse
from contextlib import closing, contextmanager
import filecmp
from functools import partial
import http.client
import json
import os
from pathlib import Path
import signal
import sqlite3
import stat
import subprocess
import sys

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


TARGET = journal(18)


def check_build(path, label):
    try:
        info = path.lstat()
    except OSError:
        raise ReleaseError(f"Missing or unreadable {label} build") from None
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


def drill(previous, old, folder, root, env):
    source = journal({"0.1.0": 8, "0.2.0": 10, "0.3.0": 15}[old])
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
    if old != "0.3.0":
        assert sql("broken", no_new_tables) == b"t"
    assert (
        sql(
            "broken",
            """
        SELECT to_regclass('keldryon.cluster_nodes') IS NULL
           AND to_regclass('keldryon.secret_rotations') IS NULL
           AND to_regclass('keldryon.rule_defaults') IS NULL
           AND to_regclass('keldryon.arena_dispatch') IS NULL
    """,
        )
        == b"t"
    )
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

    switch(workspace, "rollback", old)
    byos.revoke(workspace)
    launch(binary, candidate, reject=True)
    with ready_game(binary, rollback) as (call, _):
        verify_rollback(call, snapshot)
    rewards = "SELECT count(*) FROM keldryon.wallet_ledger"
    assert sql("candidate", JOURNAL) == TARGET and sql("candidate", rewards) == b"2"
    for name in ("original", "fallback"):
        assert sql(name, JOURNAL) == source and sql(name, rewards) == b"1"


def main():
    require(__debug__, "Run without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("previous", type=Path)
    parser.add_argument(
        "--from-version", choices=("0.1.0", "0.2.0", "0.3.0"), default="0.1.0"
    )
    args = parser.parse_args()
    old, previous = args.from_version, args.previous
    releases.user()
    check_build(previous, old)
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
