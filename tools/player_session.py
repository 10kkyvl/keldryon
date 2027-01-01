"""Drive the five SDK session examples with private pipes and disposable PostgreSQL 16."""

import argparse
from concurrent.futures import ThreadPoolExecutor
from functools import partial
from pathlib import Path
import signal
import subprocess
from tempfile import TemporaryDirectory
from time import monotonic, sleep

import alpha
import examples
import postgres
import projects
import soak
from scenarios.dispatch import start


def expire(sql, actor, operation, send):
    # A save waits before the auth check. A long poll has already authorized its
    # initial read when it reaches notifications. Only the SDK is making RPCs.
    lock = {
        "save": f"PERFORM FROM keldryon.accounts WHERE id={actor} FOR UPDATE;",
        "wait": "LOCK TABLE keldryon.notifications IN ACCESS EXCLUSIVE MODE;",
    }[operation]
    hold = f"""
        DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '5 seconds';
        BEGIN
            {lock}
            PERFORM pg_advisory_xact_lock(384271, 0);
            WHILE NOT EXISTS (
                SELECT FROM pg_locks WHERE NOT granted
                AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'Missing wait'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            UPDATE keldryon.sessions SET expires_at=clock_timestamp()
            WHERE account_id={actor} AND expires_at > clock_timestamp();
            IF NOT FOUND THEN RAISE EXCEPTION 'Missing live session'; END IF;
        END $$;
    """
    with ThreadPoolExecutor(1) as pool:
        held = pool.submit(sql, hold)
        deadline = monotonic() + 5
        while sql("SELECT pg_try_advisory_xact_lock(384271, 0)") == b"t":
            assert not held.done() and monotonic() < deadline, "Missing fixture lock"
            sleep(0.01)
        send(operation)
        held.result(6)


def play(child, expect, port, call, register, sql, admin):
    # The process serves one example at a time. Even a failed replay or a
    # redundant login would increment the request count without changing state.
    def rpc_count():
        return soak.read(port, admin)["rpc"]["count"]

    def send(message):
        child.stdin.write(message.encode("ascii") + b"\n")
        child.stdin.flush()

    # Compile before starting the 60-second turn clock.
    expect("ready", timeout=240)
    account, opponent, other = register(), register(), register()
    key, tokens = start(call, iter((account, opponent)).__next__, "sparks")
    for version, take in enumerate((3, 2, 3, 1)):
        call("match.move", dict(key, version=version, take=take), tokens[version % 2])

    actor = account["id"]
    match = key["match_id"]
    live = f"SELECT count(*) FROM keldryon.sessions WHERE account_id={actor} AND expires_at > clock_timestamp()"
    profile = f"SELECT version,data->>'level' FROM keldryon.player_data WHERE owner_id={actor} AND name=''"
    before = rpc_count()
    send(str(match))
    send(account["token"])
    expect("saved")
    assert rpc_count() == before + 3  # auth.me, profile.put, match.move
    saved = sql(profile)
    assert saved.endswith(b"|1")
    for operation in ("save", "wait"):
        before = rpc_count()
        expire(sql, actor, operation, send)
        if operation == "wait":
            # Wake the outstanding wait with a real event only this player can read.
            assert call("friend.request", {"player_id": actor}, opponent["token"])[
                "changed"
            ]
        expect("signed-out")
        assert rpc_count() == before + (2 if operation == "wait" else 1)
        assert sql(live) == b"0"
        assert sql(profile) == saved
        # The game explicitly supplies the credential only after choosing to sign in.
        before = rpc_count()
        send("resume " + account["secret"])
        expect("restored")
        assert rpc_count() == before + 6  # login, me, profile, match, wallet, inbox
        assert sql(live) == b"1"

    device = call("auth.login", {k: account[k] for k in ("name", "secret")})["token"]
    sessions = call("auth.sessions", {}, device)["sessions"]
    [previous] = [s["id"] for s in sessions if not s["current"]]
    assert call("auth.revoke", {"id": previous}, device)["revoked"]
    before = rpc_count()
    send("read")
    expect("signed-out")
    assert rpc_count() == before + 1
    assert sql(live) == b"1"
    assert call("admin.access", {"id": actor, "disabled": True}, admin) == {
        "disabled": True,
        "revoked": 1,
    }
    before = rpc_count()
    send("resume " + account["secret"])
    expect("denied")
    assert rpc_count() == before + 1
    assert sql(live) == b"0"
    before = rpc_count()
    send(other["token"])
    expect("session=ok")
    assert child.wait(8) == 0 and not child.stdout.read() and not child.stderr.read()
    assert rpc_count() == before + 6  # four reads, logout and denied me
    assert call("auth.logout", {}, opponent["token"])["revoked"]
    assert sql("SELECT count(*) FROM keldryon.sessions") == b"0"
    assert sql(profile) == saved
    assert (
        sql(f"""SELECT count(*), sum(w.coins), sum(w.points), sum(g.quantity)
        FROM keldryon.wallet_ledger w JOIN keldryon.item_grants g USING (match_id,account_id)
        WHERE w.account_id={actor} AND w.match_id={match} AND g.item='victory_pin'""")
        == b"1|10|1|1"
    )
    assert (
        sql(f"SELECT count(*) FROM keldryon.notifications WHERE recipient_id={actor}")
        == b"1"
    )


def example(language, engine, port, call, register, sql, admin):
    with TemporaryDirectory(prefix="keldryon-session-") as work:
        if language == "godot":
            cwd = Path(work)
            script = (alpha.ROOT / "sdk/examples/session.gd").read_text()
            command = examples.stage_godot(cwd, engine, script)
        else:
            directory, template = examples.SDK[language]
            cwd = alpha.ROOT / directory
            command = [arg.format(name="session") for arg in template]
        env = examples.environment(port)
        with (
            ThreadPoolExecutor(1) as pool,
            subprocess.Popen(
                command,
                cwd=cwd,
                env=env,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as child,
        ):

            def expect(marker, timeout=8):
                def receive():
                    line = child.stdout.readline(256)
                    if line.startswith(b"Godot Engine "):
                        assert child.stdout.readline(256) == b"\n"
                        line = child.stdout.readline(256)
                    return line

                line = pool.submit(receive).result(timeout)
                assert line == marker.encode() + b"\n", f"{language} expected {marker}"

            try:
                play(child, expect, port, call, register, sql, admin)
            finally:
                if child.poll() is None:
                    child.kill()
        print(f"{language} session=ok", flush=True)


def verify(languages, engine, folder, root, env):
    _, query, project, _ = projects.provision(folder, root, env)
    game = dict(project("first", projects.A), KELDRYON_METRICS="1")
    sql = partial(query, "first", user=projects.A)
    with alpha.start(game) as (port, call, register):
        for language in languages:
            example(
                language,
                engine,
                port,
                call,
                register,
                sql,
                game["KELDRYON_ADMIN_TOKEN"],
            )


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    clients = (*examples.SDK, "godot")
    parser.add_argument("language", choices=clients, nargs="?")
    parser.add_argument("--engine", default="godot", help="Godot executable")
    args = parser.parse_args()
    postgres.require(__debug__, "Assertions required")
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(
        partial(verify, [args.language] if args.language else clients, args.engine)
    )
