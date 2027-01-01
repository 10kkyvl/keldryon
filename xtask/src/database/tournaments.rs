//! Hand-seeded brackets and expiry races against the actual game API.
use super::{competition::*, projects::race, recovery::token, *};
use crate::game::Game;
use serde_json::{Value, json};
use std::collections::BTreeSet;

fn enroll(g: &Game, p: &[Value]) -> Result<Value> {
    let owner = token(&p[0])?;
    let create = || get(g, "tournament.create", json!({"region":"test"}), owner);
    let key = create()?;
    ensure!(create()? == key, "duplicate tournament");
    for player in p.iter().rev() {
        ensure!(
            get(g, "tournament.join", key.clone(), token(player)?)? == key,
            "unexpected enrollment"
        );
    }
    Ok(key)
}

fn finish(g: &Game, m: &Value, first: &Value, second: &Value) -> Result<()> {
    let id = &m["match_id"];
    let players = [token(first)?, token(second)?];
    for t in players {
        get(g, "match.ready", json!({"match_id":id,"accept":true}), t)?;
    }
    let mut done = Value::Null;
    for (version, take) in [3, 2, 3, 2, 1, 1].into_iter().enumerate() {
        done = get(
            g,
            "match.move",
            json!({"match_id":id,"version":version,"take":take}),
            players[version % 2],
        )?;
    }
    ensure!(
        done["state"] == "finished" && done["winner_id"] == second["id"],
        "wrong winner"
    );
    Ok(())
}

fn slot(key: &Value, n: usize) -> Value {
    json!({"tournament_id":key["tournament_id"],"slot":n})
}

pub fn tournament_smoke(g: Game) -> Result<()> {
    let p = players::<5>(&g)?;
    let a = token(&p[0])?;
    let key = enroll(&g, &p[..4])?;
    get(&g, "tournament.start", key.clone(), a)?;
    let mut receipt = slot(&key, 2);
    let m = get(&g, "tournament.play", receipt.clone(), a)?;
    let invite = json!({"match_id":m["match_id"],"player_id":p[4]["id"]});
    get(&g, "spectator.invite", invite.clone(), a)?;
    ensure!(
        get(&g, "spectator.get", m.clone(), token(&p[4])?)?
            == json!({"state":"ready","version":0,"remaining":12}),
        "spectator mismatch"
    );
    get(&g, "spectator.revoke", invite, a)?;
    finish(&g, &m, &p[0], &p[3])?;
    receipt["match_id"] = m["match_id"].clone();
    ensure!(
        get(&g, "tournament.result", receipt, a)? == json!({"winner_id":p[3]["id"]})
            && get(&g, "tournament.get", key, a)?["state"] == "running"
            && rows(&get(&g, "season.top", json!({"limit":100}), a)?, "items")?
                .iter()
                .any(|x| x["account_id"] == p[3]["id"]),
        "wrong tournament result"
    );
    g.stop()?;
    println!("Tournament match, invited spectator and season OK");
    Ok(())
}

fn pair(g: &Game, key: &Value, p: &[Value], n: usize, left: usize, right: usize) -> Result<Value> {
    let first = &p[left - 1];
    let second = &p[right - 1];
    let t = [token(first)?, token(second)?];
    let before = get(g, "tournament.get", key.clone(), t[0])?;
    let item = rows(&before, "slots")?
        .iter()
        .find(|x| x["slot"] == n)
        .context("missing slot")?;
    ensure!(
        item["first_id"] == first["id"]
            && item["second_id"] == second["id"]
            && item["state"] == "pending",
        "unexpected bracket"
    );
    let mut receipt = slot(key, n);
    let matches = race(2, |i| get(g, "tournament.play", receipt.clone(), t[i]))?;
    ensure!(matches[0] == matches[1], "concurrent pair diverged");
    receipt["match_id"] = matches[0]["match_id"].clone();
    let mut forged = receipt.clone();
    forged["winner_id"] = first["id"].clone();
    g.call("tournament.result", receipt.clone(), Some(t[0]), 409)?;
    g.call("tournament.result", forged, Some(t[0]), 400)?;
    finish(g, &matches[0], first, second)?;
    let results = race(2, |i| get(g, "tournament.result", receipt.clone(), t[i]))?;
    ensure!(
        results
            .iter()
            .all(|r| *r == json!({"winner_id":second["id"]})),
        "inconsistent results"
    );
    Ok(receipt)
}

