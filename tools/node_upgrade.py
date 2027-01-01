"""Rehearse a single-worker change in a two-process local studio. No live targets."""

from contextlib import contextmanager
from functools import partial
import os
import secrets
import signal
import subprocess
import sys
from unittest.mock import patch

import alpha
import backup
import cluster
import postgres
import recovery
import releases
import upgrade
import verify_backup
from releases import ReleaseError, require


OLD, NEW = "1.0.0", "1.1.0"


def preflight(node, bundle, journal, version=NEW):
    require(journal == upgrade.TARGET, "schema change needs owner review")
    current = releases.status(node)["current"]
    require(
        current == OLD and releases.number(version) > releases.number(current),
        "unexpected release",
    )
    binary = releases.read(bundle / "keldryon", releases.FILES["keldryon"])
    require(
        releases.read(bundle / "manifest", 128) == releases.manifest(version, binary),
        "candidate mismatch",
    )


def select(node, bundle):
    # A switch can commit before the installer reports success. Inspect the
    # verified receipt and the intended bytes again on every restart.
    status = releases.status(node)
    if status["current"] == OLD:
        status = releases.install(node, bundle, NEW)
    require(status == {"current": NEW, "previous": OLD}, "unexpected selection")
    require(
        releases.read(node / "current" / "manifest", 128)
        == releases.read(bundle / "manifest", 128),
        "unexpected build",
    )
    return os.readlink(node / "current")


@contextmanager
def refused(reason):
    try:
        yield
    except ReleaseError as error:
        assert str(error) == reason
    else:
        raise AssertionError("expected refusal")


