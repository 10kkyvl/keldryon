"""Local Compose schema backups and a Docker-independent restore drill."""

import os
from pathlib import Path
import re
import signal
import subprocess
import sys
import tempfile

import postgres


ROOT = Path(__file__).resolve().parents[1]
ROLE = "keldryon"
USAGE = """Usage: python3 tools/backup.py dump ARCHIVE
       python3 tools/backup.py restore ARCHIVE NEW_DATABASE
       python3 tools/backup.py --test"""


def database(name):
    if not re.fullmatch("[a-z][a-z0-9_]{0,62}", name):
        raise ValueError("Invalid database name")
    return name


def dump(run, archive, source):
    # Publish only completed dumps, without replacing an earlier backup.
    with tempfile.NamedTemporaryFile(dir=archive.parent) as temp:
        run(
            "pg_dump",
            "-w",
            "-U",
            ROLE,
            "-d",
            database(source),
            "--format=custom",
            "--schema=keldryon",
            "--exclude-table-data=keldryon.sessions",
            "--exclude-table-data=keldryon.spectator_invites",
            "--exclude-table-data=keldryon.match_leases",
            "--exclude-table-data=keldryon.cluster_nodes",
            "--exclude-table-data=keldryon.secret_rotations",
            "--exclude-table-data=keldryon.studio_identity_proofs",
            "--exclude-table-data=keldryon.arena_dispatch",
            "--exclude-table-data=keldryon.request_windows",
            "--exclude-table-data=keldryon.staff",
            "--exclude-table-data=keldryon.parties",
            "--exclude-table-data=keldryon.team_queue",
            "--exclude-table-data=keldryon.party_members",
            "--exclude-table-data=keldryon.party_invites",
            "--exclude-table-data=keldryon.test_identity_proofs",
            stdout=temp,
        )
        os.fsync(temp.fileno())
        os.link(temp.name, archive)


class UnverifiedRestore(RuntimeError):
    """The import command returned success without a visible migration journal."""


def restore(run, archive, target, admin):
    target = database(target)
    postgres.require(archive.is_file(), "Choose an existing archive file")
    with archive.open("rb") as stream:
        # Do not touch the cluster if the archive has no readable catalog.
        run("pg_restore", "--list", stdin=stream)
        stream.seek(0)
        run(
            "createdb",
            "-w",
            "-U",
            admin,
            "--owner",
            ROLE,
            "--template",
            "template0",
            target,
        )
        run(
            "pg_restore",
            "-w",
            "-U",
            ROLE,
            "-d",
            target,
            "--single-transaction",
            "--exit-on-error",
            "--no-owner",
            "--no-privileges",
            stdin=stream,
        )

    # Check the committed state from a different connection. The first migration
    # is common to all versions, including snapshots taken before an upgrade.
    try:
        marker = run(
            "psql",
            "-XqAtw",
            "-U",
            ROLE,
            "-d",
            target,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            "SELECT version FROM keldryon.schema_migrations WHERE version = 1",
            stdout=subprocess.PIPE,
        )
    except subprocess.CalledProcessError as error:
        raise UnverifiedRestore from error
    if marker.strip() != b"1":
        raise UnverifiedRestore


def require_local_compose():
    endpoint = subprocess.check_output(
        ["docker", "context", "inspect", "--format", "{{.Endpoints.docker.Host}}"],
        stderr=subprocess.DEVNULL,
        timeout=10,
    )
    postgres.require(
        endpoint.startswith(b"unix://")
        and os.environ.get("DOCKER_HOST", "unix://").startswith("unix://"),
        "Use a local Docker Unix socket",
    )


