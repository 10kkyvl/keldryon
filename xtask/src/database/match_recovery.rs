//! Counter game recovery through six abrupt restarts and transaction rollbacks.
use super::{
    ROLE,
    arena_rejoin::{Local, Match},
    competition::{get, players},
    projects::{B, nonce},
    recovery::{rewards, token},
};
use crate::{
    game::{self, Env, Game},
    pg::Cluster,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{fs, path::Path};

const MOVES: [u64; 6] = [3, 2, 3, 2, 1, 1];

fn legacy(root: &Path, db: &Local<'_>) -> Result<()> {
    let sql = |q: &str| db.projects.sql("legacy", ROLE, q);
    db.projects.sql(
        "postgres",
        "bootstrap",
        "CREATE DATABASE legacy OWNER keldryon",
    )?;
    let mut migrations = fs::read_dir(root.join("migrations"))?
        .map(|e| e.map(|f| f.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    migrations.sort();
    for file in migrations {
        if file.extension().is_some_and(|x| x == "sql") {
            let n = file
                .file_name()
                .and_then(|x| x.to_str())
                .and_then(|s| s.get(..4))
                .context("Bad migration name")?
                .parse::<u32>()?;
            if n <= 18 {
                sql(&fs::read_to_string(file)?)?;
            }
        }
    }
    let t = nonce()?;
    let digest = Sha256::digest(t.as_bytes());
    sql(&format!(
        "INSERT INTO keldryon.accounts(name) VALUES ('one'),('two');
        INSERT INTO keldryon.sessions(account_id,token_hash) VALUES (2,decode('{digest:x}','hex'));
        INSERT INTO keldryon.matches(first_id,second_id,turn_seconds,first_ready,second_ready,
            version,remaining,last_take) VALUES (1,2,300,true,true,1,9,3);
        INSERT INTO keldryon.match_rules(match_id,ruleset) VALUES (1,'sparks');"
    ))?;
    let env = db.projects.game("legacy", ROLE)?;
    game::migrate(&db.binary, &env)?;
    let g = Game::start(&db.binary, &env)?;
    let step = get(
        &g,
        "match.move",
        json!({"match_id":1,"version":1,"take":2}),
        &t,
    )?;
    ensure!(step["remaining"] == 7 && step["turn_id"] == 1 && step["version"] == 2);
    g.stop()?;
    game::migrate(&db.binary, &env)?;
    ensure!(sql("SELECT body->>'version' FROM keldryon.match_snapshots")? == "1");
    ensure!(sql("SELECT version FROM keldryon.match_commands")? == "2");
    sql("DELETE FROM keldryon.match_snapshots")?;
    game::migrate(&db.binary, &env)?;
    ensure!(sql("SELECT count(*) FROM keldryon.match_snapshots")? == "0");
    let g = Game::start(&db.binary, &env)?;
    g.call("match.get", json!({"match_id":1}), Some(&t), 503)?;
    g.stop()
}

struct Secondary<'a> {
    db: &'a Local<'a>,
    env: Env,
}
impl Secondary<'_> {
    fn start(&self) -> Result<Game> {
        Game::start(&self.db.binary, &self.env)
    }
    fn sql(&self, q: &str) -> Result<String> {
        self.db.projects.sql("second", B, q)
    }
    fn committed(&self, id: u64) -> Result<String> {
        self.sql(&format!("SELECT jsonb_agg(to_jsonb(t) ORDER BY table_name, data::text) FROM (
          SELECT 'match' AS table_name, to_jsonb(m) AS data FROM keldryon.matches m WHERE match_id={id}
          UNION ALL SELECT 'lease',to_jsonb(l) FROM keldryon.match_leases l WHERE match_id={id}
          UNION ALL SELECT 'snapshot',to_jsonb(s) FROM keldryon.match_snapshots s WHERE match_id={id}
          UNION ALL SELECT 'command',to_jsonb(c) FROM keldryon.match_commands c WHERE match_id={id}
          UNION ALL SELECT 'award',to_jsonb(w) FROM keldryon.wallet_ledger w WHERE match_id={id}
          UNION ALL SELECT 'item',to_jsonb(i) FROM keldryon.item_grants i WHERE match_id={id}
        ) t"))
    }
    fn abort_after(
        &self,
        event: &str,
        table: &str,
        request: &impl Fn(u16) -> Result<Value>,
        id: u64,
    ) -> Result<()> {
        let before = self.committed(id)?;
        // A sequence increment survives rollback, proving this trigger ran.
        self.sql(&format!(
            "CREATE SEQUENCE fault;
            CREATE FUNCTION interrupt() RETURNS trigger LANGUAGE plpgsql AS $$
            BEGIN PERFORM nextval('fault'); RAISE EXCEPTION 'test rollback'; END $$;
            CREATE TRIGGER interrupt AFTER {event} ON keldryon.{table}
            FOR EACH ROW EXECUTE FUNCTION interrupt()"
        ))?;
        ensure!(request(503)? == json!({"error":"unavailable"}));
        ensure!(
            self.sql("SELECT is_called FROM fault")? == "t",
            "Missed trigger"
        );
        ensure!(self.committed(id)? == before, "Rollback left partial state");
        self.sql(&format!("DROP TRIGGER interrupt ON keldryon.{table}; DROP FUNCTION interrupt(); DROP SEQUENCE fault"))?;
        Ok(())
    }
    fn check_log(&self, state: &Value) -> Result<()> {
        let id = state["match_id"].as_u64().context("Missing match ID")?;
        let version = state["version"]
            .as_u64()
            .context("Missing counter version")? as usize;
        ensure!(version <= MOVES.len());
        let base = if state["state"] == "finished" {
            version
        } else {
            version - version % 4
        };
        let frame: Value = serde_json::from_str(&self.sql(&format!(
            "SELECT body FROM keldryon.match_snapshots WHERE match_id={id}"
        ))?)?;
        ensure!(
            frame["format"] == 1
                && frame["version"] == base
                && frame["remaining"] == 12 - MOVES[..base].iter().sum::<u64>()
        );
        ensure!(frame["winner_id"] == state["winner_id"]);
        let tail = self.sql(&format!(
            "SELECT version,body->>'actor',body->>'take'
            FROM keldryon.match_commands WHERE match_id={id} ORDER BY version"
        ))?;
        let actors = [&state["first_id"], &state["second_id"]];
        ensure!(
            tail.lines().eq((base..version).map(|i| format!(
                "{}|{}|{}",
                i + 1,
                actors[i % 2],
                MOVES[i]
            ))),
            "Command tail mismatch"
        );
        Ok(())
    }
}

fn compare(mut left: Value, mut right: Value) -> Result<()> {
    // Independent databases have different clocks. After each restart check
    // the exact deadline against the last state from that same database.
    left["expires_at"] = Value::Null;
    right["expires_at"] = Value::Null;
    ensure!(left == right, "Restored match diverged");
    Ok(())
}

fn interruptions(db: &Secondary<'_>, control: &Game) -> Result<()> {
    let reference = Match::new(control, "sparks")?;
    let id = reference.id;
    let g = db.start()?;
    let accounts = players::<2>(&g)?;
    let tokens = [token(&accounts[0])?, token(&accounts[1])?];
    let rule = json!({"region":"test","turn_seconds":60});
    get(&g, "queue.join", rule.clone(), tokens[0])?;
    ensure!(get(&g, "queue.join", rule, tokens[1])?["match_id"] == id);
    g.call(
        "match.get",
        reference.key(),
        Some(&reference.tokens[0]),
        401,
    )?;
    control.call("match.get", reference.key(), Some(tokens[1]), 401)?;
    let accept = json!({"match_id":id,"accept":true});
    get(&g, "match.ready", accept.clone(), tokens[0])?;
    let begin = |status| g.call("match.ready", accept.clone(), Some(tokens[1]), status);
    db.abort_after("INSERT", "match_snapshots", &begin, id)?;
    let mut state = begin(200)?;
    compare(
        state.clone(),
        get(control, "match.get", reference.key(), &reference.tokens[0])?,
    )?;
    db.check_log(&state)?;
    g.stop()?;
    let mut body = Value::Null;
    for (v, take) in MOVES.iter().enumerate() {
        body = json!({"match_id":id,"version":v,"take":take});
        let g = db.start()?;
        ensure!(
            get(&g, "match.get", reference.key(), tokens[0])? == state,
            "Acknowledged state lost"
        );
        let request = |status| g.call("match.move", body.clone(), Some(tokens[v % 2]), status);
        match v {
            0 => {
                db.abort_after("UPDATE", "matches", &request, id)?;
                db.abort_after("INSERT", "match_commands", &request, id)?;
            }
            3 => {
                db.abort_after("UPDATE", "match_snapshots", &request, id)?;
                db.abort_after("DELETE", "match_commands", &request, id)?;
                // A drifting projection must never become a trusted snapshot.
                let before = db.committed(id)?;
                db.sql(
                    "CREATE FUNCTION drift() RETURNS trigger LANGUAGE plpgsql AS $$
                    BEGIN NEW.remaining := NEW.remaining + 1; RETURN NEW; END $$;
                    CREATE TRIGGER drift BEFORE UPDATE ON keldryon.matches
                    FOR EACH ROW EXECUTE FUNCTION drift()",
                )?;
                ensure!(request(503)? == json!({"error":"unavailable"}));
                ensure!(db.committed(id)? == before, "Drift was committed");
                db.sql("DROP TRIGGER drift ON keldryon.matches; DROP FUNCTION drift()")?;
            }
            5 => {
                db.abort_after("INSERT", "wallet_ledger", &request, id)?;
                db.abort_after("INSERT", "item_grants", &request, id)?;
            }
            _ => (),
        }
        let expected = get(
            control,
            "match.move",
            body.clone(),
            &reference.tokens[v % 2],
        )?;
        state = request(200)?;
        compare(state.clone(), expected)?;
        db.check_log(&state)?;
        ensure!(get(&g, "match.route", reference.key(), tokens[0])?["epoch"] == v + 2);
        g.kill()?;
        // Only expire the lease. The separate failover drill measures real TTL.
        db.sql(&format!(
            "UPDATE keldryon.match_leases SET expires_at=now() WHERE match_id={id}"
        ))?;
    }
    let g = db.start()?;
    ensure!(state["winner_id"] == state["second_id"] && state["remaining"] == 0);
    ensure!(get(&g, "match.get", reference.key(), tokens[0])? == state);
    g.call("match.move", body, Some(tokens[1]), 409)?;
    rewards(&g, tokens[0], tokens[1], &[&state])?;
    for table in ["wallet_ledger", "item_grants"] {
        ensure!(
            db.sql(&format!(
                "SELECT count(*) FROM keldryon.{table} WHERE match_id={id}"
            ))? == "1"
        );
    }
    g.stop()
}

fn step(g: &Game, m: &Match, version: usize, take: u64) -> Result<Value> {
    get(
        g,
        "match.move",
        json!({"match_id":m.id,"version":version,"take":take}),
        &m.tokens[version % 2],
    )
}

fn corruption(db: &Secondary<'_>) -> Result<()> {
    let g = db.start()?;
    let m = Match::new(&g, "sparks")?;
    let id = m.id;
    let mut good = Value::Null;
    for (i, &take) in MOVES[..3].iter().enumerate() {
        good = step(&g, &m, i, take)?;
    }
    let healthy = Match::new(&g, "stride")?;
    g.stop()?;
    db.sql(&format!(
        "CREATE TABLE original AS SELECT * FROM keldryon.match_snapshots WHERE match_id={id};
            CREATE TABLE tail AS SELECT * FROM keldryon.match_commands WHERE match_id={id}"
    ))?;
    let faults=[
        format!("UPDATE keldryon.match_snapshots SET checksum=sha256('broken') WHERE match_id={id}"),
        format!("UPDATE keldryon.match_snapshots SET body=body || jsonb_build_object('format',2) WHERE match_id={id};
            UPDATE keldryon.match_snapshots SET checksum=sha256(convert_to(body::text,'UTF8')) WHERE match_id={id}"),
        format!("UPDATE keldryon.match_commands SET checksum=sha256('broken') WHERE match_id={id} AND version=1"),
        format!("UPDATE keldryon.match_commands SET body=body || jsonb_build_object('actor',0) WHERE match_id={id} AND version=2;
            UPDATE keldryon.match_commands SET checksum=sha256(convert_to(body::text,'UTF8')) WHERE match_id={id}"),
        format!("DELETE FROM keldryon.match_commands WHERE match_id={id} AND version=2"),
        format!("DELETE FROM keldryon.match_commands WHERE match_id={id} AND version=3"),
        format!("DELETE FROM keldryon.match_snapshots WHERE match_id={id}"),
        format!("UPDATE keldryon.match_rules SET revision=2 WHERE match_id={id}"),
        format!("UPDATE keldryon.matches SET remaining=5 WHERE match_id={id}")
    ];
    let body = json!({"match_id":id,"version":3,"take":2});
    for (i, fault) in faults.iter().enumerate() {
        db.sql(fault)?;
        let before = db.committed(id)?;
        let g = db.start()?;
        g.call("match.get", m.key(), Some(&healthy.tokens[0]), 404)?;
        g.call("match.move", body.clone(), Some(&healthy.tokens[0]), 404)?;
        g.call("match.get", m.key(), Some(&m.tokens[0]), 503)?;
        g.call("match.move", body.clone(), Some(&m.tokens[1]), 503)?;
        ensure!(db.committed(id)? == before, "Corrupt match changed");
        if i == 0 {
            step(&g, &healthy, 0, 3)?;
        }
        ensure!(get(&g, "match.get", healthy.key(), &healthy.tokens[1])?["remaining"] == 9);
        g.stop()?;
        db.sql(&format!(
            "UPDATE keldryon.match_rules SET revision=1 WHERE match_id={id};
                UPDATE keldryon.matches SET remaining=4 WHERE match_id={id};
                DELETE FROM keldryon.match_snapshots WHERE match_id={id};
                INSERT INTO keldryon.match_snapshots SELECT * FROM original;
                INSERT INTO keldryon.match_commands SELECT * FROM tail"
        ))?;
    }
    let old = db.start()?;
    let new = db.start()?;
    ensure!(get(&old, "match.get", m.key(), &m.tokens[0])? == good);
    step(&old, &m, 3, 2)?;
    db.sql(&format!(
        "UPDATE keldryon.match_leases SET expires_at=now() WHERE match_id={id}"
    ))?;
    step(&new, &m, 4, 1)?;
    let last = json!({"match_id":id,"version":5,"take":1});
    ensure!(
        old.call("match.move", last.clone(), Some(&m.tokens[1]), 409)?
            == json!({"error":"not_owner"})
    );
    let won = step(&new, &m, 5, 1)?;
    old.call("match.move", last, Some(&m.tokens[1]), 409)?;
    ensure!(get(&old, "match.get", m.key(), &m.tokens[0])? == won);
    ensure!(get(&new, "wallet.get", json!({}), &m.tokens[0])? == json!({"coins":0}));
    ensure!(get(&new, "wallet.get", json!({}), &m.tokens[1])? == json!({"coins":10}));
    ensure!(get(&new, "leaderboard.me", json!({}), &m.tokens[1])? == json!({"score":1,"rank":2}));
    ensure!(
        db.sql(&format!(
            "SELECT count(*) FROM keldryon.wallet_ledger WHERE match_id={id}"
        ))? == "1"
    );
    let mut result = Value::Null;
    for v in 1..4 {
        result = step(&new, &healthy, v, 3)?;
    }
    ensure!(result["winner_id"] == result["second_id"]);
    old.stop()?;
    new.stop()
}

fn retired(db: &Secondary<'_>) -> Result<()> {
    // Snapshot and rule pin agree on a revision absent from this server.
    let mut archive = Vec::new();
    let g = db.start()?;
    for n in [6, 2] {
        let m = Match::new(&g, "sparks")?;
        let id = m.id;
        for (i, &take) in MOVES[..n].iter().enumerate() {
            step(&g, &m, i, take)?;
        }
        if n == 2 {
            db.sql(&format!(
                "UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={id}"
            ))?;
        }
        let state = get(&g, "match.get", m.key(), &m.tokens[0])?;
        ensure!(state["state"] == if n == 2 { "expired" } else { "finished" });
        db.sql(&format!(
            "UPDATE keldryon.match_rules SET revision=999 WHERE match_id={id};
                UPDATE keldryon.match_snapshots SET body=body || jsonb_build_object('revision',999)
                    WHERE match_id={id};
                UPDATE keldryon.match_snapshots SET checksum=sha256(convert_to(body::text,'UTF8'))
                    WHERE match_id={id}"
        ))?;
        archive.push((m, state));
    }
    g.stop()?;
    let g = db.start()?;
    for (m, state) in archive {
        let id = m.id;
        let before = db.committed(id)?;
        ensure!(
            get(&g, "match.get", m.key(), &m.tokens[1])? == state,
            "Archived state changed"
        );
        g.call(
            "match.move",
            json!({"match_id":id,"version":state["version"],"take":1}),
            Some(&m.tokens[0]),
            409,
        )?;
        ensure!(db.committed(id)? == before, "Archived match changed");
        db.sql(&format!(
            "UPDATE keldryon.match_snapshots SET checksum=sha256('bad') WHERE match_id={id}"
        ))?;
        g.call("match.get", m.key(), Some(&m.tokens[0]), 503)?;
    }
    g.stop()
}

pub fn match_recovery(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask match-recovery");
    let cluster = Cluster::new()?;
    let db = Local::new(root, &cluster)?;
    let secondary = Secondary {
        db: &db,
        env: db.projects.game("second", B)?,
    };
    let control = db.start()?;
    interruptions(&secondary, &control)?;
    control.stop()?;
    corruption(&secondary)?;
    retired(&secondary)?;
    legacy(root, &db)?;
    drop(db);
    cluster.close()?;
    println!(
        "Counter recovery OK, isolated projects, bounded replay, legacy upgrade and one award"
    );
    Ok(())
}