def scenario(mode, folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "studio")
    run("createdb", "-U", "bootstrap", "--owner", backup.ROLE, "studio")
    key = secrets.token_hex(32)
    game["KELDRYON_ADMIN_TOKEN"] = key
    node = root / "node"
    binary = node / "current" / "keldryon"
    previous = releases.test_bundle(root, alpha.BINARY, OLD)
    candidate = releases.test_bundle(root, alpha.BINARY, NEW)
    (root / "private.pem").unlink()
    releases.init(node, root / "public.pem")
    releases.install(node, previous, OLD)
    upgrade.launch(binary, game, "migrate")
    blue = cluster.worker(game, "blue", "local")
    green = cluster.worker(game, "green", "local")
    faults = mode == "interrupted"
    with alpha.start(green) as (port, peer, register):

        def info(name="blue"):
            rows = peer("admin.nodes", {}, key)["nodes"]
            return next(row for row in rows if row["name"] == name)

        def drain(generation, seconds, status=200):
            args = {"name": "blue", "generation": generation, "seconds": seconds}
            return peer("admin.drain", args, key, status=status)

        with upgrade.ready_game(binary, blue) as (call, _):
            a, b = register(), register()
            left, right = a["token"], b["token"]
            match = recovery.begin(call, left, right)
            initial = info()
            assert initial["active"] == 1
            generation = initial["generation"]
            journal = sql("studio", upgrade.JOURNAL)
            if faults:
                with refused("schema change needs owner review"):
                    preflight(node, candidate, journal + b"\n999")
                with refused("unexpected release"):
                    preflight(node, candidate, journal, OLD)
                assert sql("studio", upgrade.JOURNAL) == journal
                assert info()["drain_until"] is None
            preflight(node, candidate, journal)
            if faults:
                assert drain(generation + 1, 60, 409) == {"error": "conflict"}
                assert info()["drain_until"] is None
            draining = drain(generation, 60)
            deadline = draining["drain_until"]
            assert deadline and draining["active"] == 1 and draining["free"] == 0
            assert drain(generation, 120)["drain_until"] == deadline
            done = recovery.finish(call, left, right, match)
            assert info()["active"] == 0
            recovery.rewards(peer, left, right, done)
            profile = peer(
                "profile.put",
                {"owner_id": b["id"], "version": 0, "data": {"level": 7}},
                right,
            )

        def isolated():
            row = info()
            assert row["drain_until"] == deadline and row["free"] == row["active"] == 0
            return row

        assert not isolated()["alive"]
        store = root / "copies"
        store.mkdir(mode=0o700)
        archive = root / "before.dump"
        backup.dump(run, archive, "studio")
        expected = dict(
            name=b["name"],
            secret=b["secret"],
            profile=profile,
            match_id=done["match_id"],
        )
        verify_backup.verify(archive, store, 7, expected)
        # This committed write is newer than the verified backup. Neither
        # switching nor reverting a binary may restore the database in place.
        updated = peer("profile.put", {**profile, "data": {"level": 8}}, right)
        assert updated["version"] > profile["version"]
        if faults:
            signature = candidate / "manifest.sig"
            valid = signature.read_bytes()
            signature.write_bytes(valid[:-1])
            with refused("invalid signature size"):
                select(node, candidate)
            signature.write_bytes(valid)
            assert releases.status(node)["current"] == OLD
            assert not isolated()["alive"]
            install = releases.install

            def interrupt(*args):
                install(*args)
                raise KeyboardInterrupt

            with patch.object(releases, "install", interrupt):
                try:
                    select(node, candidate)
                except KeyboardInterrupt:
                    pass
                else:
                    raise AssertionError("switch not interrupted")
            committed = os.readlink(node / "current")
            assert releases.slot_version(committed) == NEW
            assert select(node, candidate) == committed
        selected = select(node, candidate)
        assert len(list(node.glob(f"slot-{NEW}-*"))) == 1
        if mode != "healthy":
            failed = subprocess.run(
                [binary],
                env=dict(blue, KELDRYON_PORT=str(port)),
                capture_output=True,
                timeout=10,
            )
            assert failed.returncode and b"bind failed" in failed.stderr
            assert isolated()["generation"] == generation
            assert not isolated()["alive"] and info("green")["free"] == 1
            if mode == "rollback":
                assert releases.rollback(node, OLD) == {
                    "current": OLD,
                    "previous": None,
                }
            else:
                assert select(node, candidate) == selected

        with upgrade.ready_game(binary, blue) as (call, _):
            fresh = isolated()
            assert fresh["alive"] and fresh["generation"] == generation + 1
            assert fresh["node"] != initial["node"]
            assert releases.status(node)["current"] == (
                OLD if mode == "rollback" else NEW
            )

            def resume(profile):
                require(
                    call("profile.get", {"owner_id": b["id"]}, right) == profile,
                    "control read mismatch",
                )
                require(
                    call("match.get", {"match_id": done["match_id"]}, left) == done,
                    "unexpected result",
                )
                require(isolated()["node"] == fresh["node"], "replacement changed")
                return drain(fresh["generation"], 0)

            if faults:
                with refused("control read mismatch"):
                    resume(profile)
                assert drain(generation, 0, 409) == {"error": "conflict"}
                assert isolated()["alive"]
                # Both names are live. While blue is draining the peer alone
                # must get new work, even though blue wins ties by name.
                c, d = register()["token"], register()["token"]
                other = recovery.begin(peer, c, d)
                assert info("green")["active"] == 1 and isolated()["alive"]
                recovery.finish(peer, c, d, other)
            assert resume(updated)["free"] == 1
            assert drain(fresh["generation"], 0)["free"] == 1
            next_match = recovery.begin(call, left, right)
            route = peer("match.route", {"match_id": next_match["match_id"]}, left)
            assert route["owner"] == fresh["node"]
            won = recovery.finish(call, left, right, next_match)
            recovery.rewards(peer, left, right, won, done)
        assert peer("profile.get", {"owner_id": b["id"]}, right) == updated
        assert sql("studio", upgrade.JOURNAL) == journal
    print(
        f"Two-worker {mode} OK: drained finish, checked route, two awards, later save preserved",
        flush=True,
    )


if __name__ == "__main__":
    require(__debug__ and len(sys.argv) == 1, "Usage: python3 -B tools/node_upgrade.py")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    for mode in ("healthy", "interrupted", "rollback"):
        postgres.disposable(partial(scenario, mode))
