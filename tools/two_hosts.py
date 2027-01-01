"""Run two synthetic ownership faults on an explicitly selected second SSH host."""

import argparse
from contextlib import contextmanager, ExitStack
from functools import partial
import json
from pathlib import Path
import re
import select
import shlex
import socket
import subprocess
from time import monotonic, sleep

import alpha
import arena_rejoin as race
import pg_link
import postgres
import projects
from scenarios.dispatch import start

# Fail closed when the second machine or its private forwarding is unavailable.
# The remote helper controls only its child. Closing stdin also stops that child.
WORKER = """
import json, os, resource, select, signal, subprocess, sys
def limits():
    resource.setrlimit(resource.RLIMIT_AS, (256 << 20, 256 << 20))
    resource.setrlimit(resource.RLIMIT_CPU, (20, 20))
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    os.nice(10)
with subprocess.Popen(['./game'], env=json.loads(sys.stdin.readline()),
        stdin=subprocess.DEVNULL, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, preexec_fn=limits) as game:
    try:
        print(json.loads(game.stdout.readline(256))['port'], flush=True)
        while select.select([sys.stdin], [], [], 30)[0]:
            action = sys.stdin.readline().strip()
            if action not in ('stop', 'resume'):
                break
            game.send_signal(signal.SIGSTOP if action == 'stop' else signal.SIGCONT)
            if action == 'stop':
                os.waitpid(game.pid, os.WUNTRACED)
            print(action, flush=True)
    finally:
        game.send_signal(signal.SIGCONT)
        game.terminate()
        try:
            game.wait(5)
        except subprocess.TimeoutExpired:
            game.kill()
            game.wait()
    print('closed', flush=True)
"""

LIMIT = 5.0


def receive(session):
    if not select.select([session.stdout], [], [], 12)[0]:
        raise TimeoutError("Remote fixture did not answer")
    return session.stdout.readline(64).strip()


def exchange(session, line):
    session.stdin.write(line + "\n")
    session.stdin.flush()
    return receive(session)


@contextmanager
def ssh_host(alias, binary):
    if not re.fullmatch(r"[a-zA-Z0-9][a-zA-Z0-9._-]{0,100}", alias):
        raise ValueError("Use an SSH config alias")
    base = [
        "ssh",
        "-T",
        "-oBatchMode=yes",
        "-oStrictHostKeyChecking=yes",
        "-oConnectTimeout=7",
        "-oExitOnForwardFailure=yes",
        "-oLogLevel=ERROR",
        "-oForwardAgent=no",
        "-oForwardX11=no",
        "-S",
        "none",
    ]

    def command(script, data=None):
        reply = subprocess.run(
            [*base, alias, script], input=data or b"", capture_output=True, timeout=45
        )
        if reply.returncode:
            raise RuntimeError("SSH fixture command failed")
        return reply.stdout.decode().strip()

    dest = command("umask 077; mktemp -d /tmp/keldryon.XXXXXXXXXXXX")
    if not re.fullmatch(r"/tmp/keldryon\.[a-zA-Z0-9]{12}", dest):
        raise RuntimeError("Unexpected fixture path")
    name = f".s.PGSQL.{postgres.PORT}"
    try:
        command(
            f"cd {dest} && umask 077 && cat > game && chmod 700 game",
            binary.read_bytes(),
        )
        yield base, alias, dest, name
    finally:
        command(f"cd {dest} && rm -f game {name} && cd / && rmdir {dest}")


@contextmanager
def remote_node(host, directory, game, root):
    base, alias, dest, name = host
    dsn = game["KELDRYON_DATABASE_URL"].replace(f"host={root} ", f"host={dest} ")
    assert dsn.startswith(f"host={dest} ")
    # No host environment, admin key or private credentials from the checkout.
    config = dict(
        KELDRYON_DATABASE_URL=dsn, KELDRYON_PORT="0", KELDRYON_ARENA_RESUME="1"
    )
    args = [
        *base,
        "-R",
        f"{dest}/{name}:{directory / name}",
        alias,
        f"cd {dest} && exec timeout -k 6 120 python3 -c {shlex.quote(WORKER)}",
    ]
    with subprocess.Popen(
        args,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
    ) as session:
        try:
            remote = int(exchange(session, json.dumps(config)))
            assert 1 <= remote <= 65535
            with socket.socket() as sock:
                sock.bind(("127.0.0.1", 0))
                port = sock.getsockname()[1]
            forward = [*base, "-N", "-L", f"127.0.0.1:{port}:127.0.0.1:{remote}", alias]
            with subprocess.Popen(
                forward, stdin=subprocess.DEVNULL, stderr=subprocess.DEVNULL
            ) as bridge:
                try:
                    until = monotonic() + 10
                    while True:
                        assert bridge.poll() is None and monotonic() < until, (
                            "Forwarding failed"
                        )
                        with socket.socket() as test:
                            if not test.connect_ex(("127.0.0.1", port)):
                                break
                        sleep(0.05)
                    yield partial(alpha.request, port), partial(exchange, session)
                finally:
                    bridge.terminate()
                    bridge.wait(5)
            assert exchange(session, "close") == "closed"
            assert session.wait(8) == 0
        finally:
            if session.poll() is None:
                session.stdin.close()
                try:
                    session.wait(8)
                except subprocess.TimeoutExpired:
                    session.kill()


