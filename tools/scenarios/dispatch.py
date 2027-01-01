"""Real assignment, result replay, expiry, version pins and administrative rollback."""

import secrets
from time import monotonic, sleep

import match_cost
from scenarios.game import race


def start(call, register, ruleset):
    players = [register(), register()]
    tokens = [player["token"] for player in players]
    settings = dict(region="test", turn_seconds=60, ruleset=ruleset)
    assert call("queue.join", settings, tokens[0])["state"] == "queued"
    key = dict(match_id=call("queue.join", settings, tokens[1])["match_id"])
    for token in tokens:
        state = call("match.ready", dict(key, accept=True), token)
    assert state["state"] == "playing" and state["version"] == 0
    return key, tokens


def check_dispatch(call, register, admin, sql, port):
    outsider = register()["token"]
    for n in (1, 3):
        match_cost.relay(port, n)
    # Simulate the dispatcher forgetting the first reply. Only the same launch
    # can recover the original tickets, and it cannot reopen a cancelled job.
    job, players = start(call, register, "arena")
    control = dict(job, server="local", action="inspect")
    launch = dict(job, server="local", server_token="arena_" + secrets.token_hex(32))
    assert call("admin.assignment", control, admin)["state"] == "available"
    call("admin.assign", launch, outsider, status=401)
    call("admin.assign", dict(launch, server_token="invalid"), admin, status=400)
    first = call("admin.assign", launch, admin)
    assert first["created"] and first["first_ticket"] != first["second_ticket"]
    assert call("admin.assign", launch, admin) == dict(first, created=False)
    call("admin.assign", dict(launch, server="other"), admin, status=409)
    call(
        "admin.assign",
        dict(launch, server_token="arena_" + secrets.token_hex(32)),
        admin,
        status=409,
    )
    pending = call("admin.assignment", control, admin)
    assert pending["state"] == "pending" and pending["expires_at"] is not None
    call(
        "admin.assignment",
        dict(control, server="other", action="cancel"),
        admin,
        status=409,
    )
    for _ in range(2):
        assert (
            call("admin.assignment", dict(control, action="cancel"), admin)["state"]
            == "cancelled"
        )
    call("server.started", job, launch["server_token"], status=409)
    call("admin.assign", launch, admin, status=409)
    assert call("match.get", job, players[0])["state"] == "expired"
    timings = []
    for pause in (0, 0.35):
        key, tokens = start(call, register, "arena")
        match_id = key["match_id"]
        before = call("match.get", key, tokens[0])
        assert before["turn_id"] is None
        call("match.move", dict(key, version=0, take=1), tokens[0], status=409)
        assert call("match.get", key, tokens[1]) == before
        body = dict(key, server="local")
        call("admin.allocate", body, outsider, status=401)
        issued = call("admin.allocate", body, admin)
        call("admin.allocate", body, admin, status=409)
        call("arena.ticket", key, tokens[0], status=404)
        other = "arena_" + secrets.token_hex(32)
        call("server.started", key, other, status=401)
        server = issued["server_token"]
        fake = dict(key, ticks=10, simulation_ns=5, winner_id=issued["first_id"])
        call("server.result", fake, server, status=409)
        result, elapsed = match_cost.run_worker(call, issued, tokens, pause)
        call("arena.ticket", key, outsider, status=404)
        call("server.result", result, other, status=401)
        call("server.result", dict(result, winner_id=999999), server, status=409)
        assert call("wallet.get", {}, tokens[0]) == {"coins": 0}
        attempts = race(lambda t: call("server.result", result, t), server, server)
        assert sorted(r["recorded"] for r in attempts) == [False, True]
        call(
            "server.result", dict(result, ticks=result["ticks"] + 1), server, status=409
        )
        call("arena.ticket", key, tokens[0], status=404)
        assert call("wallet.get", {}, tokens[0]) == {"coins": 10}
        assert call("wallet.get", {}, tokens[1]) == {"coins": 0}
        assert call("match.get", key, tokens[1])["winner_id"] == result["winner_id"]
        assert (
            sql(
                f"SELECT count(*) FROM keldryon.arena_results JOIN keldryon.wallet_ledger USING(match_id) WHERE match_id={match_id} AND simulation_ns={result['simulation_ns']}"
            )
            == "1"
        )
        step = result["simulation_ns"]
        timings.append((elapsed, step))
        print(
            f"arena ticks={result['ticks']} elapsed_ns={elapsed} simulation_ns={step} other_ns={elapsed - step}"
        )
    assert (
        timings[1][0] > timings[0][0] and timings[1][0] - timings[1][1] >= 350_000_000
    )
    assert (
        timings[1][1] < 350_000_000
    )  # The input pause is outside every simulation step.
    late, players = start(call, register, "arena")
    canceled = call("admin.allocate", dict(late, server="late"), admin)
    sql(
        f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={late['match_id']}"
    )
    assert call("match.current", {}, players[1])["state"] == "idle"
    call("server.started", late, canceled["server_token"], status=409)
    assert call("match.get", late, players[0])["state"] == "expired"
    sql(
        f"UPDATE keldryon.arena_dispatch SET issued_at=statement_timestamp()-interval '11 seconds' WHERE match_id={late['match_id']}"
    )
    limit = monotonic() + 3
    while (
        sql(
            f"SELECT first_ticket IS NULL AND second_ticket IS NULL FROM keldryon.arena_dispatch WHERE match_id={late['match_id']}"
        )
        != "t"
    ):
        assert monotonic() < limit, "Abandoned tickets retained"
        sleep(0.05)
    # Loss of the unlogged secrets cannot make this assignment available again.
    abandoned, _ = start(call, register, "arena")
    body = dict(abandoned, server="orphan")
    call("admin.allocate", body, admin)
    sql(f"DELETE FROM keldryon.arena_dispatch WHERE match_id={abandoned['match_id']}")
    call("admin.allocate", body, admin, status=409)
    return server, result, tokens