def compose(tool, *args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
    return subprocess.run(
        [
            "docker",
            "compose",
            "-f",
            "compose.yaml",
            "exec",
            "-T",
            "--user",
            "postgres",
            "db",
            tool,
            *args,
        ],
        cwd=ROOT,
        stdin=stdin,
        stdout=stdout,
        stderr=subprocess.DEVNULL,
        check=True,
        timeout=600,
    ).stdout


def local_clients(folder, root, env):
    """Run database tools only on the socket from postgres.disposable."""
    env = dict(env, PGHOST=str(root), PGPORT=postgres.PORT)

    def run(tool, *args, stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL):
        if tool == "pg_dump":
            # On Linux pg_dump can reopen stdout in append mode. Its seek back
            # to update the catalog then appends a second catalog after the data.
            # Let it open the private file itself. Compose uses a pipe instead.
            args = (*args, "--file", str(Path(stdout.name).resolve()))
            stdout = subprocess.DEVNULL
        # A catalog can be readable even when pg_restore cannot decompress
        # its data. Report that before creating the temporary database.
        catalog = tool == "pg_restore" and args == ("--list",)
        result = subprocess.run(
            [folder / tool, *args],
            cwd=root,
            env=env,
            stdin=stdin,
            stdout=stdout,
            stderr=subprocess.PIPE if catalog else subprocess.DEVNULL,
            check=True,
            timeout=20,
        )
        if catalog:
            postgres.require(
                b"does not support compression" not in result.stderr,
                "Use pg_restore with archive compression support. "
                "For Compose dumps choose PostgreSQL 16 with zlib in KELDRYON_PG_BIN.",
            )
        return result.stdout

    def sql(name, statement, user=ROLE):
        return run(
            "psql",
            "-XqAtw",
            "-U",
            user,
            "-d",
            name,
            "-v",
            "ON_ERROR_STOP=1",
            "-c",
            statement,
            stdout=subprocess.PIPE,
        ).strip()

    return run, sql


def drill(folder, root, env):
    run, sql = local_clients(folder, root, env)
    sql("postgres", "CREATE ROLE keldryon LOGIN", "bootstrap")
    run("createdb", "-U", "bootstrap", "--owner", ROLE, "original")
    for migration in sorted((ROOT / "migrations").glob("*.sql")):
        sql("original", migration.read_text(encoding="utf-8"))
    sql(
        "original",
        """
        INSERT INTO keldryon.accounts(name) VALUES ('sample');
        INSERT INTO keldryon.player_data(owner_id, name, data)
            VALUES (1, '', '{"level":7}');
        INSERT INTO keldryon.sessions(account_id, token_hash)
            VALUES (1, repeat('a',32)::bytea);
        INSERT INTO keldryon.staff(role,token_hash) VALUES ('support',sha256('s'::bytea));
        INSERT INTO keldryon.identity_links(account_id,provider,subject_hash)
            VALUES (1,'test',sha256('i'::bytea));
        INSERT INTO keldryon.test_identity_proofs(proof_hash,subject_hash)
            VALUES (sha256('x'::bytea),sha256('y'::bytea));
        INSERT INTO keldryon.object_receipts(owner_id,request_id,request_hash,versions)
            VALUES (1,repeat('c',32),sha256('r'::bytea),ARRAY[1]);
        INSERT INTO keldryon.secret_rotations(account_id,session_id,secret_hash)
            SELECT account_id,id,sha256('u'::bytea) FROM keldryon.sessions;
        INSERT INTO keldryon.studio_identity_proofs(proof_hash,subject_hash,account_id)
            VALUES (sha256('a'::bytea),sha256('b'::bytea),1);
        INSERT INTO keldryon.cluster_nodes(name,region,slots,node,expires_at)
            VALUES ('a','east',2,repeat('b',32),statement_timestamp()+interval '3 seconds');
        INSERT INTO keldryon.accounts(name) VALUES ('second'), ('spectator');
        INSERT INTO keldryon.matches(first_id,second_id,turn_seconds,first_ready,second_ready,winner_id,remaining,deadline)
            VALUES (1,2,60,true,true,1,0,NULL);
        INSERT INTO keldryon.match_rules(match_id,ruleset) VALUES(1,'arena');
        INSERT INTO keldryon.arena_dispatch(match_id,server,key_hash) VALUES (1,'worker',sha256('worker'::bytea));
        INSERT INTO keldryon.arena_results VALUES (1,1,10,1000);
        INSERT INTO keldryon.sessions(account_id,token_hash) VALUES (3,sha256('viewer'::bytea));
        INSERT INTO keldryon.spectator_invites(match_id,account_id,session_id)
            SELECT 1,account_id,id FROM keldryon.sessions WHERE account_id=3;
        INSERT INTO keldryon.incidents(operation_id,action,role,created_at,outcome)
            VALUES (gen_random_uuid(),'admin.drain','owner',1,'attempt');
        SELECT keldryon.take_request(1,240);
        INSERT INTO keldryon.parties(leader_id,capacity) VALUES (1,2);
        INSERT INTO keldryon.party_members(party_id,account_id) VALUES (1,1)
    """,
    )
    snapshot = """
        SELECT a.name, version, data FROM keldryon.accounts a
        JOIN keldryon.player_data d ON d.owner_id = a.id
    """
    journal = "SELECT * FROM keldryon.schema_migrations ORDER BY version"
    archive = root / "test backup.dump"
    dump(run, archive, "original")
    postgres.require(archive.stat().st_mode & 0o077 == 0, "Insecure archive mode")
    sql("original", "DELETE FROM keldryon.player_data")
    try:
        dump(run, archive, "original")
    except FileExistsError:
        pass
    else:
        raise SystemExit("Backup overwrote a file")
    restore(run, archive, "recovered", "bootstrap")

    def skipped_import(tool, *args, **kwargs):
        if tool == "pg_restore" and "-d" in args:
            return
        return run(tool, *args, **kwargs)

    try:
        restore(skipped_import, archive, "missing", "bootstrap")
    except UnverifiedRestore:
        postgres.require(sql("missing", postgres.EMPTY) == b"t", "Unexpected schema")
    else:
        raise SystemExit("Accepted a missing import")
    try:
        restore(run, archive, "recovered", "bootstrap")
    except subprocess.CalledProcessError as error:
        postgres.require(Path(error.cmd[0]).name == "createdb", "Wrong restore error")
    else:
        raise SystemExit("Restore reused an existing database")
    for table in (
        "cluster_nodes",
        "secret_rotations",
        "studio_identity_proofs",
        "arena_dispatch",
        "request_windows",
        "spectator_invites",
        "incidents",
        "match_rules",
        "arena_results",
        "staff",
        "test_identity_proofs",
        "parties",
        "party_members",
        "identity_links",
        "object_receipts",
    ):
        count = f"SELECT count(*) FROM keldryon.{table}"
        expected = (
            b"1"
            if table
            in (
                "identity_links",
                "object_receipts",
                "match_rules",
                "arena_results",
                "incidents",
            )
            else b"0"
        )
        postgres.require(
            sql("original", count) == b"1" and sql("recovered", count) == expected,
            "Unexpected restore of " + table,
        )
    postgres.require(
        not sql("original", snapshot)
        and sql("recovered", snapshot) == b'sample|1|{"level":7}'
        and sql("recovered", journal) == sql("original", journal)
        and sql("original", "SELECT count(*) FROM keldryon.sessions") == b"2"
        and sql("recovered", "SELECT count(*) FROM keldryon.sessions") == b"0"
        and sql("recovered", "SELECT nextval('keldryon.data_versions')") == b"2",
        "Restored state mismatch",
    )


def main(args):
    if args == ["--test"]:
        postgres.disposable(drill)
        print(
            "Restore drill OK: profile, journal, sequence, sessions, overwrite guards"
        )
        return
    if not (
        len(args) == 2 and args[0] == "dump" or len(args) == 3 and args[0] == "restore"
    ):
        raise SystemExit(USAGE)
    require_local_compose()
    archive = Path(args[1])
    postgres.require(not archive.is_symlink(), "Choose a regular archive path")
    archive = archive.resolve(strict=False)
    postgres.require(
        not archive.is_relative_to(ROOT), "Keep backups outside the project"
    )
    if args[0] == "dump":
        dump(compose, archive, os.environ.get("APP_DB") or ROLE)
        print("Backup complete")
    else:
        restore(compose, archive, args[2], "postgres")
        print("Restored into new database. Verify before switching APP_DB.")


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        main(sys.argv[1:])
    except FileExistsError:
        sys.exit("Archive exists. Choose a new path.")
    except KeyboardInterrupt:
        sys.exit("Interrupted. Check the target before retrying.")
    except UnverifiedRestore:
        sys.exit("Could not verify restored migrations. Keep the current database.")
    except subprocess.CalledProcessError as error:
        if "createdb" in error.cmd:
            sys.exit("Unable to create database. Choose a fresh name and check access.")
        if "pg_restore" in error.cmd:
            sys.exit(
                "Restore failed. Check the archive and inspect the target before retrying."
            )
        sys.exit(
            "Database command failed. Check the Docker project, tools and permissions."
        )
    except (OSError, ValueError, subprocess.SubprocessError):
        sys.exit("Backup command failed. Check paths, database, Docker and tools.")
