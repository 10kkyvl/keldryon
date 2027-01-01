"""Exercise the compiled API in a disposable two-process environment."""

from concurrent.futures import ThreadPoolExecutor
from contextlib import contextmanager
import http.client
import importlib
import json
import os
from pathlib import Path
import secrets
import shutil
import signal
import subprocess
import sys
import postgres
from contracts import OPS, matches
from scenarios import boundary, journey

ROOT = Path(__file__).resolve().parents[1]
BINARY = (
    Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "debug" / "keldryon"
).resolve()
MODULES = [
    "auth",
    "data",
    "economy",
    "game",
    "lobby",
    "social",
    "admin",
    "party",
    "extensions",
    "stream",
]
COVERED = set()


def request(port, op, body, token=None, *, status=200):
    client = http.client.HTTPConnection("127.0.0.1", port, timeout=6)
    headers = {"Content-Type": "application/json"}
    if token is not None:
        headers["Authorization"] = "Bearer " + token
    try:
        client.request(
            "POST",
            "/v1/rpc/" + op,
            json.dumps(body, ensure_ascii=False).encode(),
            headers,
        )
        res = client.getresponse()
        result = json.loads(res.read())
        if res.status not in (status if isinstance(status, tuple) else (status,)):
            raise AssertionError(f"{op} expected {status}, received {res.status}")
        assert res.getheader("Cache-Control") == "no-store"
        if res.status == 200:
            assert op in OPS, f"Undocumented operation {op}"
            for obj, side in ((body, "input"), (result, "output")):
                assert matches(obj, OPS[op][side]), f"Schema mismatch for {op} {side}"
            COVERED.add(op)
        else:
            assert matches(result, {"error": "string"}), f"Error envelope for {op}"
        return result
    finally:
        client.close()


@contextmanager
def start(env, *, binary=None):
    with (
        subprocess.Popen(
            [BINARY if binary is None else binary],
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        ) as game,
        ThreadPoolExecutor(1) as pool,
    ):
        try:
            line = pool.submit(game.stdout.readline).result(8)
            if not line:
                raise AssertionError("Persistent API startup failed")
            port = json.loads(line)["port"]

            def call(op, body, token=None, *, status=200):
                return request(port, op, body, token, status=status)

            def register():
                return call("auth.register", {"name": "test_" + secrets.token_hex(8)})

            yield port, call, register
            game.terminate()
            assert game.wait(6) == 0
            assert (
                game.stdout.read() == b'{"event":"stopped"}\n'
                and not game.stderr.read()
            )
        finally:
            if game.poll() is None:
                game.kill()
                game.wait(5)


