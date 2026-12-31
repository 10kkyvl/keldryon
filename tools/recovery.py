"""Move a live synthetic game between independent disposable clusters."""

from pathlib import Path
import secrets
import signal
import subprocess
import sys
import tempfile

import alpha
import backup
import postgres


def cluster(folder, root, env, name):
    run, sql = backup.local_clients(folder, root, env)
    version = sql("postgres", "SHOW server_version_num", "bootstrap")
    postgres.require(int(version) // 10000 == 16, "Use PostgreSQL 16 for this drill")
    sql("postgres", "CREATE ROLE keldryon LOGIN", "bootstrap")
    game = dict(
        env,
        KELDRYON_HOST="127.0.0.1",
        KELDRYON_PORT="0",
        KELDRYON_DATABASE_URL=(
            f"host={root} port={postgres.PORT} dbname={name} user={backup.ROLE}"
        ),
    )
    return run, sql, game


def begin(call, a, b):
    rule = {"region": "local", "turn_seconds": 300}
    assert call("queue.join", rule, a)["state"] == "queued"
    key = {"match_id": call("queue.join", rule, b)["match_id"]}
    for token in (a, b):
        call("match.ready", {**key, "accept": True}, token)
    move = call("match.move", {**key, "version": 0, "take": 3}, a)
    assert move["state"] == "playing" and move["version"] == 1
    return move


def finish(call, a, b, move):
    key = {"match_id": move["match_id"]}
    for version, take in enumerate((2, 3, 2, 1, 1), 1):
        args = {**key, "version": version, "take": take}
        done = call("match.move", args, b if version % 2 else a)
    assert done["state"] == "finished" and done["winner_id"] == move["second_id"]
    assert call("match.move", args, b, status=409) == {"error": "conflict"}
    return done


def rewards(call, a, b, *matches):
    assert call("wallet.get", {}, a) == {"coins": 0}
    assert call("wallet.get", {}, b) == {"coins": 10 * len(matches)}
    assert call("leaderboard.me", {}, b) == {"rank": 1, "score": len(matches)}
    items = call("wallet.history", {}, b)["items"]
    assert [item["match_id"] for item in items] == [m["match_id"] for m in matches]
    return items


def check_records(call, a, b, profile, private):
    owner = {"owner_id": profile["owner_id"]}
    key = {**owner, "name": private["name"]}
    assert call("profile.get", owner, a) == profile
    assert call("object.get", key, a) == private
    call("profile.get", owner, b, status=403)
    call("object.get", key, b, status=404)
    assert call("object.list", owner, b) == {"items": [], "next": None}
    call("object.put", private, b, status=403)


def seed(call, register):
    players = register(), register()
    a, b = (p["token"] for p in players)
    owner = {"owner_id": players[0]["id"], "version": 0}
    profile = call("profile.put", {**owner, "data": {"level": 7}}, a)
    private = call("object.put", {**owner, "name": "save", "data": [1, 2]}, a)
    assert profile["data"] == {"level": 7} and profile["version"] > 0
    assert private["data"] == [1, 2] and not private["public_read"]
    done = finish(call, a, b, begin(call, a, b))
    history = rewards(call, a, b, done)
    playing = begin(call, a, b)
    return players, profile, private, done, history, playing


def sign_in(call, player):
    assert call("auth.me", {}, player["token"], status=401) == {"error": "unauthorized"}
    login = call("auth.login", {"name": player["name"], "secret": player["secret"]})
    assert login["id"] == player["id"] and login["name"] == player["name"]
    return login["token"]


def check_snapshot(call, a, b, snapshot):
    _, profile, private, done, history, playing = snapshot
    check_records(call, a, b, profile, private)
    assert call("match.get", {"match_id": done["match_id"]}, b) == done
    assert rewards(call, a, b, done) == history
    key = {"match_id": playing["match_id"]}
    assert call("match.current", {}, b)["match_id"] == key["match_id"]
    assert call("match.get", key, a) == playing
    return call("match.route", key, b)


def verify(call, snapshot):
    players, profile, private, done, history, playing = snapshot
    a, b = (sign_in(call, p) for p in players)
    route = check_snapshot(call, a, b, snapshot)
    assert route["epoch"] == 0 and route["owner"] is None
    updated = call("object.put", {**private, "data": [3]}, a)
    assert updated["version"] > private["version"] and updated["data"] == [3]
    call("object.put", private, a, status=409)
    check_records(call, a, b, profile, updated)
    other = finish(call, a, b, playing)
    assert call("match.route", {"match_id": other["match_id"]}, b)["epoch"] > 0
    assert rewards(call, a, b, other, done)[1:] == history


def catalog_size(run, data):
    # Ask the installed reader where the catalog ends. Compression and the
    # number of schema objects can change how much table data follows it.
    low, high = 0, len(data)
    with tempfile.TemporaryFile() as stream:
        while high - low > 1:
            mid = (low + high) // 2
            stream.seek(0)
            stream.write(data[:mid])
            stream.truncate()
            stream.seek(0)
            try:
                run("pg_restore", "--list", stdin=stream)
            except subprocess.CalledProcessError as error:
                if error.returncode != 1:
                    raise
                low = mid
            else:
                high = mid
    return high


def reject_damage(run, sql, damaged, target):
    try:
        backup.restore(run, damaged, target, "bootstrap")
    except backup.UnverifiedRestore:
        print(f"{target}: import returned success but journal verification failed")
    except subprocess.CalledProcessError as error:
        assert Path(error.cmd[0]).name == "pg_restore" and "--list" not in error.cmd
    else:
        raise AssertionError(f"Truncated archive committed: {target}")
    assert sql(target, postgres.EMPTY) == b"t"


def check_truncation(run, sql, archive):
    # Only the small synthetic fixture is read into memory. Never modify the dump.
    data = archive.read_bytes()
    start = catalog_size(run, data)
    middle = (start + len(data)) // 2
    assert 0 < start < middle < len(data) - 64
    print(f"Recovery fixture: catalog={start} data={len(data) - start}", flush=True)
    for target, end in (("mid_data", middle), ("short_tail", len(data) - 64)):
        with tempfile.NamedTemporaryFile(dir=archive.parent) as stream:
            stream.write(data[:end])
            stream.flush()
            damaged = Path(stream.name)
            assert damaged.stat().st_size == end
            reject_damage(run, sql, damaged, target)


def drill(archive):
    admin = secrets.token_hex(32)
    snapshot = None

    def source(folder, root, env):
        nonlocal snapshot
        run, sql, game = cluster(folder, root, env, "original")
        run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "original")
        game["KELDRYON_ADMIN_TOKEN"] = admin
        subprocess.run(
            [alpha.BINARY, "migrate"],
            env=game,
            capture_output=True,
            check=True,
            timeout=20,
        )
        with alpha.start(game) as (_, call, register):
            snapshot = seed(call, register)
            assert (
                sql(
                    "original",
                    "SELECT EXISTS (SELECT FROM keldryon.match_leases WHERE owner IS NOT NULL)",
                )
                == b"t"
            )
            backup.dump(run, archive, "original")
            assert archive.stat().st_mode & 0o077 == 0
            check_truncation(run, sql, archive)
            a, b = (p["token"] for p in snapshot[0])
            assert check_snapshot(call, a, b, snapshot)["epoch"] > 0
            assert call("admin.overview", {}, admin)["sessions"] == 2

    def destination(folder, root, env):
        run, sql, game = cluster(folder, root, env, "recovered")
        backup.restore(run, archive, "recovered", "bootstrap")
        assert sql("recovered", "SELECT count(*) FROM keldryon.sessions") == b"0"
        assert sql("recovered", "SELECT count(*) FROM keldryon.match_leases") == b"0"
        with alpha.start(game) as (_, call, _):
            assert call("admin.overview", {}, admin, status=403) == {
                "error": "admin_disabled"
            }
            verify(call, snapshot)

    postgres.disposable(source)
    print("Damaged import rolled back, source verified and removed", flush=True)
    postgres.disposable(destination)


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    postgres.require(len(sys.argv) == 1, "Usage: python3 tools/recovery.py")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        with tempfile.TemporaryDirectory(
            prefix="keldryon-transfer-", dir="/tmp"
        ) as name:
            drill(Path(name) / "transfer.dump")
        print(
            "Fresh cluster OK: new sessions, private records, resumed match, two rewards, admin disabled"
        )
    except KeyboardInterrupt:
        sys.exit("Recovery drill interrupted")
    except subprocess.CalledProcessError as error:
        sys.exit(f"{Path(error.cmd[0]).name} failed in recovery drill")
    except (OSError, subprocess.TimeoutExpired):
        sys.exit("Recovery drill failed. Check the local build and PostgreSQL tools.")
