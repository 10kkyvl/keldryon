"""Verify a trusted local game dump, then retain it in a dedicated private directory."""

import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import shutil
import signal
import stat
import subprocess
import sys
import tempfile
import time

import alpha
import backup
import postgres
import recovery
import releases
from releases import require


def inspect_copy(archive, expected, folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "check_copy")
    started = time.monotonic_ns()
    backup.restore(run, archive, "check_copy", "bootstrap")
    duration = (time.monotonic_ns() - started) // 1_000_000
    require(
        sql("check_copy", "SELECT count(*) FROM keldryon.sessions") == b"0",
        "archive contains sessions",
    )
    schema = int(
        sql("check_copy", "SELECT max(version) FROM keldryon.schema_migrations")
    )
    latest = int(
        sql(
            "check_copy",
            """
        SELECT floor(extract(epoch FROM max(created_at))) FROM keldryon.wallet_ledger
    """,
        )
    )
    # Only the temporary server sees the synthetic account credential.
    with alpha.start(game) as (_, call, _):
        user = call("auth.login", {k: expected[k] for k in ("name", "secret")})
        token = user["token"]
        profile = call("profile.get", {"owner_id": user["id"]}, token)
        require(profile == expected["profile"], "unexpected profile")
        items = call("wallet.history", {}, token)["items"]
        require(
            len(items) == 1
            and items[0]["match_id"] == expected["match_id"]
            and items[0]["coins"] == 10
            and items[0]["points"] == 1
            and call("wallet.get", {}, token) == {"coins": 10},
            "unexpected reward",
        )
    return schema, duration, latest


def verify(archive, store, days, expected):
    require(days > 0, "choose a positive retention period")
    require(
        not store.resolve().is_relative_to(backup.ROOT)
        and not archive.resolve().is_relative_to(backup.ROOT)
        and not archive.resolve().is_relative_to(store.resolve()),
        "keep the input and dedicated store separate and outside the checkout",
    )
    info = archive.lstat()
    require(stat.S_ISREG(info.st_mode), "expected a regular archive")
    releases.private(info, 0o600)
    with releases.locked(store) as fd, tempfile.TemporaryDirectory(dir=store) as tmp:
        pending = Path(tmp) / "candidate"
        with archive.open("rb") as src, pending.open("xb") as dst:
            os.fchmod(dst.fileno(), 0o600)
            shutil.copyfileobj(src, dst)
            dst.flush()
            os.fsync(dst.fileno())
        with pending.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()

        def check(folder, root, env):
            nonlocal result
            result = inspect_copy(pending, expected, folder, root, env)

        result = None
        postgres.disposable(check)
        schema, duration, latest = result
        now = int(time.time())
        report = dict(
            sha256=digest,
            schema=schema,
            checked_at=now,
            restore_ms=duration,
            ledger_age_seconds=now - latest,
        )
        require(now >= latest, "check the clock before retrying")
        marker = store / "latest.json"
        if marker.exists():
            last = json.loads(releases.read(marker, 512, 0o600))
            require(
                latest >= last["checked_at"] - last["ledger_age_seconds"],
                "older reward journal, previous selection retained",
            )
        # A reader can always open the referenced bytes, even after an interruption.
        destination = store / f"verified-{digest}.dump"
        manifest = Path(tmp) / "report"
        releases.write(manifest, json.dumps(report).encode() + b"\n", 0o600)
        os.replace(pending, destination)
        os.fsync(fd)
        os.replace(manifest, marker)
        os.fsync(fd)
        cutoff = now - days * 86400
        for path in store.iterdir():
            if path != destination and re.fullmatch(
                r"verified-[0-9a-f]{64}\.dump", path.name
            ):
                info = path.lstat()
                if stat.S_ISREG(info.st_mode) and info.st_mtime < cutoff:
                    path.unlink()
        return report


