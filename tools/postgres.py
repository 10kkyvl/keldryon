"""Exercise transactional migrations on two disposable PostgreSQL databases."""

import os
from pathlib import Path
import shutil
import signal
import subprocess
import sys
import tempfile
import time


MIGRATION = Path(__file__).resolve().parents[1] / "migrations" / "0001_schema.sql"
CLUSTER = """
    SELECT current_setting('data_directory')
    WHERE current_setting('listen_addresses') = '' AND inet_server_addr() IS NULL
"""
EMPTY = "SELECT to_regnamespace('keldryon') IS NULL"
STAMP = "SELECT version, tableoid, applied_at FROM keldryon.schema_migrations"
PORT = "5432"  # Identifies the socket inside a unique directory. TCP is disabled.


def require(condition, message):
    if not condition:
        raise SystemExit(message)


def binaries():
    configured = os.environ.get("KELDRYON_PG_BIN")
    initdb = shutil.which("initdb") if configured is None else None
    hint = "Set KELDRYON_PG_BIN to a complete PostgreSQL bin directory"
    require(configured or initdb, hint)
    folder = Path(configured).resolve() if configured else Path(initdb).resolve().parent
    for name in ("initdb", "postgres", "pg_ctl", "psql"):
        tool = folder / name
        require(tool.is_file() and os.access(tool, os.X_OK), hint)
    return folder


def exercise(folder, root, env, server, scenario=None):
    def sql(database, *statements, admin=False, probe=False, interrupt=False):
        args = [
            folder / "psql",
            "-XqAtw",
            f"--host={root}",
            f"--port={PORT}",
            f"--dbname={database}",
            "--username=bootstrap" if admin else "--username=migrator",
            "--set=ON_ERROR_STOP=1",
            "--set=VERBOSITY=sqlstate",
        ]
        if not admin:
            args.append("--single-transaction")
        for statement in statements:
            # One SQL command per argument bypasses psql script directives.
            args.extend(("-c", "/* SQL */\n" + statement))
        if interrupt:
            args.extend(("-c", "SELECT pg_terminate_backend(pg_backend_pid())"))
        result = subprocess.run(
            args,
            env=env,
            cwd=root,
            stdin=subprocess.DEVNULL,
            capture_output=True,
            timeout=15,
        )
        if probe and result.returncode:
            return None
        if interrupt:
            require(
                result.returncode != 0 and b"57P01" in result.stderr,
                "Expected server termination of the migration session",
            )
        else:
            require(result.returncode == 0, "PostgreSQL statement failed")
        return result.stdout.strip()

    deadline = time.monotonic() + 15
    while True:
        require(server.poll() is None, "PostgreSQL startup failed")
        actual = sql("postgres", CLUSTER, admin=True, probe=True)
        if actual is not None:
            require(actual == os.fsencode(root / "data"), "Unexpected cluster")
            break
        require(time.monotonic() < deadline, "PostgreSQL startup timed out")
        time.sleep(0.05)

    if scenario is not None:
        scenario(folder, root, env)
        return
    migration = MIGRATION.read_text(encoding="utf-8")
    sql("postgres", "CREATE ROLE migrator LOGIN", admin=True)
    for database in ("clean", "interrupted"):
        sql(
            "postgres",
            f"CREATE DATABASE {database} OWNER migrator TEMPLATE template0",
            admin=True,
        )
        require(sql(database, EMPTY) == b"t", "Expected an empty database")
        if database == "interrupted":
            before = sql(database, migration, STAMP, interrupt=True)
            require(before.startswith(b"1|"), "Interruption did not reach the DDL")
            require(sql(database, EMPTY) == b"t", "Interrupted migration persisted")
        sql(database, migration)
        stamp = sql(database, STAMP)
        require(stamp.startswith(b"1|") and b"\n" not in stamp, "Invalid version")
        sql(database, migration)
        require(sql(database, STAMP) == stamp, "Replay changed schema history")


def check(folder, root, scenario=None):
    # Allowlist the environment so client defaults cannot redirect connections.
    env = {
        "HOME": str(root),
        "PATH": os.defpath,
        "LC_ALL": "C",
        "PGPASSFILE": str(root / "unused"),
        "PGCONNECT_TIMEOUT": "3",
    }
    options = dict(
        cwd=root,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.DEVNULL,
        stderr=subprocess.DEVNULL,
    )
    data = root / "data"
    subprocess.run(
        [
            folder / "initdb",
            "-D",
            data,
            "-U",
            "bootstrap",
            "--no-locale",
            "--encoding=UTF8",
            "--auth-local=trust",
            "--auth-host=reject",
        ],
        **options,
        check=True,
        timeout=45,
    )
    # Keep the postmaster as a direct child even during startup and failed stops.
    server = subprocess.Popen(
        [
            folder / "postgres",
            "-D",
            data,
            "-k",
            root,
            "-p",
            PORT,
            "-c",
            "listen_addresses=",
            "-c",
            "unix_socket_permissions=0700",
            "-c",
            "statement_timeout=10000",
        ],
        **options,
        start_new_session=True,
    )
    try:
        exercise(folder, root, env, server, scenario)
    finally:
        try:
            if server.poll() is None:
                subprocess.run(
                    [folder / "pg_ctl", "-D", data, "-mfast", "-w", "-t10", "stop"],
                    **options,
                    check=True,
                    timeout=15,
                )
            require(server.wait(5) == 0, "PostgreSQL exited unexpectedly")
        finally:
            if server.poll() is None:
                server.send_signal(signal.SIGQUIT)
                try:
                    server.wait(5)
                except subprocess.TimeoutExpired:
                    server.kill()
                    server.wait(5)


def disposable(scenario=None):
    require(os.geteuid() != 0, "Run the PostgreSQL check as a non-root user")
    folder = binaries()
    # A short, private socket path also avoids inheriting a custom TMPDIR.
    with tempfile.TemporaryDirectory(prefix="keldryon-pg-", dir="/tmp") as name:
        root = Path(name).resolve()
        check(folder, root, scenario)
    require(not root.exists(), "Temporary cluster was not removed")


def main():
    require(len(sys.argv) == 1, "Usage: python3 tools/postgres.py")
    disposable()
    print(
        "PostgreSQL OK: 2 clean databases, interruption, rollback, replay and cleanup"
    )


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        main()
    except KeyboardInterrupt:
        sys.exit("PostgreSQL check interrupted")
    except subprocess.TimeoutExpired:
        sys.exit("PostgreSQL command timed out")
    except subprocess.CalledProcessError as error:
        sys.exit(f"{Path(error.cmd[0]).name} failed")
    except (OSError, UnicodeError):
        sys.exit("PostgreSQL check failed during local file or process handling")