def suite(folder, root, env):
    def sql(statement, *, database="alpha", user="migrator"):
        result = subprocess.run(
            [
                folder / "psql",
                "-XqAtw",
                "-h",
                root,
                "-p",
                postgres.PORT,
                "-d",
                database,
                "-U",
                user,
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                statement,
            ],
            env=env,
            cwd=root,
            capture_output=True,
            timeout=14,
        )
        if result.returncode:
            raise AssertionError("Synthetic SQL assertion failed")
        return result.stdout.decode().strip()

    for statement in (
        "CREATE ROLE migrator LOGIN",
        "CREATE DATABASE alpha OWNER migrator TEMPLATE template0",
    ):
        sql(statement, database="postgres", user="bootstrap")
    game_env = dict(
        env,
        KELDRYON_HOST="127.0.0.1",
        KELDRYON_PORT="0",
        KELDRYON_DATABASE_URL=f"host={root} port={postgres.PORT} dbname=alpha user=migrator",
        KELDRYON_ADMIN_TOKEN=secrets.token_hex(32),
    )

    def migrate():
        r = subprocess.run(
            [BINARY, "migrate"], env=game_env, timeout=20, capture_output=True
        )
        if r.returncode or r.stdout.strip() != b'{"event":"migrated"}':
            raise AssertionError("Migration failed")

    def reject_start(env):
        r = subprocess.run([BINARY], env=env, timeout=20, capture_output=True)
        assert (
            r.returncode and not r.stdout and json.loads(r.stderr)["event"] == "error"
        )
        assert not any(
            env[k].encode() in r.stderr
            for k in ("KELDRYON_DATABASE_URL", "KELDRYON_ADMIN_TOKEN")
        )

    reject_start(game_env)
    migrate()
    reject_start(dict(game_env, KELDRYON_ADMIN_TOKEN="invalid-key"))
    sql("INSERT INTO keldryon.schema_migrations(version) VALUES(999)")
    reject_start(game_env)
    sql("DELETE FROM keldryon.schema_migrations WHERE version=999")
    if len(sys.argv) == 1 or "budget" in sys.argv[1:]:
        # Run before any matches exist, with a separate login rate window.
        from scenarios import budget

        with start(game_env) as (_, call, register):
            budget.run(call, register, game_env["KELDRYON_ADMIN_TOKEN"], sql)
            print("budget OK", flush=True)
    if len(sys.argv) == 1 or "dispatch" in sys.argv[1:]:
        from scenarios import dispatch

        pending = dispatch.before_restart(game_env, sql, start)
        active_id = pending[2][0]["match_id"]
        reject_start(game_env)
        sql(f"UPDATE keldryon.match_rules SET revision=2 WHERE match_id={active_id}")
        migrate()
        with start(game_env) as (_, call, _):
            dispatch.after_restart(call, game_env["KELDRYON_ADMIN_TOKEN"], pending)
    batch = extension = accounts = None
    with start(game_env) as (port, call, register):
        for name in sys.argv[1:] or MODULES:
            if name == "extensions":
                from scenarios import extensions

                extension = extensions.before_restart(sql, call, register)
                continue
            if name in ("budget", "dispatch"):
                continue
            if name == "sdk":
                node = shutil.which("node")
                if not node:
                    raise SystemExit("Node.js is required for the SDK check")
                subprocess.run(
                    [node, "sdk/smoke.mjs", str(port)],
                    env=env,
                    input=game_env["KELDRYON_ADMIN_TOKEN"].encode("ascii"),
                    cwd=ROOT,
                    check=True,
                    timeout=30,
                )
                for script in ("objects", "installed", "slots", "inbox", "rotation"):
                    subprocess.run(
                        [node, f"sdk/{script}.mjs", str(port)],
                        env=env,
                        cwd=ROOT,
                        check=True,
                        timeout=30,
                    )
                with start(game_env) as (peer, _, _):
                    subprocess.run(
                        [node, "sdk/routing.mjs", str(port), str(peer)],
                        env=env,
                        cwd=ROOT,
                        check=True,
                        timeout=18,
                    )
                print("Base SDK and routed moves OK")
                continue
            if name not in MODULES:
                raise SystemExit("Unknown scenario")
            scenario = importlib.import_module("scenarios." + name)
            if name == "stream":
                scenario.run(call, register, sql)
            elif name in ("admin", "party"):
                scenario.run(call, register, game_env["KELDRYON_ADMIN_TOKEN"], sql)
            else:
                scenario.run(call, register)
            if name == "auth":
                scenario.check_identity(sql, call, register)
                with start(game_env) as (_, account_call, account_register):
                    accounts = scenario.check_accounts(
                        sql,
                        account_call,
                        account_register,
                        game_env["KELDRYON_ADMIN_TOKEN"],
                    )
            if name == "data":
                batch = scenario.before_restart(sql, port, call, register)
            if name == "economy":
                scenario.check_awards(sql, call, register)
            if name == "social":
                scenario.check_disabled_target(sql, call, register)
                scenario.run_moderation(
                    call, register, game_env["KELDRYON_ADMIN_TOKEN"], sql
                )
            if name in ("game", "lobby"):
                scenario.check_expiry(sql, call, register)
            print(name, "OK", flush=True)
        a = register()
        key = {"owner_id": a["id"]}
        saved = call(
            "profile.put", {**key, "version": 0, "data": {"level": 7}}, a["token"]
        )
        assert saved["version"] > 0 and saved["data"] == {"level": 7}
        b = register()
        playing = journey.begin(call, a, b)
        if len(sys.argv) == 1:
            boundary.run(port, game_env["KELDRYON_ADMIN_TOKEN"], call, register)
            print("Console assets, RPC boundaries and shared auth rate limit OK")
    migrate()
    no_admin = game_env.copy()
    admin = no_admin.pop("KELDRYON_ADMIN_TOKEN")
    with start(no_admin) as (port, call, register):
        assert call("admin.overview", {}, admin, status=403) == {
            "error": "admin_disabled"
        }
        if accounts is not None:
            from scenarios import auth

            auth.check_accounts_after_restart(sql, call, accounts, admin)
        if extension is not None:
            extensions.after_restart(call, extension)
            print("Rules, inventory and restart OK")
        if batch is not None:
            from scenarios import data

            data.after_restart(sql, call, batch)
        new = call("auth.login", {"name": a["name"], "secret": a["secret"]})
        assert call("profile.get", key, new["token"]) == saved
        journey.resume(call, new, b, playing)
        print(
            "Restored group, lobby and active match with admin disabled, one reward OK"
        )
        call("profile.get", key, register()["token"], status=403)
        sql(
            f"UPDATE keldryon.sessions SET expires_at=clock_timestamp() WHERE account_id={a['id']}"
        )
        call("profile.get", key, new["token"], status=401)
        if len(sys.argv) == 1:
            boundary.outage(port, sql, call, b["token"])
            print("Database outage, liveness, readiness and reconnection OK")
    if len(sys.argv) == 1:
        import team_game
        import tournaments

        team_game.smoke(game_env, start)
        tournaments.smoke(game_env, start)
        worker = dict(
            game_env,
            KELDRYON_NODE_NAME="standby",
            KELDRYON_NODE_REGION="test",
            KELDRYON_NODE_SLOTS="1",
        )
        with start(worker) as (_, call, _):
            (row,) = call("admin.nodes", {}, admin)["nodes"]
            assert row["name"] == "standby" and row["free"] == 1
            for seconds, free in [(5, 0), (0, 1)]:
                change = dict(
                    name=row["name"], generation=row["generation"], seconds=seconds
                )
                assert call("admin.drain", change, admin)["free"] == free
        dispatch.studio_to_arena(worker, start)
        assert not OPS.keys() - COVERED, (
            f"Missing scenarios {sorted(OPS.keys() - COVERED)}"
        )
        print(len(COVERED), "RPC contracts checked on live responses")
    if "sdk" in sys.argv[1:]:
        from scenarios import dispatch

        worker = dict(
            game_env,
            KELDRYON_NODE_NAME="rotating",
            KELDRYON_NODE_REGION="test",
            KELDRYON_NODE_SLOTS="1",
        )
        with start(worker) as (left, call, register):
            key, tokens = dispatch.start(call, register, "sparks")
            with start(worker) as (right, _, _):
                subprocess.run(
                    [node, "sdk/routing.mjs", str(left), str(right), "replacement"],
                    env=env,
                    cwd=ROOT,
                    input=json.dumps(dict(key, token=tokens[0])).encode(),
                    check=True,
                    timeout=12,
                )
        print("SDK OK")
    print("Migration replay, restart, ownership and expiry OK")


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(suite)
