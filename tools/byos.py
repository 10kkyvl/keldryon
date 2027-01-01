"""Authorize a single offline release request on a studio-owned Unix host."""

from contextlib import closing, contextmanager
import hashlib
import json
import os
from pathlib import Path
import re
import secrets
import sqlite3
import stat
import subprocess
import sys
import time

import releases
from releases import ReleaseError, require


MAX_INPUT = 4096


@contextmanager
def control(workspace, create=False):
    # Hold the outer lock across authorization, the release switch and its audit.
    with releases.locked(workspace) as fd:
        path = workspace / "control.sqlite3"
        if create:
            releases.write(path, b"", 0o600)
        for suffix in ("", "-journal", "-wal", "-shm"):
            try:
                info = path.with_name(path.name + suffix).lstat()
            except FileNotFoundError:
                if suffix:
                    continue
                raise
            require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "unsafe state")
            releases.private(info, 0o600)
        with closing(
            sqlite3.connect(path.absolute().as_uri() + "?mode=rw", uri=True)
        ) as db:
            db.execute("PRAGMA synchronous=EXTRA")
            db.execute("PRAGMA trusted_schema=OFF")
            yield db
        if create:
            os.fsync(fd)


def audit(db, outcome, op=None, version=None, request=None):
    db.execute(
        "INSERT INTO audit VALUES (?, ?, ?, ?, ?)",
        (int(time.time()), outcome, op, version, request),
    )


def enroll(workspace, public_key):
    releases.user()
    workspace.mkdir(mode=0o700)
    with control(workspace, create=True) as db:
        releases.init(workspace / "node", public_key)
        (workspace / "bundles").mkdir(mode=0o700)
        token = secrets.token_hex(32).encode("ascii")
        with db:
            db.executescript("""
                CREATE TABLE access (id INTEGER PRIMARY KEY CHECK (id=1), digest BLOB);
                CREATE TABLE audit (ts INTEGER, outcome TEXT, op TEXT, version TEXT, request BLOB);
                CREATE UNIQUE INDEX consumed ON audit(request) WHERE outcome='accepted';
            """)
            db.execute(
                "INSERT INTO access VALUES (1, ?)", (hashlib.sha256(token).digest(),)
            )
            audit(db, "enrolled")
        releases.write(workspace / "access.token", token + b"\n")
    return {"enrolled": True}


def revoke(workspace):
    with control(workspace) as db:
        with db:
            db.execute("UPDATE access SET digest=NULL WHERE id=1")
            audit(db, "revoked")
        # Invalidate all copies before removing the local handoff file.
        (workspace / "access.token").unlink(missing_ok=True)
    return {"revoked": True}


def compare(workspace, current, previous=None):
    """Compare the panel's last view after revocation, without dispatching a request."""
    releases.number(current)
    if previous is not None:
        releases.number(previous)
    with control(workspace) as db:
        require(
            db.execute("SELECT digest FROM access WHERE id=1").fetchone() == (None,),
            "revoke control access first",
        )
        actual = releases.status(workspace / "node")
        expected = {"current": current, "previous": previous}
        return {"differences": [k for k in expected if expected[k] != actual[k]]}


def unique_fields(pairs):
    fields = dict(pairs)
    require(len(fields) == len(pairs), "duplicate field")
    return fields


def parse(body):
    data = json.loads(body.decode("utf-8"), object_pairs_hook=unique_fields)
    require(isinstance(data, dict), "expected object")
    op = data.get("op")
    require(op in ("status", "install", "rollback"), "invalid operation")
    fields = {"op", "request_id"}
    version = data.get("version")
    if op != "status":
        fields.add("version")
        releases.number(version)
    require(data.keys() == fields, "invalid fields")
    key = data["request_id"]
    require(
        isinstance(key, str) and re.fullmatch(r"[A-Za-z0-9_-]{1,64}", key), "invalid ID"
    )
    return op, version, hashlib.sha256(key.encode("ascii")).digest()