def before_restart(game, sql, launch):
    admin = game["KELDRYON_ADMIN_TOKEN"]
    with launch(game) as (port, call, register):
        assert call("admin.nodes", {}, admin) == {"nodes": []}
        grant = call("admin.grant", {"role": "dispatcher"}, admin)
        receipt = check_dispatch(call, register, grant["token"], sql, port)
        call("admin.revoke_staff", {"id": grant["id"]}, admin)
        old = start(call, register, "sparks")
        switch = dict(ruleset="sparks", action="activate", revision=2)
        call("admin.rule", switch, admin)
        new = start(call, register, "sparks")
        call(
            "admin.rule",
            dict(switch, revision=1, action="check_removal"),
            admin,
            status=409,
        )
        call("admin.rule", dict(switch, revision=3), admin, status=400)
        for i, (key, pair) in enumerate((old, new), 1):
            assert call("match.revision", key, pair[0]) == {
                "ruleset": "sparks",
                "revision": i,
            }
        call("match.revision", old[0], new[1][1], status=404)
        call("admin.rule", dict(switch, revision=1), admin)
        # A server already running must not evaluate an unknown revision.
        key, pair = new
        before = call("match.get", key, pair[0])
        sql(
            f"UPDATE keldryon.match_rules SET revision=999 WHERE match_id={key['match_id']}"
        )
        call("match.move", dict(key, version=0, take=1), pair[0], status=503)
        assert call("match.get", key, pair[1]) == before
    return receipt, old, new


def after_restart(call, admin, saved):
    (server, result, pair), old, new = saved
    assert not call("server.result", result, server)["recorded"]
    assert call("wallet.get", {}, pair[0]) == {"coins": 10}
    for i, (key, tokens) in enumerate((old, new), 1):
        assert call("match.revision", key, tokens[1])["revision"] == i
        if i == 2:
            call("match.move", dict(key, version=0, take=3), tokens[0], status=409)
        moves = (3, 2, 3, 2, 1, 1) if i == 1 else (2, 1) * 4
        for version, take in enumerate(moves):
            snap = call(
                "match.move", dict(key, version=version, take=take), tokens[version % 2]
            )
        assert snap["state"] == "finished" and snap["version"] == len(moves)
        assert call("wallet.get", {}, tokens[1]) == {"coins": 10}
    assert call(
        "admin.rule", dict(ruleset="sparks", action="check_removal", revision=2), admin
    ) == {"active": 1, "in_use": False}
    print(
        "Pinned rules, rollback, dedicated server, one settlement after replay and restart OK"
    )


def studio_to_arena(game, launch):
    # Trusted local issuer, two distinct players, registry and a real worker.
    owner = game["KELDRYON_ADMIN_TOKEN"]
    with launch(game) as (_, call, register):

        issuer = call("admin.grant", {"role": "identity"}, owner)["token"]
        dispatcher = call("admin.grant", {"role": "dispatcher"}, owner)["token"]

        def linked():
            player = register()
            subject = secrets.token_hex(16)

            def proof(purpose, target):
                data = dict(purpose=purpose, subject=subject, target_id=target)
                offered = call("admin.identity_proof", data, issuer)
                return {k: offered[k] for k in ("provider", "proof")}

            call(
                "auth.link",
                dict(proof("link", player["id"]), secret=player["secret"]),
                player["token"],
            )
            call("auth.logout", {}, player["token"])
            fresh = call("auth.login_external", proof("login", None))
            assert fresh["id"] == player["id"]
            return fresh

        key, players = start(call, linked, "arena")
        route = call("match.route", key, players[0])
        assert route["owner"] == route["node"]
        data = call("admin.allocate", dict(key, server="local"), dispatcher)
        result, _ = match_cost.run_worker(call, data, players, 0)
        assert call("server.result", result, data["server_token"])["recorded"]
        assert call("wallet.get", {}, players[0]) == {"coins": 10}
        assert call("admin.nodes", {}, owner)["nodes"][0]["free"] == 1
        print("Studio login, regional pairing, worker, award and release OK")