fn complete(db: &Competition, g: &Game, key: &Value, p: &[Value], seed: usize) -> Result<Value> {
    let state = get(g, "tournament.get", key.clone(), token(&p[0])?)?;
    ensure!(
        state["state"] == "finished" && state["winner_id"] == p[seed - 1]["id"],
        "unexpected tournament result"
    );
    let played = rows(&state, "slots")?
        .iter()
        .filter(|m| !m["match_id"].is_null())
        .collect::<Vec<_>>();
    ensure!(played.len() == p.len() - 1, "unexpected match count");
    let mut eliminated = BTreeSet::new();
    for m in played.iter().rev() {
        let left = m["first_id"].as_u64().context("missing first seed")?;
        let right = m["second_id"].as_u64().context("missing second seed")?;
        ensure!(
            m["state"] == "won" && !eliminated.contains(&right) && eliminated.insert(left),
            "eliminated player advanced"
        );
    }
    let expected = p
        .iter()
        .filter(|x| x["id"] != state["winner_id"])
        .map(|x| x["id"].as_u64().context("missing id"))
        .collect::<Result<BTreeSet<_>>>()?;
    ensure!(eliminated == expected, "wrong elimination order");
    let sql = format!(
        "SELECT count(*) FROM keldryon.wallet_ledger JOIN keldryon.tournament_slots USING(match_id) WHERE tournament_id={}",
        key["tournament_id"]
    );
    ensure!(
        db.sql(&sql)?.parse::<usize>()? == played.len(),
        "award count mismatch"
    );
    Ok(state)
}

const COUNT: &str = "SELECT count(*) FROM keldryon.matches";

fn five(db: &Competition) -> Result<()> {
    let g = db.start()?;
    let p = players::<5>(&g)?;
    let (a, b, c, d, e) = (
        token(&p[0])?,
        token(&p[1])?,
        token(&p[2])?,
        token(&p[3])?,
        token(&p[4])?,
    );
    let stranger = g.register()?;
    let key = enroll(&g, &p[..3])?;
    g.call("tournament.start", key.clone(), Some(b), 403)?;
    g.call("tournament.start", key.clone(), Some(a), 409)?;
    for t in [e, d] {
        get(&g, "tournament.join", key.clone(), t)?;
    }
    ensure!(
        get(&g, "tournament.get", key.clone(), e)?["state"] == "registration",
        "premature start"
    );
    get(&g, "tournament.start", key.clone(), a)?;
    let before = get(&g, "tournament.get", key.clone(), c)?;
    get(&g, "tournament.start", key.clone(), a)?;
    ensure!(
        get(&g, "tournament.get", key.clone(), a)? == before,
        "duplicate start"
    );
    g.call("tournament.get", key.clone(), Some(token(&stranger)?), 404)?;
    g.call("tournament.join", key.clone(), Some(token(&stranger)?), 409)?;
    let seed = p.iter().map(|x| x["id"].clone()).collect::<Vec<_>>();
    let slots = rows(&before, "slots")?
        .iter()
        .map(|s| json!([s["slot"], s["state"], s["winner_id"]]))
        .collect::<Vec<_>>();
    ensure!(
        before["players"] == json!(seed)
            && json!(slots)
                == json!([
                    [3, "pending", null],
                    [4, "bye", seed[0]],
                    [5, "pending", null],
                    [6, "bye", seed[1]],
                    [7, "bye", seed[2]]
                ]),
        "wrong opening bracket"
    );
    let pending = slot(&key, 5);
    g.call("tournament.play", pending.clone(), Some(a), 404)?;
    db.sql("UPDATE keldryon.budget_policy SET enabled=true")?;
    ensure!(
        g.call("tournament.play", pending.clone(), Some(e), 429)?
            == json!({"error":"capacity_full"})
            && db.sql(COUNT)? == "0",
        "capacity check failed"
    );
    db.sql("UPDATE keldryon.budget_policy SET enabled=false")?;
    let receipt = pair(&g, &key, &p, 5, 4, 5)?;
    g.call("tournament.result", receipt.clone(), Some(c), 404)?;
    let mut other = receipt.clone();
    other["slot"] = json!(3);
    g.call("tournament.result", other, Some(c), 404)?;
    g.stop()?;
    db.migrate()?;
    let g = db.start()?;
    ensure!(
        get(&g, "tournament.result", receipt.clone(), d)? == json!({"winner_id":seed[4]})
            && get(&g, "tournament.play", pending, d)? == json!({"match_id":receipt["match_id"]})
            && db.sql(COUNT)? == "1",
        "replayed match"
    );
    g.call("tournament.play", slot(&key, 2), Some(d), 404)?;
    for (n, left, right) in [(2, 1, 5), (3, 2, 3), (1, 5, 3)] {
        pair(&g, &key, &p, n, left, right)?;
    }
    let state = complete(db, &g, &key, &p, 3)?;
    ensure!(db.sql(COUNT)? == "4", "duplicate match");
    g.stop()?;
    let g = db.start()?;
    ensure!(
        get(&g, "tournament.get", key, e)? == state,
        "result changed after restart"
    );
    g.stop()
}