def authorize(db, raw):
    token, delimiter, body = raw.partition(b"\n")
    row = db.execute("SELECT digest FROM access WHERE id=1").fetchone()
    if not (
        row
        and isinstance(row[0], bytes)
        and delimiter
        and re.fullmatch(rb"[0-9a-f]{64}", token)
        and secrets.compare_digest(row[0], hashlib.sha256(token).digest())
    ):
        with db:
            audit(db, "unauthorized")
        raise ReleaseError("access denied")
    try:
        require(len(raw) <= MAX_INPUT, "input too long")
        command = parse(body)
    except (ValueError, RecursionError, ReleaseError):
        with db:
            audit(db, "invalid")
        raise ReleaseError("invalid request") from None

    # Persist consumption before any side effect, including a probe.
    try:
        with db:
            audit(db, "accepted", *command)
    except sqlite3.IntegrityError:
        with db:
            audit(db, "replay", *command)
        raise ReleaseError("request already consumed") from None
    return command


def execute(workspace, op, version):
    node = workspace / "node"
    if op == "status":
        return releases.status(node)
    if op == "rollback":
        return releases.rollback(node, version)
    require(op == "install", "invalid operation")
    bundles = workspace / "bundles"
    bundle = bundles / version
    for folder in (bundles, bundle):
        info = folder.lstat()
        require(stat.S_ISDIR(info.st_mode), "invalid bundle directory")
        releases.private(info, 0o700)
    return releases.install(node, bundle, version)


def request(workspace, raw):
    with control(workspace) as db:
        command = authorize(db, raw)
        try:
            result = execute(workspace, *command[:2])
        except (ReleaseError, OSError):
            with db:
                audit(db, "failed", *command)
            raise
        with db:
            audit(db, "completed", *command)
        return result


def main():
    if sys.argv[1:] == ["--test"]:
        test()
        return
    if sys.argv[1:] == ["--offline-test"]:
        import postgres
        import signal

        require(__debug__, "run tests without Python optimization")
        signal.signal(signal.SIGTERM, signal.default_int_handler)
        postgres.disposable(offline_test)
        return
    parser = releases.Parser(
        description=__doc__,
        epilog="Use --test for release control or --offline-test with disposable PostgreSQL 16.",
    )
    commands = parser.add_subparsers(required=True)
    for fn, help_text in [
        (enroll, "create a fresh workspace and private access.token"),
        (request, "read token line and JSON object from stdin, then EOF"),
        (revoke, "disable all token copies as the workspace owner"),
        (compare, "compare expected labels after revocation, without applying changes"),
    ]:
        command = commands.add_parser(fn.__name__, help=help_text)
        command.add_argument("workspace", type=Path)
        command.set_defaults(fn=fn)
        if fn is enroll:
            command.add_argument("public_key", type=Path)
        if fn is compare:
            command.add_argument("current")
            command.add_argument("--previous")
    args = vars(parser.parse_args())
    releases.user()
    fn = args.pop("fn")
    if fn is request:
        require(not sys.stdin.isatty(), "use private redirected input")
        args["raw"] = sys.stdin.buffer.read(MAX_INPUT + 1)
    print(json.dumps(fn(**args)))


def cli(*args, raw=b"", fail=False):
    result = subprocess.run(
        [sys.executable, "-B", __file__, *args],
        input=raw,
        capture_output=True,
        timeout=60,
    )
    assert result.returncode == int(fail)
    if fail:
        assert result.stderr and not result.stdout
        return result.stderr
    assert not result.stderr
    return json.loads(result.stdout)


