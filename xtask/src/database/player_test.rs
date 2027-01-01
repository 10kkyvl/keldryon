//! Cleanup runs exclusively on a physical copy of the synthetic cluster.
use super::*;
use crate::database::recovery::{play, token};
use crate::game::Game;
use serde_json::json;

struct Sample {
    owner: Value,
    peer: Value,
    other: Value,
    profile: Value,
    receipt: Value,
    private: Value,
    matches: [Value; 2],
    group: Value,
}

fn seed(g: &Game) -> Result<Sample> {
    let (owner, peer, other) = (g.register()?, g.register()?, g.register()?);
    ensure!(
        owner["id"] == 1 && peer["id"] == 2 && other["id"] == 3,
        "unexpected account IDs"
    );
    let (a, b, c) = (token(&owner)?, token(&peer)?, token(&other)?);
    let call = |op, body, who| g.call(op, body, Some(who), 200);
    let profile = call(
        "profile.put",
        json!({"owner_id":1,"version":0,"data":{"level":7}}),
        a,
    )?;
    let receipt = call(
        "object.batch",
        json!({"request_id":"1".repeat(32),
        "puts":[{"name":"mine","owner_id":1,"version":0,"data":["synth\n∆",42]}]}),
        a,
    )?;
    let private = call(
        "object.put",
        json!({"name":"peer","owner_id":2,"version":0,"data":"hidden save"}),
        b,
    )?;
    let matches = [play(g, a, b)?, play(g, b, a)?];
    for (id, who) in [(1, a), (3, c)] {
        call("friend.request", json!({"player_id":id}), b)?;
        call("friend.accept", json!({"player_id":2}), who)?;
    }
    call("friend.request", json!({"player_id":3}), a)?;
    let group = call("group.create", json!({"name":"other group"}), b)?;
    let id = &group["group_id"];
    call("group.invite", json!({"group_id":id,"player_id":1}), b)?;
    call("group.accept", group.clone(), a)?;
    call("chat.send", json!({"group_id":id,"text":"peer message"}), b)?;
    let sent = call("chat.send", json!({"group_id":id,"text":"own message"}), a)?;
    call(
        "chat.report",
        json!({"group_id":id,"message_id":sent["id"]}),
        b,
    )?;
    call("group.create", json!({"name":"review ownership"}), a)?;
    let party = call("party.create", json!({"capacity":3}), b)?;
    call(
        "party.invite",
        json!({"party_id":party["party_id"],"player_id":1}),
        b,
    )?;
    call("party.accept", party, a)?;
    call("chat.mute", json!({"player_id":1}), c)?;
    Ok(Sample {
        owner,
        peer,
        other,
        profile,
        receipt,
        private,
        matches,
        group,
    })
}

fn shared(g: &Game, s: &Sample) -> Result<Value> {
    let who = token(&s.peer)?;
    let call = |op, body| g.call(op, body, Some(who), 200);
    let games = s
        .matches
        .iter()
        .map(|m| call("match.get", json!({"match_id":m["match_id"]})))
        .collect::<Result<Vec<_>>>()?;
    Ok(json!([
        call("wallet.get", json!({}))?,
        call("wallet.history", json!({}))?,
        call("inventory.history", json!({}))?,
        call("object.get", json!({"owner_id":2,"name":"peer"}))?,
        games,
        call("chat.list", s.group.clone())?,
        call("notification.list", json!({}))?,
    ]))
}

fn projections(plan: &Value) -> Result<()> {
    for name in ["friendships", "player_data"] {
        ensure!(plan["remove"][name] == 2, "wrong count for {name}");
    }
    for name in [
        "sessions",
        "object_receipts",
        "identity_links",
        "test_identity_proofs",
        "secret_rotations",
        "request_windows",
        "group_members",
    ] {
        ensure!(plan["remove"][name] == 1, "wrong planned removal of {name}");
    }
    ensure!(plan["retain"]["matches"] == 2, "wrong match count");
    for name in ["other_preferences", "wallet_ledger", "item_grants"] {
        ensure!(
            plan["retain"][name] == 1,
            "wrong planned retention of {name}"
        );
    }
    for name in ["group_members", "groups", "party_members", "chat_reports"] {
        ensure!(
            plan["owner_review"][name] == 1,
            "wrong ownership review for {name}"
        );
    }
    for key in ["copies", "monitoring"] {
        ensure!(
            plan[key].as_str().is_some_and(|s| !s.is_empty()),
            "incomplete plan"
        );
    }
    Ok(())
}

