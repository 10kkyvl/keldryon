"""Compare a continuous counter game with one interrupted at every write boundary."""

from functools import partial
import hashlib
import json
import secrets
import signal
import subprocess
import sys

import alpha
import failover
import postgres
import projects
import recovery
from scenarios.dispatch import start


def migrate(game):
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, check=True, capture_output=True, timeout=20
    )


def legacy(run, query, game):
    run("createdb", "-w", "-U", "bootstrap", "--owner", projects.A, "legacy")
    sql = partial(query, "legacy")
    for file in sorted((alpha.ROOT / "migrations").glob("*.sql")):
        if int(file.name[:4]) <= 18:
            sql(file.read_text())
    token = secrets.token_hex(32)
    digest = hashlib.sha256(token.encode()).hexdigest()
    sql(f"""
        INSERT INTO keldryon.accounts(name) VALUES ('one'),('two');
        INSERT INTO keldryon.sessions(account_id,token_hash) VALUES (2,decode('{digest}','hex'));
        INSERT INTO keldryon.matches(first_id,second_id,turn_seconds,first_ready,second_ready,
            version,remaining,last_take) VALUES (1,2,300,true,true,1,9,3);
        INSERT INTO keldryon.match_rules(match_id,ruleset) VALUES (1,'sparks');
    """)
    migrate(game)
    with alpha.start(game) as (_, call, _):
        step = call("match.move", dict(match_id=1, version=1, take=2), token)
        assert (step["remaining"], step["turn_id"], step["version"]) == (7, 1, 2)
    migrate(game)
    assert sql("SELECT body->>'version' FROM keldryon.match_snapshots") == b"1"
    assert sql("SELECT version FROM keldryon.match_commands") == b"2"
    sql("DELETE FROM keldryon.match_snapshots")
    migrate(game)
    assert sql("SELECT count(*) FROM keldryon.match_snapshots") == b"0"
    with alpha.start(game) as (_, call, _):
        call("match.get", {"match_id": 1}, token, status=503)


def committed(sql, mid):
    return sql(f"""
        SELECT jsonb_agg(to_jsonb(t) ORDER BY table_name, data::text) FROM (
          SELECT 'match' AS table_name, to_jsonb(m) AS data FROM keldryon.matches m WHERE match_id={mid}
          UNION ALL SELECT 'lease',to_jsonb(l) FROM keldryon.match_leases l WHERE match_id={mid}
          UNION ALL SELECT 'snapshot',to_jsonb(s) FROM keldryon.match_snapshots s WHERE match_id={mid}
          UNION ALL SELECT 'command',to_jsonb(c) FROM keldryon.match_commands c WHERE match_id={mid}
          UNION ALL SELECT 'award',to_jsonb(w) FROM keldryon.wallet_ledger w WHERE match_id={mid}
          UNION ALL SELECT 'item',to_jsonb(i) FROM keldryon.item_grants i WHERE match_id={mid}
        ) t
    """)


def abort_after(sql, event, table, request, mid):
    # A sequence increment survives rollback and proves this exact trigger ran.
    before = committed(sql, mid)
    sql(f"""
        CREATE SEQUENCE fault;
        CREATE FUNCTION interrupt() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN PERFORM nextval('fault'); RAISE EXCEPTION 'test rollback'; END $$;
        CREATE TRIGGER interrupt AFTER {event} ON keldryon.{table}
        FOR EACH ROW EXECUTE FUNCTION interrupt()
    """)
    try:
        assert request(status=503) == {"error": "unavailable"}
        assert sql("SELECT is_called FROM fault") == b"t"
        assert committed(sql, mid) == before
    finally:
        sql(
            f"DROP TRIGGER interrupt ON keldryon.{table}; DROP FUNCTION interrupt(); DROP SEQUENCE fault"
        )


def check_log(sql, state, moves):
    mid, version = state["match_id"], state["version"]
    base = version if state["state"] == "finished" else version - version % 4
    frame = json.loads(
        sql(f"SELECT body FROM keldryon.match_snapshots WHERE match_id={mid}")
    )
    assert (frame["format"], frame["version"], frame["remaining"]) == (
        1,
        base,
        12 - sum(moves[:base]),
    )
    assert frame["winner_id"] == state["winner_id"]
    tail = sql(f"""SELECT version,body->>'actor',body->>'take'
        FROM keldryon.match_commands WHERE match_id={mid} ORDER BY version""")
    seats = state["first_id"], state["second_id"]
    assert tail.splitlines() == [
        f"{v + 1}|{seats[v % 2]}|{moves[v]}".encode() for v in range(base, version)
    ]


def compare(left, right):
    # Different installations have independent clocks. Across restarts the
    # exact deadline of each acknowledged state is compared separately.
    assert dict(left, expires_at=None) == dict(right, expires_at=None)