def offline_test(folder, root, env):
    import alpha
    import backup
    import recovery
    import upgrade

    old, new = "1.0.0", "1.1.0"
    workspace = root / "studio"
    node = workspace / "node"
    binary = node / "current" / "keldryon"
    first = releases.test_bundle(root, alpha.BINARY, old)
    second = releases.test_bundle(root, alpha.BINARY, new)
    (root / "private.pem").unlink()
    enroll(workspace, root / "public.pem")
    first.rename(workspace / "bundles" / old)
    token = releases.read(workspace / "access.token", 65, 0o400)
    install = (
        token
        + json.dumps(dict(op="install", version=old, request_id="initial")).encode()
    )
    assert cli("request", workspace, raw=install) == {"current": old, "previous": None}
    assert cli("compare", workspace, old, fail=True) == b"revoke control access first\n"
    assert cli("revoke", workspace) == {"revoked": True}

    run, sql, game = recovery.cluster(folder, root, env, "original")
    run("createdb", "-U", "bootstrap", "--owner", backup.ROLE, "original")
    upgrade.launch(binary, game, "migrate")
    with upgrade.ready_game(binary, game) as (call, register):
        snapshot = recovery.seed(call, register)
    # The owner alone selects the next signed build and restarts the game.
    assert releases.install(node, second, new) == {"current": new, "previous": old}
    archive = root / "game.dump"
    with upgrade.ready_game(binary, game) as (call, _):
        a, b = (p["token"] for p in snapshot[0])
        recovery.check_snapshot(call, a, b, snapshot)
        backup.dump(run, archive, "original")
    backup.restore(run, archive, "restored", "bootstrap")
    assert sql("restored", "SELECT count(*) FROM keldryon.sessions") == b"0"
    game["KELDRYON_DATABASE_URL"] = game["KELDRYON_DATABASE_URL"].replace(
        "dbname=original", "dbname=restored"
    )
    with upgrade.ready_game(binary, game) as (call, _):
        recovery.verify(call, snapshot)
        assert cli("compare", workspace, old) == {
            "differences": ["current", "previous"]
        }
        assert cli("compare", workspace, new, "--previous", old) == {"differences": []}
        # A fresh request ID and a valid rollback target isolate revocation.
        stale = (
            token
            + json.dumps(dict(op="rollback", version=old, request_id="queued")).encode()
        )
        assert cli("request", workspace, raw=stale, fail=True) == b"access denied\n"
        assert releases.status(node) == {"current": new, "previous": old}
        with control(workspace) as db:
            assert db.execute(
                "SELECT outcome FROM audit ORDER BY rowid"
            ).fetchall() == [
                ("enrolled",),
                ("accepted",),
                ("completed",),
                ("revoked",),
                ("unauthorized",),
            ]
        rewards = "SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger"
        assert sql("original", rewards) == b"1|10|1"
        assert sql("restored", rewards) == b"2|20|2"
    print(
        "Offline operation OK: two restarts, owner update, restore, two rewards, differences only, stale rollback refused"
    )


