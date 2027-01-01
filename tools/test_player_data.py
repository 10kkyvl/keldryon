"""Exercise the player archive and a cleanup rehearsal on a synthetic clone only."""

import hashlib
import json
import subprocess
import sys

import alpha
import backup
import player_data
import recovery
import releases


def seed(call, register):
    owner, peer, other = register(), register(), register()
    a, b, c = (p["token"] for p in (owner, peer, other))
    profile = call(
        "profile.put", {"owner_id": owner["id"], "version": 0, "data": {"level": 7}}, a
    )
    receipt = call(
        "object.batch",
        {
            "request_id": "1" * 32,
            "puts": [
                {
                    "name": "mine",
                    "owner_id": owner["id"],
                    "version": 0,
                    "data": ["synth\n∆", 42],
                },
            ],
        },
        a,
    )
    private = call(
        "object.put",
        {"name": "peer", "owner_id": peer["id"], "version": 0, "data": "hidden save"},
        b,
    )
    matches = [
        recovery.finish(call, x, y, recovery.begin(call, x, y))
        for x, y in ((a, b), (b, a))
    ]
    for player in (owner, other):
        call("friend.request", {"player_id": player["id"]}, b)
        call("friend.accept", {"player_id": peer["id"]}, player["token"])
    call("friend.request", {"player_id": other["id"]}, a)
    group = call("group.create", {"name": "other group"}, b)
    call("group.invite", dict(group, player_id=owner["id"]), b)
    call("group.accept", group, a)
    call("chat.send", dict(group, text="peer message"), b)
    sent = call("chat.send", dict(group, text="own message"), a)
    call("chat.report", dict(group, message_id=sent["id"]), b)
    call("group.create", {"name": "review ownership"}, a)
    party = call("party.create", {"capacity": 3}, b)
    call("party.invite", dict(party, player_id=owner["id"]), b)
    call("party.accept", party, a)
    call("chat.mute", {"player_id": owner["id"]}, c)
    return owner, peer, other, profile, receipt, private, matches, group