def interruptions(control, game, sql):
    _, reference, register = control
    key, pair = start(reference, register, "sparks")
    mid = key["match_id"]
    moves = (3, 2, 3, 2, 1, 1)
    settings = dict(region="test", turn_seconds=60)
    with alpha.start(game) as (_, call, create):
        players = create()["token"], create()["token"]
        call("queue.join", settings, players[0])
        assert call("queue.join", settings, players[1])["match_id"] == mid
        for forbidden, token in ((call, pair[0]), (reference, players[1])):
            forbidden("match.get", key, token, status=401)
        accept = dict(key, accept=True)
        call("match.ready", accept, players[0])
        begin = partial(call, "match.ready", accept, players[1])
        abort_after(sql, "INSERT", "match_snapshots", begin, mid)
        state = begin()
        compare(state, reference("match.get", key, pair[0]))
        check_log(sql, state, moves)

    for v, take in enumerate(moves):
        body = dict(key, version=v, take=take)
        with failover.node(game) as (process, call):
            assert call("match.get", key, players[0]) == state
            request = partial(call, "match.move", body, players[v % 2])
            if v == 0:
                abort_after(sql, "UPDATE", "matches", request, mid)
                abort_after(sql, "INSERT", "match_commands", request, mid)
            if v == 3:
                abort_after(sql, "UPDATE", "match_snapshots", request, mid)
                abort_after(sql, "DELETE", "match_commands", request, mid)
                # A bad projection must not become the next trusted snapshot.
                before = committed(sql, mid)
                sql("""
                    CREATE FUNCTION drift() RETURNS trigger LANGUAGE plpgsql AS $$
                    BEGIN NEW.remaining := NEW.remaining + 1; RETURN NEW; END $$;
                    CREATE TRIGGER drift BEFORE UPDATE ON keldryon.matches
                    FOR EACH ROW EXECUTE FUNCTION drift()
                """)
                assert request(status=503) == {"error": "unavailable"}
                assert committed(sql, mid) == before
                sql("DROP TRIGGER drift ON keldryon.matches; DROP FUNCTION drift()")
            if v == 5:
                abort_after(sql, "INSERT", "wallet_ledger", request, mid)
                abort_after(sql, "INSERT", "item_grants", request, mid)
            expected = reference("match.move", body, pair[v % 2])
            state = request()
            compare(state, expected)
            check_log(sql, state, moves)
            assert call("match.route", key, players[0])["epoch"] == v + 2
            process.kill()
            assert process.wait(5) == -signal.SIGKILL
        # Only the lease clock is advanced. tools/failover.py covers real TTL.
        sql(f"UPDATE keldryon.match_leases SET expires_at=now() WHERE match_id={mid}")
    with alpha.start(game) as (_, call, _):
        assert state["winner_id"] == state["second_id"] and state["remaining"] == 0
        assert call("match.get", key, players[0]) == state
        call("match.move", body, players[1], status=409)
        recovery.rewards(call, *players, state)
        assert (
            sql(f"SELECT count(*) FROM keldryon.wallet_ledger WHERE match_id={mid}")
            == b"1"
        )
        assert (
            sql(f"SELECT count(*) FROM keldryon.item_grants WHERE match_id={mid}")
            == b"1"
        )