fn eight(db: &Competition) -> Result<()> {
    let g = db.start()?;
    let players = players::<8>(&g)?;
    let key = enroll(&g, &players)?;
    g.call(
        "tournament.join",
        key.clone(),
        Some(token(&g.register()?)?),
        409,
    )?;
    get(&g, "tournament.start", key.clone(), token(&players[0])?)?;
    for (n, left, right) in [
        (4, 1, 8),
        (5, 4, 5),
        (6, 2, 7),
        (7, 3, 6),
        (2, 8, 5),
        (3, 7, 6),
        (1, 5, 6),
    ] {
        pair(&g, &key, &players, n, left, right)?;
    }
    complete(db, &g, &key, &players, 6)?;
    ensure!(db.sql(COUNT)? == "11", "wrong tournament match count");
    g.stop()
}

fn absence(db: &Competition) -> Result<()> {
    let g = db.start()?;
    let p = players::<4>(&g)?;
    let (a, b, c, d) = (token(&p[0])?, token(&p[1])?, token(&p[2])?, token(&p[3])?);
    let key = enroll(&g, &p)?;
    get(&g, "tournament.start", key.clone(), a)?;
    let denial=db.while_blocked(
        format!("PERFORM id FROM keldryon.accounts WHERE id={} FOR UPDATE;",p[3]["id"]),
        format!("UPDATE keldryon.tournament_slots SET deadline=clock_timestamp() WHERE tournament_id={} AND slot=2;",key["tournament_id"]),
        ||g.call("tournament.play",slot(&key,2),Some(a),409))?;
    ensure!(
        denial == json!({"error":"conflict"}) && db.sql(COUNT)? == "11",
        "expired pair accepted"
    );
    let deadline = |m: &Value| {
        db.sql(&format!(
            "UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={}",
            m["match_id"]
        ))
    };
    let ready = |m: &Value| json!({"match_id":m["match_id"],"accept":true});
    let states = |s: &Value| -> Result<Vec<Value>> {
        Ok(rows(s, "slots")?
            .iter()
            .map(|slot| slot["state"].clone())
            .collect())
    };
    let mut request = slot(&key, 3);
    let m = get(&g, "tournament.play", request.clone(), b)?;
    deadline(&m)?;
    request["match_id"] = m["match_id"].clone();
    g.call("tournament.result", request, Some(b), 409)?;
    g.call("match.ready", ready(&m), Some(b), 409)?;
    let state = get(&g, "tournament.get", key.clone(), b)?;
    ensure!(
        state["state"] == "no_winner"
            && state["winner_id"].is_null()
            && states(&state)? == ["absent"; 3]
            && get(&g, "tournament.get", key, c)? == state,
        "absent players advanced"
    );
    let key = enroll(&g, &p)?;
    get(&g, "tournament.start", key.clone(), a)?;
    let m = get(&g, "tournament.play", slot(&key, 2), d)?;
    get(&g, "match.ready", ready(&m), d)?;
    deadline(&m)?;
    pair(&g, &key, &p, 3, 2, 3)?;
    let mut last = slot(&key, 1);
    let m = get(&g, "tournament.play", last.clone(), c)?;
    for who in [d, c] {
        get(&g, "match.ready", ready(&m), who)?;
    }
    deadline(&m)?;
    last["match_id"] = m["match_id"].clone();
    g.call("tournament.result", last, Some(c), 409)?;
    let state = get(&g, "tournament.get", key, b)?;
    ensure!(
        states(&state)? == ["walkover", "walkover", "won"]
            && state["winner_id"] == p[2]["id"]
            && get(&g, "wallet.get", json!({}), c)? == json!({"coins":10})
            && get(&g, "wallet.get", json!({}), d)? == json!({"coins":0}),
        "walkover or award mismatch"
    );
    g.stop()
}

pub fn tournaments(root: &Path, args: &[String]) -> Result<()> {
    let db = Competition::new(root, args)?;
    five(&db)?;
    eight(&db)?;
    absence(&db)?;
    tournament_smoke(db.start()?)?;
    db.cluster.close()?;
    println!("5/8-player brackets, restart, concurrent results, capacity, expiry and no-shows OK");
    Ok(())
}