def test():
    import tempfile
    from unittest.mock import patch

    require(__debug__, "run tests without Python optimization")
    releases.user()
    binary = Path(os.getenv("CARGO_TARGET_DIR", "target")) / "debug" / "keldryon"
    with tempfile.TemporaryDirectory(prefix="offline control ") as temporary:
        directory = Path(temporary)
        workspace = directory / "studio"
        key = directory / "public.pem"
        token_file = workspace / "access.token"
        old, new = "1.0.0", "1.1.0"
        first = releases.test_bundle(directory, binary, old)
        second = releases.test_bundle(directory, binary, new)

        assert cli("enroll", workspace, key) == {"enrolled": True}
        token = releases.read(token_file, 65, 0o400)
        cli("enroll", workspace, key, fail=True)
        assert token_file.read_bytes() == token

        def body(op, identifier, version=None):
            data = {"op": op, "request_id": identifier}
            if version:
                data["version"] = version
            return token + json.dumps(data).encode()

        def rejected(raw):
            try:
                request(workspace, raw)
            except (ReleaseError, OSError):
                return
            raise AssertionError("request unexpectedly succeeded")

        status = body("status", "inspection")
        wrong = secrets.token_hex(32).encode()
        assert (
            cli("request", workspace, raw=wrong + status[64:], fail=True)
            == b"access denied\n"
        )
        for bad in (
            b'{"op":"shell","request_id":"x","command":"synthetic"}',
            b'{"op":"status","request_id":"x","path":"outside"}',
            b'{"op":"status","op":"install","version":"1.0.0","request_id":"x"}',
            b'{"op":"status","request_id":[]}',
            b'{"op":"revoke","request_id":"x"}',
            b'{"op":"install","request_id":"x"}',
            b'{"op":"install","request_id":"x","version":"../1.0.0"}',
            b'{"op":"status","request_id":"x","version":null}',
            b"{}{}",
            b"\xff",
            b"[" * 2000,
            token,
        ):
            rejected(token + bad)
        cli("request", workspace, raw=status + b" " * MAX_INPUT, fail=True)
        with patch.object(os, "geteuid", return_value=0):
            rejected(status)
        with releases.locked(workspace):
            cli("request", workspace, raw=status, fail=True)
        db_path = workspace / "control.sqlite3"
        for path, mode in [(workspace, 0o700), (db_path, 0o600)]:
            path.chmod(mode | 0o020)
            rejected(status)
            path.chmod(mode)
        assert cli("request", workspace, raw=status) == {
            "current": None,
            "previous": None,
        }
        rejected(status)
        rejected(body("install", "inspection", old))

        bundles = workspace / "bundles"
        (bundles / old).symlink_to(first)
        rejected(body("install", "link", old))
        (bundles / old).unlink()
        first.rename(bundles / old)
        second.rename(bundles / new)
        install = body("install", "first", old)
        assert cli("request", workspace, raw=install) == {
            "current": old,
            "previous": None,
        }
        rejected(install)
        artifact = bundles / new / "keldryon"
        artifact.write_bytes(b"altered")
        attempt = body("install", "tamper", new)
        rejected(attempt)
        artifact.write_bytes(binary.read_bytes())
        rejected(attempt)
        assert request(workspace, body("status", "checked"))["current"] == old

        upgrade = body("install", "upgrade", new)
        original = releases.install

        def interrupt(*args):
            original(*args)
            raise KeyboardInterrupt

        with patch.object(releases, "install", interrupt):
            try:
                request(workspace, upgrade)
            except KeyboardInterrupt:
                pass
            else:
                raise AssertionError("missing interruption")
        assert (
            cli("request", workspace, raw=upgrade, fail=True)
            == b"request already consumed\n"
        )
        assert request(workspace, body("status", "recover")) == {
            "current": new,
            "previous": old,
        }
        rollback = body("rollback", "back", old)
        assert cli("request", workspace, raw=rollback) == {
            "current": old,
            "previous": None,
        }
        rejected(rollback)
        assert cli("revoke", workspace) == {"revoked": True}
        assert not token_file.exists()
        cli("enroll", workspace, key, fail=True)
        assert (
            cli("request", workspace, raw=body("status", "exit"), fail=True)
            == b"access denied\n"
        )
        with control(workspace) as db:
            assert db.execute("SELECT digest FROM access").fetchone() == (None,)
            events = db.execute("SELECT * FROM audit ORDER BY rowid").fetchall()
            outcomes = [row[1] for row in events]
            assert outcomes[:2] == ["enrolled", "unauthorized"]
            assert outcomes[-2:] == ["revoked", "unauthorized"]
            assert outcomes.count("failed") == 2 and outcomes.count("replay") == 6
            assert outcomes.count("accepted") == outcomes.count("completed") + 3
            assert "invalid" in outcomes and "synthetic" not in str(events)
        data = db_path.read_bytes()
        assert token.strip() not in data and wrong not in data
        releases.probe(workspace / "node" / "current" / "keldryon")
    print(
        "Offline access, denial audit, replay, interrupted switch, rollback and self-hosting OK"
    )


if __name__ == "__main__":
    try:
        main()
    except ReleaseError as error:
        sys.exit(str(error))
    except (OSError, sqlite3.Error):
        sys.exit(
            "local file or control state error, verify permissions and release status"
        )