def corruption(game, sql):
    with alpha.start(game) as (_, call, create):
        key, pair = start(call, create, "sparks")
        mid = key["match_id"]
        for v, take in enumerate((3, 2, 3)):
            good = call("match.move", dict(key, version=v, take=take), pair[v % 2])
        healthy, other = start(call, create, "stride")
    sql(f"""CREATE TABLE original AS SELECT * FROM keldryon.match_snapshots WHERE match_id={mid};
            CREATE TABLE tail AS SELECT * FROM keldryon.match_commands WHERE match_id={mid}""")
    faults = (
        f"UPDATE keldryon.match_snapshots SET checksum=sha256('broken') WHERE match_id={mid}",
        f"UPDATE keldryon.match_snapshots SET body=body || '{{\"format\":2}}' WHERE match_id={mid}; "
        f"UPDATE keldryon.match_snapshots SET checksum=sha256(convert_to(body::text,'UTF8')) WHERE match_id={mid}",
        f"UPDATE keldryon.match_commands SET checksum=sha256('broken') WHERE match_id={mid} AND version=1",
        f"UPDATE keldryon.match_commands SET body=body || '{{\"actor\":0}}' WHERE match_id={mid} AND version=2; "
        f"UPDATE keldryon.match_commands SET checksum=sha256(convert_to(body::text,'UTF8')) WHERE match_id={mid}",
        f"DELETE FROM keldryon.match_commands WHERE match_id={mid} AND version=2",
        f"DELETE FROM keldryon.match_commands WHERE match_id={mid} AND version=3",
        f"DELETE FROM keldryon.match_snapshots WHERE match_id={mid}",
        f"UPDATE keldryon.match_rules SET revision=2 WHERE match_id={mid}",
        f"UPDATE keldryon.matches SET remaining=5 WHERE match_id={mid}",
    )
    for i, fault in enumerate(faults):
        sql(fault)
        before = committed(sql, mid)
        with alpha.start(game) as (_, call, _):
            move = dict(key, version=3, take=2)
            call("match.get", key, other[0], status=404)
            call("match.move", move, other[0], status=404)
            call("match.get", key, pair[0], status=503)
            call("match.move", move, pair[1], status=503)
            assert committed(sql, mid) == before
            if i == 0:
                call("match.move", dict(healthy, version=0, take=3), other[0])
            assert call("match.get", healthy, other[1])["remaining"] == 9
        sql(f"""UPDATE keldryon.match_rules SET revision=1 WHERE match_id={mid};
                UPDATE keldryon.matches SET remaining=4 WHERE match_id={mid};
                DELETE FROM keldryon.match_snapshots WHERE match_id={mid};
                INSERT INTO keldryon.match_snapshots SELECT * FROM original;
                INSERT INTO keldryon.match_commands SELECT * FROM tail""")
    with alpha.start(game) as (_, old, _), alpha.start(game) as (_, new, _):
        assert old("match.get", key, pair[0]) == good
        old("match.move", move, pair[1])
        sql(f"UPDATE keldryon.match_leases SET expires_at=now() WHERE match_id={mid}")
        new("match.move", dict(key, version=4, take=1), pair[0])
        final = dict(key, version=5, take=1)
        assert old("match.move", final, pair[1], status=409) == {"error": "not_owner"}
        won = new("match.move", final, pair[1])
        old("match.move", final, pair[1], status=409)
        assert old("match.get", key, pair[0]) == won
        assert new("wallet.get", {}, pair[0]) == {"coins": 0}
        assert new("wallet.get", {}, pair[1]) == {"coins": 10}
        # The first game's winner wins the tie on the lower account ID.
        assert new("leaderboard.me", {}, pair[1]) == {"score": 1, "rank": 2}
        assert (
            sql(f"SELECT count(*) FROM keldryon.wallet_ledger WHERE match_id={mid}")
            == b"1"
        )
        for v in range(1, 4):
            result = new("match.move", dict(healthy, version=v, take=3), other[v % 2])
        assert result["winner_id"] == result["second_id"]


def retired(game, sql):
    # Simulate an archived revision no longer compiled into the server. The
    # snapshot and the pin agree, and no active game uses the old revision.
    archive = []
    with alpha.start(game) as (_, call, create):
        for moves in [(3, 2, 3, 2, 1, 1), (3, 2)]:
            key, pair = start(call, create, "sparks")
            mid = key["match_id"]
            for i, take in enumerate(moves):
                call("match.move", dict(key, version=i, take=take), pair[i % 2])
            if len(moves) == 2:
                sql(
                    f"UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={mid}"
                )
            state = call("match.get", key, pair[0])
            assert state["state"] == ("expired" if len(moves) == 2 else "finished")
            sql(f"""
                UPDATE keldryon.match_rules SET revision=999 WHERE match_id={mid};
                UPDATE keldryon.match_snapshots SET body=body || jsonb_build_object('revision',999)
                    WHERE match_id={mid};
                UPDATE keldryon.match_snapshots SET checksum=sha256(convert_to(body::text,'UTF8'))
                    WHERE match_id={mid}
            """)
            archive.append((key, pair, state))
    with alpha.start(game) as (_, call, _):
        for key, pair, state in archive:
            mid = key["match_id"]
            before = committed(sql, mid)
            assert call("match.get", key, pair[1]) == state
            call(
                "match.move",
                dict(key, version=state["version"], take=1),
                pair[0],
                status=409,
            )
            assert committed(sql, mid) == before
            sql(
                f"UPDATE keldryon.match_snapshots SET checksum=sha256('bad') WHERE match_id={mid}"
            )
            call("match.get", key, pair[0], status=503)


def drill(folder, root, env):
    run, query, project, _ = projects.provision(folder, root, env)
    game = project("second", projects.B)
    sql = partial(query, "second", user=projects.B)
    with alpha.start(project("first", projects.A)) as control:
        interruptions(control, game, sql)
    corruption(game, sql)
    retired(game, sql)
    legacy(run, query, project("legacy", projects.A))
    print(
        "Counter recovery OK, isolated projects, bounded replay, legacy upgrade and one award"
    )


if __name__ == "__main__":
    postgres.require(
        __debug__ and len(sys.argv) == 1, "Usage: python3 tools/match_recovery.py"
    )
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    postgres.disposable(drill)