def drill(folder, root, env):
    run, sql, game = recovery.cluster(folder, root, env, "players")
    run("createdb", "-U", "bootstrap", "--owner", backup.ROLE, "players")
    subprocess.run(
        [alpha.BINARY, "migrate"], env=game, capture_output=True, check=True, timeout=20
    )
    with alpha.start(game) as (_, call, register):
        owner, peer, other, profile, receipt, private, matches, group = seed(
            call, register
        )
        assert [owner["id"], peer["id"], other["id"]] == [1, 2, 3]
        a, b = owner["token"], peer["token"]

        def shared(call):
            return (
                call("wallet.get", {}, b),
                call("wallet.history", {}, b),
                call("inventory.history", {}, b),
                call("object.get", {"owner_id": 2, "name": "peer"}, b),
                [call("match.get", {"match_id": m["match_id"]}, b) for m in matches],
                call("chat.list", group, b),
                call("notification.list", {}, b),
            )

        baseline = shared(call)
        assert (
            baseline[0] == {"coins": 10}
            and baseline[3] == private
            and baseline[4] == matches
        )
        assert len(baseline[5]["messages"]) == 2
        assert len(call("friend.list", {}, b)["players"]) == 2

    # Also seed secrets and a pending proof using synthetic database fixtures.
    sql(
        "players",
        """
        INSERT INTO keldryon.identity_links(account_id,provider,subject_hash)
            VALUES (1,'test',sha256('synthetic'::bytea)),(2,'studio',sha256('peer'::bytea));
        INSERT INTO keldryon.test_identity_proofs(proof_hash,subject_hash)
            VALUES (sha256('proof'::bytea),sha256('synthetic'::bytea));
        INSERT INTO keldryon.secret_rotations(account_id,session_id,secret_hash)
            SELECT account_id,id,sha256('pending'::bytea) FROM keldryon.sessions WHERE account_id=1;
        INSERT INTO keldryon.incidents(operation_id,action,role,created_at,outcome)
            VALUES(gen_random_uuid(),'admin.drain','owner',1,'attempt');
        SELECT keldryon.take_request(1,240);
    """,
    )
    # Observe every table independently of the export and removal projections.
    tables = (
        sql(
            "players",
            "SELECT tablename FROM pg_tables WHERE schemaname='keldryon' ORDER BY 1",
        )
        .decode()
        .split()
    )
    fingerprint_sql = " UNION ALL ".join(
        f"SELECT '{t}',sha256(convert_to(coalesce(string_agg(s,'' ORDER BY s),''),'UTF8')) FROM (SELECT row_to_json(x)::text AS s FROM keldryon.{t} x) r"
        for t in tables
    )
    before = sql("players", fingerprint_sql)
    plan = player_data.read(run, "players", 1)
    assert plan["remove"]["friendships"] == 2 and plan["remove"]["player_data"] == 2
    for table in (
        "sessions",
        "object_receipts",
        "identity_links",
        "test_identity_proofs",
        "secret_rotations",
        "request_windows",
    ):
        assert plan["remove"][table] == 1, table
    assert plan["retain"]["matches"] == 2 and plan["retain"]["other_preferences"] == 1
    assert plan["retain"]["wallet_ledger"] == plan["retain"]["item_grants"] == 1
    assert plan["remove"]["group_members"] == plan["owner_review"]["group_members"] == 1
    assert plan["owner_review"]["groups"] == 1
    assert (
        plan["owner_review"]["party_members"]
        == plan["owner_review"]["chat_reports"]
        == 1
    )
    assert plan["copies"] and plan["monitoring"]

    path = root / "one.jsonl"
    digest = player_data.export(run, "players", 1, path)
    data = path.read_bytes()
    assert (
        player_data.export(run, "players", 1, root / "two.jsonl")
        == digest
        == hashlib.sha256(data).hexdigest()
    )
    assert data == (root / "two.jsonl").read_bytes()
    releases.private(path.stat(), 0o600)
    assert sql("players", fingerprint_sql) == before
    try:
        player_data.export(run, "players", 2, path)
    except FileExistsError:
        assert path.read_bytes() == data
    else:
        raise AssertionError("overwritten export")
    missing = root / "missing"
    try:
        player_data.export(run, "players", 999, missing)
    except releases.ReleaseError:
        assert not missing.exists()
    else:
        raise AssertionError("unknown account exported")

    def check_archive(file, ok):
        result = subprocess.run(
            [sys.executable, "-B", player_data.__file__, "verify", file, digest],
            capture_output=True,
            timeout=10,
        )
        assert result.returncode == int(not ok)
        assert (result.stdout, result.stderr) == (
            (b"Player archive OK\n", b"")
            if ok
            else (b"", b"archive verification failed\n")
        )

    check_archive(path, True)
    damaged = root / "changed.jsonl"
    releases.write(damaged, data.replace(b"own message", b"edit message"), 0o600)
    check_archive(damaged, False)

    for value in (
        peer["name"],
        other["name"],
        owner["secret"],
        peer["secret"],
        a,
        b,
        "peer message",
        "hidden save",
        "other group",
        "_hash",
        "studio",
        "admin.drain",
    ):
        assert value.encode() not in data and json.dumps(value) not in json.dumps(plan)
    assert (
        b"chat_reports" not in data
    )  # The owner preview separately counts these cases.
    hashes = sql(
        "players",
        """
        SELECT encode(token_hash,'hex') FROM keldryon.sessions
        UNION ALL SELECT encode(secret_hash,'hex') FROM keldryon.account_secrets
        UNION ALL SELECT encode(subject_hash,'hex') FROM keldryon.identity_links
        UNION ALL SELECT encode(request_hash,'hex') FROM keldryon.object_receipts
    """,
    ).splitlines()
    assert hashes and all(h not in data for h in hashes)
    records = [json.loads(line) for line in data.splitlines()]
    assert records[0]["account"]["name"] == owner["name"] and records[-1] == {
        "complete": True
    }

    def rows(label):
        return [r[label] for r in records if label in r]

    assert [s["data"] for s in rows("saves")] == [profile["data"], ["synth\n∆", 42]]
    assert rows("receipts") == [receipt]
    assert [r["provider"] for r in rows("identities")] == ["test"]
    assert rows("notifications") and rows("groups") and rows("party")
    assert all(set(r) == {"id", "kind", "unread"} for r in rows("notifications"))
    assert [r["owner"] for r in rows("groups")] == [False, True]
    assert [r["body"] for r in rows("messages")] == ["own message"]
    assert [r["won"] for r in rows("matches")] == [False, True]
    assert rows("balance") == [{"coins": 10, "points": 1}]
    assert len(rows("awards")) == 1 and rows("items")[0]["item"] == "victory_pin"

    # A physical clone keeps transient parties, sessions and unlogged proofs
    # that the transfer dump intentionally omits. No target is user-supplied.
    run(
        "createdb",
        "-U",
        "bootstrap",
        "--owner",
        backup.ROLE,
        "--template",
        "players",
        "cleanup_fixture",
    )

    def copy(statement):
        return sql("cleanup_fixture", statement)

    assert copy(fingerprint_sql) == before
    delete = ";".join(
        f"DELETE FROM {table} WHERE {where.format(id=1)}"
        for table, where in player_data.REMOVE.items()
    )
    cleanup = f"""BEGIN;
        SET LOCAL search_path=pg_catalog,keldryon;
        {delete};
        UPDATE accounts SET disabled=true,name='retired_test_1'
            WHERE id=1 AND (NOT disabled OR name<>'retired_test_1');
        COMMIT"""
    copy(cleanup)
    cleaned = copy(fingerprint_sql)
    assert cleaned != before
    copy(cleanup)
    assert (
        copy(fingerprint_sql) == cleaned and sql("players", fingerprint_sql) == before
    )
    after = player_data.read(run, "cleanup_fixture", 1)
    assert not any(after["remove"].values())
    assert (
        after["retain"] == plan["retain"]
        and after["owner_review"] == plan["owner_review"]
    )
    for table in (
        "wallet_ledger",
        "item_grants",
        "matches",
        "group_messages",
        "chat_reports",
        "incidents",
        "party_members",
    ):
        query = f"SELECT row_to_json(t) FROM keldryon.{table} t"
        assert sorted(copy(query).splitlines()) == sorted(
            sql("players", query).splitlines()
        )
    assert copy("SELECT sender_id,recipient_id FROM keldryon.friendships") == b"2|3"
    assert (
        copy("SELECT group_id,account_id FROM keldryon.group_members ORDER BY group_id")
        == b"1|2\n2|1"
    )
    assert (
        copy("SELECT name,disabled FROM keldryon.accounts WHERE id=1")
        == b"retired_test_1|t"
    )
    game["KELDRYON_DATABASE_URL"] = game["KELDRYON_DATABASE_URL"].replace(
        "dbname=players", "dbname=cleanup_fixture"
    )
    with alpha.start(game) as (_, call, _):
        assert call("auth.me", {}, a, status=401) == {"error": "unauthorized"}
        assert shared(call) == baseline
        assert [p["id"] for p in call("friend.list", {}, b)["players"]] == [3]
    print(
        "Player data OK: repeatable private archive, read-only preview, two clone cleanups, peer records and results preserved"
    )