def experiment(owner, signal, peer, register, link, sql, cut_database):
    # Create the pair locally, let the initial lease expire and claim it remotely.
    key, (a, b) = start(peer, register, "sparks")

    def read():
        return peer("match.route", key, b)

    end = monotonic() + LIMIT
    while read()["owner"] is not None:
        assert monotonic() < end
        sleep(0.05)
    before = monotonic()
    saved = owner("match.move", dict(key, version=0, take=3), a)
    latency = monotonic() - before
    assert saved["version"] == 1 and saved["remaining"] == 9
    prior = read()
    assert prior["owner"] and prior["node"] != prior["owner"]
    write = dict(key, version=1, take=2)
    before = monotonic()
    if cut_database:
        link.fault = "before_update"
        assert owner("match.move", write, b, status=503) == {"error": "unavailable"}
        assert link.offline.is_set() and link.cut_at
        before = link.cut_at
    else:
        assert signal("stop") == "stop"
    try:
        assert peer("match.get", key, a) == saved
        assert peer("match.move", write, b, status=409) == {"error": "not_owner"}
        while read()["owner"] is not None:
            assert monotonic() - before < LIMIT
            sleep(0.025)
        assert peer("match.get", key, b) == saved
        second = peer("match.move", write, b)
        delay = monotonic() - before
        assert second["version"] == 2 and second["remaining"] == 7
        route = read()
        assert route["owner"] == route["node"] and route["epoch"] == prior["epoch"] + 1
    finally:
        if cut_database:
            link.offline.clear()
        else:
            assert signal("resume") == "resume"
    assert owner("match.move", dict(key, version=2, take=3), a, status=409) == {
        "error": "not_owner"
    }
    for version, take in enumerate([3, 2, 1, 1], 2):
        last = dict(key, version=version, take=take)
        result = peer("match.move", last, b if version % 2 else a)
    assert result["state"] == "finished" and result["winner_id"] == saved["second_id"]
    assert peer("match.move", last, b, status=409) == {"error": "conflict"}
    assert owner("match.get", key, a) == result
    assert peer("wallet.get", {}, a)["coins"] == 0
    assert peer("wallet.get", {}, b)["coins"] == 10
    assert (
        sql(
            f"SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger WHERE match_id={key['match_id']}"
        )
        == b"1|10|1"
    )
    print(
        "database" if cut_database else "worker",
        f"write_ms={latency * 1000:.1f} recovery_ms={delay * 1000:.1f} lost=0 awards=1",
        flush=True,
    )
    assert delay < LIMIT, "Recovery exceeded five seconds"


def recover_arena(owner, control, peer, register, port, sql):
    key, tokens = start(peer, register, "arena")
    race.wait_for(lambda: peer("match.route", key, tokens[0])["owner"] is None)
    with ExitStack() as stack:
        before = monotonic()
        a, b, state = race.pair(stack, owner.args[0], key, tokens)
        a.send(1)
        a.state(accepted=[1, 0])
        b.state(accepted=[1, 0])
        first = monotonic() - before
        before = monotonic()
        assert control("stop") == "stop"
        try:
            race.wait_for(lambda: peer("match.route", key, tokens[0])["owner"] is None)
            a = race.Seat(stack, port, key, tokens[0])
            resumed = a.state(ready=False, accepted=[1, 0])
            assert resumed["epoch"] > state["epoch"]
            b = race.Seat(stack, port, key, tokens[1])
            b.state(ready=True, accepted=[1, 0])
            a.state(ready=True)
            b.send(1)
            b.state(accepted=[1, 1])
            a.state(accepted=[1, 1])
            delay = monotonic() - before
        finally:
            assert control("resume") == "resume"
        a.send(2, False)
        a.state(accepted=[2, 1])
        race.settle(a, b, key, peer, tokens, sql, port)
        print(
            f"Arena seats_and_first_move_ms={first * 1000:.1f} recovery_ms={delay * 1000:.1f} lost=0 awards=1",
            flush=True,
        )
        assert delay < LIMIT


def drill(host, arena, folder, root, env):
    _, query, project, _ = projects.provision(folder, root, env)
    game = dict(project("first", projects.A), KELDRYON_ARENA_RESUME="1")
    with (
        pg_link.private_link(root) as (directory, link),
        alpha.start(game) as (port, peer, register),
        remote_node(host, directory, game, root) as (owner, signal),
    ):
        for cut in (False, True):
            experiment(
                owner, signal, peer, register, link, partial(query, "first"), cut
            )
        if arena:
            recover_arena(owner, signal, peer, register, port, partial(query, "first"))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--host", required=True, help="authorized test host in SSH config"
    )
    parser.add_argument(
        "--binary", required=True, type=Path, help="matching remote executable"
    )
    parser.add_argument(
        "--arena", action="store_true", help="also recover two active race seats"
    )
    args = parser.parse_args()
    if not __debug__ or not args.binary.is_file() or not alpha.BINARY.is_file():
        raise SystemExit("Use normal Python and build both binaries first")
    with ssh_host(args.host, args.binary) as test_host:
        postgres.disposable(partial(drill, test_host, args.arena))