fn check_contents(s: &Sample, text: &str, plan: &Value, hashes: &str) -> Result<()> {
    let report = serde_json::to_string(plan)?;
    for private in [
        s.peer["name"].as_str().context("missing name")?,
        s.other["name"].as_str().context("missing name")?,
        s.owner["secret"].as_str().context("missing secret")?,
        s.peer["secret"].as_str().context("missing secret")?,
        token(&s.owner)?,
        token(&s.peer)?,
        token(&s.other)?,
        "peer message",
        "hidden save",
        "other group",
        "_hash",
        "studio",
        "admin.drain",
    ] {
        ensure!(
            !text.contains(private) && !report.contains(&serde_json::to_string(private)?),
            "private data in export or preview"
        );
    }
    ensure!(
        !text.contains("chat_reports")
            && !hashes.is_empty()
            && hashes.lines().all(|h| !text.contains(h)),
        "exported private records"
    );
    let rows = text
        .lines()
        .map(serde_json::from_str::<Value>)
        .collect::<serde_json::Result<Vec<_>>>()?;
    ensure!(
        rows.first().context("empty archive")?["account"]["name"] == s.owner["name"]
            && rows.last() == Some(&json!({"complete":true})),
        "wrong account or missing end marker"
    );
    let records = |key: &str| {
        rows.iter()
            .filter_map(|r| r.get(key))
            .cloned()
            .collect::<Vec<_>>()
    };
    let fields = |k: &str, f: &str| records(k).iter().map(|r| r[f].clone()).collect::<Vec<_>>();
    ensure!(
        fields("saves", "data") == [s.profile["data"].clone(), json!(["synth\n∆", 42])]
            && records("receipts").as_slice() == std::slice::from_ref(&s.receipt)
            && fields("identities", "provider") == [json!("test")],
        "missing saves, receipts or identities"
    );
    let notices = records("notifications");
    ensure!(
        !notices.is_empty()
            && notices.iter().all(|r| r.as_object().is_some_and(
                |m| m.len() == 3 && ["id", "kind", "unread"].iter().all(|k| m.contains_key(*k))
            ))
            && !records("party").is_empty()
            && fields("groups", "owner") == [false, true]
            && fields("messages", "body") == ["own message"],
        "social projection mismatch"
    );
    ensure!(
        fields("matches", "won") == [false, true]
            && records("balance") == [json!({"coins":10,"points":1})]
            && records("awards").len() == 1
            && fields("items", "item") == ["victory_pin"],
        "wrong match history or rewards"
    );
    Ok(())
}

fn check_archive(path: &Path, digest: &str, ok: bool) -> Result<()> {
    let r = output(
        Command::new(env::current_exe()?)
            .args(["player-data", "verify"])
            .arg(path)
            .arg(digest)
            .stdin(Stdio::null()),
        10,
    )?;
    ensure!(
        if ok {
            r.status.success() && r.stdout == b"Player archive OK\n" && r.stderr.is_empty()
        } else {
            r.status.code() == Some(1)
                && r.stdout.is_empty()
                && r.stderr == b"archive verification failed\n"
        },
        "unexpected player archive verification result"
    );
    Ok(())
}

fn cleanup_fixture(cluster: &Cluster, plan: &Value, fingerprint: &str, before: &str) -> Result<()> {
    // A physical clone also preserves session and proof tables omitted by dumps.
    cluster.sql(
        "postgres",
        "CREATE DATABASE cleanup_fixture OWNER keldryon TEMPLATE players",
    )?;
    let clients = Clients::Local(cluster);
    let sql = |statement: &str| clients.sql("cleanup_fixture", statement);
    ensure!(sql(fingerprint)? == before, "cleanup clone mismatch");
    let deletes = REMOVE
        .iter()
        .map(|(table, where_clause)| {
            format!(
                "DELETE FROM {table} WHERE {}",
                where_clause.replace("{id}", "1")
            )
        })
        .collect::<Vec<_>>()
        .join(";");
    let query = format!(
        "BEGIN;
        SET LOCAL search_path=pg_catalog,keldryon;
        {deletes};
        UPDATE accounts SET disabled=true,name='retired_test_1'
            WHERE id=1 AND (NOT disabled OR name<>'retired_test_1');
        COMMIT"
    );
    sql(&query)?;
    let cleaned = sql(fingerprint)?;
    ensure!(cleaned != before, "cleanup had no effect");
    sql(&query)?;
    ensure!(
        sql(fingerprint)? == cleaned && clients.sql("players", fingerprint)? == before,
        "repeated cleanup changed data or affected source"
    );
    let after = preview(clients, "cleanup_fixture", 1)?;
    ensure!(
        after["remove"]
            .as_object()
            .is_some_and(|m| !m.is_empty() && m.values().all(|v| v == 0))
            && after["retain"] == plan["retain"]
            && after["owner_review"] == plan["owner_review"],
        "cleanup differs from plan"
    );
    for table in [
        "wallet_ledger",
        "item_grants",
        "matches",
        "group_messages",
        "chat_reports",
        "incidents",
        "party_members",
    ] {
        let query = format!("SELECT row_to_json(t)::text FROM keldryon.{table} t ORDER BY 1");
        ensure!(
            sql(&query)? == clients.sql("players", &query)?,
            "cleanup changed {table}"
        );
    }
    ensure!(
        sql("SELECT sender_id,recipient_id FROM keldryon.friendships")? == "2|3"
            && sql("SELECT group_id,account_id FROM keldryon.group_members ORDER BY group_id")?
                == "1|2\n2|1"
            && sql("SELECT name,disabled FROM keldryon.accounts WHERE id=1")? == "retired_test_1|t",
        "wrong effects on peers or account"
    );
    Ok(())
}