def test(folder, root, env):
    import errno
    from unittest.mock import patch

    run, sql, game = recovery.cluster(folder, root, env, "original")
    run("createdb", "-U", "bootstrap", "--owner", backup.ROLE, "original")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )
    store = root / "private copies"
    store.mkdir(mode=0o700)
    marker = store / "latest.json"
    first, second = root / "first", root / "second"
    with alpha.start(game) as (_, call, register):
        a, b = register(), register()
        move = recovery.begin(call, a["token"], b["token"])
        done = recovery.finish(call, a["token"], b["token"], move)
        profile = call(
            "profile.put",
            {"owner_id": b["id"], "version": 0, "data": {"level": 7}},
            b["token"],
        )
        expected = dict(
            name=b["name"],
            secret=b["secret"],
            profile=profile,
            match_id=done["match_id"],
        )
        sql(
            "original",
            "UPDATE keldryon.wallet_ledger SET created_at=now()-interval '1 hour'",
        )
        backup.dump(run, first, "original")

        def cli(archive, *, error=None, probe=expected):
            result = subprocess.run(
                [sys.executable, "-B", __file__, archive, store, "--keep-days", "7"],
                input=json.dumps(probe).encode(),
                capture_output=True,
                timeout=60,
                env=dict(os.environ, PGHOST=str(root), PGDATABASE="original"),
            )
            assert result.returncode == int(error is not None)
            for value in (b["secret"], b["token"], b["name"], str(root)):
                assert value.encode() not in result.stdout + result.stderr
            if error:
                assert not result.stdout and result.stderr.startswith(error)
                return
            assert not result.stderr and result.stdout == marker.read_bytes()
            report = json.loads(result.stdout)
            assert report.keys() == {
                "sha256",
                "schema",
                "checked_at",
                "restore_ms",
                "ledger_age_seconds",
            }
            assert report["restore_ms"] > 0
            assert report["sha256"] == hashlib.sha256(archive.read_bytes()).hexdigest()
            saved = store / f"verified-{report['sha256']}.dump"
            releases.private(saved.stat(), 0o600)
            assert saved.read_bytes() == archive.read_bytes()
            return saved, report

        saved, report = cli(first)
        assert report["ledger_age_seconds"] >= 3600
        os.utime(saved, (1, 1))
        before = marker.read_bytes()
        sql("original", "UPDATE keldryon.wallet_ledger SET created_at=now()")
        backup.dump(run, second, "original")
        damaged = root / "damaged"
        releases.write(damaged, second.read_bytes()[:-64], 0o600)
        cli(damaged, error=b"Backup verification incomplete")
        cli(
            second,
            error=b"unexpected reward",
            probe=dict(expected, match_id=done["match_id"] + 1),
        )
        cli(
            second,
            error=b"unexpected profile",
            probe=dict(expected, profile=dict(profile, version=0)),
        )
        assert (
            marker.read_bytes() == before and saved.read_bytes() == first.read_bytes()
        )
        replace = os.replace
        for fault in (KeyboardInterrupt(), OSError(errno.ENOSPC, "no space")):

            def stop(src, dst):
                if dst == marker:
                    raise fault
                replace(src, dst)

            with patch.object(os, "replace", stop):
                try:
                    verify(second, store, 7, expected)
                except (KeyboardInterrupt, OSError) as error:
                    assert error is fault
                else:
                    raise AssertionError("missed publication fault")
            assert (
                marker.read_bytes() == before
                and saved.read_bytes() == first.read_bytes()
            )

        other = store / "unmanaged.dump"
        other.touch()
        os.utime(other, (1, 1))
        current, report = cli(second)
        assert report["ledger_age_seconds"] < 3600 and current != saved
        assert not saved.exists() and other.exists()
        cli(first, error=b"older reward journal")
        assert json.loads(marker.read_bytes()) == report
        assert current.read_bytes() == second.read_bytes()
        assert call("auth.me", {}, b["token"])["id"] == b["id"]
        assert sql("original", "SELECT count(*) FROM keldryon.sessions") == b"2"
        assert (
            sql(
                "original",
                "SELECT count(*) FROM pg_database WHERE datname='check_copy'",
            )
            == b"0"
        )
    print(
        "Backup verification OK: two cycles, corruption, wrong reward, interruption, simulated ENOSPC, retention, older dump refused"
    )


def main():
    require(__debug__, "run without Python optimization")
    parser = releases.Parser(
        description=__doc__,
        epilog="Read synthetic winner JSON on stdin. Use --test for a disposable drill.",
    )
    parser.add_argument("archive", type=Path)
    parser.add_argument("store", type=Path)
    parser.add_argument("--keep-days", type=int, required=True)
    args = parser.parse_args()
    require(not sys.stdin.isatty(), "use private redirected input")
    raw = sys.stdin.buffer.read(65537)
    require(len(raw) <= 65536, "control input too large")
    print(json.dumps(verify(args.archive, args.store, args.keep_days, json.loads(raw))))


if __name__ == "__main__":
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    if sys.argv[1:] == ["--test"]:
        require(__debug__, "run without Python optimization")
        postgres.disposable(test)
        sys.exit(0)
    try:
        main()
    except releases.ReleaseError as error:
        sys.exit(str(error))
    except (
        KeyboardInterrupt,
        AssertionError,
        OSError,
        ValueError,
        TypeError,
        KeyError,
        RecursionError,
        http.client.HTTPException,
        subprocess.SubprocessError,
        backup.UnverifiedRestore,
    ):
        sys.exit(
            "Backup verification incomplete. Inspect latest.json and storage before retrying."
        )
