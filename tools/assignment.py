"""Cut PostgreSQL before an Arena assignment and after its commit. Local fixtures only."""

import json
import secrets
import select
import signal
import subprocess
import sys
import alpha
import backup
from pg_link import private_link
import postgres
import recovery
from scenarios.dispatch import start
from scenarios.game import race


def dispatch(port, request, owner, expected):
    # Every attempt starts with a new dispatcher. Do not transport launch data
    # in process arguments, output or files.
    result = subprocess.run(
        [
            sys.executable,
            "-B",
            "-c",
            "import alpha,json,sys; port,body,key,status=json.load(sys.stdin); "
            "r=alpha.request(port,'admin.assign',body,key,status=status); "
            "print(r.get('created',r.get('error')))",
        ],
        cwd=alpha.ROOT / "tools",
        input=json.dumps([port, request, owner, expected]).encode(),
        capture_output=True,
        timeout=8,
        check=True,
    )
    return result.stdout.strip()


def drill(folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "assignments")
    run("createdb", "-w", "-U", "bootstrap", "--owner", backup.ROLE, "assignments")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, timeout=20, capture_output=True, check=True
    )
    owner = secrets.token_hex(32)
    with private_link(root, b"UPDATE keldryon.match_rules SET dispatched=true") as (
        directory,
        link,
    ):
        game.update(
            KELDRYON_DATABASE_URL=f"host={directory} port={postgres.PORT} dbname=assignments user={backup.ROLE} sslmode=disable",
            KELDRYON_ADMIN_TOKEN=owner,
            KELDRYON_NODE_NAME="local",
            KELDRYON_NODE_REGION="test",
            KELDRYON_NODE_SLOTS="1",
        )
        with alpha.start(game) as (port, call, register):

            def free():
                return call("admin.nodes", {}, owner)["nodes"][0]["free"]

            assert free() == 1
            for fault in ("before_update", "after_commit"):
                key, players = start(call, register, "arena")
                mid = key["match_id"]
                base = dict(key, server="local")
                inspect = dict(base, action="inspect")
                cancel = dict(base, action="cancel")
                token = "arena_" + secrets.token_hex(32)
                launch = dict(base, server_token=token)
                assert free() == 0
                link.fault = fault
                assert dispatch(port, launch, owner, 503) == b"unavailable"
                assert link.offline.is_set() and link.fault is None
                committed = fault == "after_commit"
                assert sql(
                    "assignments",
                    f"SELECT count(*) FROM keldryon.arena_dispatch WHERE match_id={mid}",
                ) == (b"1" if committed else b"0")
                link.offline.clear()
                status = call("admin.assignment", inspect, owner)
                assert status["state"] == ("pending" if committed else "available")
                assert dispatch(port, launch, owner, 200) == (
                    b"False" if committed else b"True"
                )
                receipt = call("admin.assign", launch, owner)
                assert not receipt["created"] and free() == 0
                assert (
                    call("admin.assignment", inspect, owner)["expires_at"]
                    == status["expires_at"]
                )
                call("admin.allocate", base, owner, status=409)
                report = dict(
                    key, winner_id=receipt["first_id"], ticks=8, simulation_ns=400
                )
                if not committed:
                    assert (
                        call("admin.assignment", cancel, owner)["state"] == "cancelled"
                    )
                    call("server.started", key, token, status=409)
                    call("server.result", report, token, status=409)
                    assert (
                        call("admin.assignment", cancel, owner)["state"] == "cancelled"
                    )
                    assert call("wallet.get", {}, players[0])["coins"] == 0
                else:
                    assert call("server.started", key, token)["started"]
                    assert (
                        call("admin.assignment", inspect, owner)["state"] == "started"
                    )
                    call("admin.assign", launch, owner, status=409)
                    call("admin.assignment", cancel, owner, status=409)
                    assert free() == 0
                    assert call("server.result", report, token)["recorded"]
                    assert not call("server.result", report, token)["recorded"]
                    call("admin.assignment", cancel, owner, status=409)
                    assert call("admin.assignment", inspect, owner) == dict(
                        state="finished", winner_id=receipt["first_id"], expires_at=None
                    )
                    assert call("wallet.get", {}, players[0])["coins"] == 10
                assert free() == 1
                print(
                    f"{fault}: dispatcher restarted, one assignment and one released slot"
                )
            # A launch and a cancellation cannot both win, regardless of order.
            key, players = start(call, register, "arena")
            job = call("admin.allocate", dict(key, server="race"), owner)
            cancel = dict(key, server="race", action="cancel")

            def act(launch):
                if launch:
                    return call(
                        "server.started", key, job["server_token"], status=(200, 409)
                    )
                return call("admin.assignment", cancel, owner, status=(200, 409))

            started, cancelled = race(act, True, False)
            assert int("started" in started) + int("state" in cancelled) == 1
            assert free() == int("state" in cancelled)
            if "started" not in started:
                key, players = start(call, register, "arena")
                job = call("admin.allocate", dict(key, server="expiry"), owner)
                assert call("server.started", key, job["server_token"])["started"]
            # Only the participant sees ticket expiry. Outsiders learn nothing.
            outsider = register()["token"]
            sql(
                "assignments",
                f"UPDATE keldryon.arena_dispatch SET issued_at=statement_timestamp()-interval '11 seconds' WHERE match_id={key['match_id']}",
            )
            assert call("arena.ticket", key, players[0], status=404) == {
                "error": "ticket_expired"
            }
            assert call("arena.ticket", key, outsider, status=404) == {
                "error": "not_found"
            }
            print("Legacy start/cancel race OK")

            # Drain the synthetic expiry case, then start and kill a real worker.
            def expire(match_id):
                sql(
                    "assignments",
                    f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={match_id}",
                )

            expire(key["match_id"])
            assert free() == 1
            key, players = start(call, register, "arena")
            job = call("admin.allocate", dict(key, server="interrupted"), owner)
            token = job.pop("server_token")
            with subprocess.Popen(
                [alpha.BINARY, "arena"],
                env={},
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
            ) as process:
                try:
                    process.stdin.write(json.dumps(job).encode() + b"\n")
                    process.stdin.close()
                    assert select.select([process.stdout], [], [], 4)[0]
                    assert json.loads(process.stdout.readline(256))["event"] == "ready"
                    assert call("server.started", key, token)["started"]
                finally:
                    if process.poll() is None:
                        process.kill()
                    assert process.wait(3) == -signal.SIGKILL
            assert free() == 0
            expire(key["match_id"])
            assert free() == 1
            assert (
                call(
                    "admin.assignment",
                    dict(key, server="interrupted", action="inspect"),
                    owner,
                )["state"]
                == "expired"
            )
            call("server.started", key, token, status=409)
            call(
                "server.result",
                dict(key, winner_id=job["first_id"], ticks=1, simulation_ns=1),
                token,
                status=409,
            )
            assert free() == 1 and call("wallet.get", {}, players[0])["coins"] == 0
            print("Worker SIGKILL: slot held until simulated expiry, no late result")


if __name__ == "__main__":
    postgres.require(__debug__, "Run without Python optimization")
    postgres.disposable(drill)