pub(super) fn test(root: &Path) -> Result<()> {
    let cluster = new_cluster()?;
    let env = create_game(root, &cluster, "players")?;
    let clients = Clients::Local(&cluster);
    let sql = |query| clients.sql("players", query);
    let server = Game::start(&game::binary(root), &env)?;
    let s = seed(&server)?;
    let baseline = shared(&server, &s)?;
    let friends = |g: &Game| -> Result<Vec<Value>> {
        let data = g.call("friend.list", json!({}), Some(token(&s.peer)?), 200)?;
        Ok(data["players"]
            .as_array()
            .context("missing friend list")?
            .iter()
            .map(|p| p["id"].clone())
            .collect())
    };
    ensure!(
        baseline[0] == json!({"coins":10})
            && baseline[3] == s.private
            && baseline[4] == json!(s.matches)
            && baseline[5]["messages"]
                .as_array()
                .is_some_and(|m| m.len() == 2)
            && friends(&server)?.len() == 2,
        "invalid player fixture"
    );
    server.stop()?;
    sql(FIXTURE)?;
    // Read every table independently of the selected export and cleanup columns.
    let tables = sql("SELECT tablename FROM pg_tables WHERE schemaname='keldryon' ORDER BY 1")?;
    let fingerprint=tables.lines().map(|t|format!("SELECT '{t}',sha256(convert_to(coalesce(string_agg(s,'' ORDER BY s),''),'UTF8')) FROM (SELECT row_to_json(x)::text AS s FROM keldryon.{t} x) r")).collect::<Vec<_>>().join(" UNION ALL ");
    let before = sql(&fingerprint)?;
    let plan = preview(clients, "players", 1)?;
    projections(&plan)?;
    let path = cluster.path().join("one.jsonl");
    let checksum = export(root, clients, "players", 1, &path)?;
    let data = fs::read_to_string(&path)?;
    let second = cluster.path().join("two.jsonl");
    ensure!(
        export(root, clients, "players", 1, &second)? == checksum
            && checksum == sha256(File::open(&path)?)?
            && fs::read_to_string(second)? == data
            && sql(&fingerprint)? == before,
        "non-repeatable archive or source changed"
    );
    offline::private(&path.metadata()?, 0o600)?;
    let err = export(root, clients, "players", 2, &path)
        .err()
        .context("overwrote archive")?;
    ensure!(
        err.downcast_ref::<io::Error>()
            .is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
            && fs::read_to_string(&path)? == data,
        "unexpected collision handling"
    );
    let missing = cluster.path().join("missing");
    ensure!(
        export(root, clients, "players", 999, &missing).is_err() && !missing.try_exists()?,
        "exported unknown player"
    );
    check_archive(&path, &checksum, true)?;
    let damaged = cluster.path().join("changed.jsonl");
    offline::write(
        &damaged,
        data.replace("own message", "edit message").as_bytes(),
        0o600,
    )?;
    check_archive(&damaged, &checksum, false)?;
    check_contents(&s, &data, &plan, &sql(HASHES)?)?;
    cleanup_fixture(&cluster, &plan, &fingerprint, &before)?;
    let server = Game::start(&game::binary(root), &game_env(&cluster, "cleanup_fixture"))?;
    ensure!(
        server.call("auth.me", json!({}), Some(token(&s.owner)?), 401)?
            == json!({"error":"unauthorized"})
            && shared(&server, &s)? == baseline
            && friends(&server)? == [3],
        "cleanup changed peer or kept session active"
    );
    server.stop()?;
    cluster.close()?;
    println!(
        "Player data OK: repeatable private archive, read-only preview, two clone cleanups, peer records and results preserved"
    );
    Ok(())
}

const FIXTURE: &str = r#"
        INSERT INTO keldryon.identity_links(account_id,provider,subject_hash)
            VALUES (1,'test',sha256('synthetic'::bytea)),(2,'studio',sha256('peer'::bytea));
        INSERT INTO keldryon.test_identity_proofs(proof_hash,subject_hash)
            VALUES (sha256('proof'::bytea),sha256('synthetic'::bytea));
        INSERT INTO keldryon.secret_rotations(account_id,session_id,secret_hash)
            SELECT account_id,id,sha256('pending'::bytea) FROM keldryon.sessions WHERE account_id=1;
        INSERT INTO keldryon.incidents(operation_id,action,role,created_at,outcome)
            VALUES(gen_random_uuid(),'admin.drain','owner',1,'attempt');
        SELECT keldryon.take_request(1,240);
    "#;
const HASHES: &str = r#"
        SELECT encode(token_hash,'hex') FROM keldryon.sessions
        UNION ALL SELECT encode(secret_hash,'hex') FROM keldryon.account_secrets
        UNION ALL SELECT encode(subject_hash,'hex') FROM keldryon.identity_links
        UNION ALL SELECT encode(request_hash,'hex') FROM keldryon.object_receipts
    "#;
