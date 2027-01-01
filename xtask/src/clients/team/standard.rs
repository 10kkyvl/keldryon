//! Distinguish an incomplete request from a committed move with a missing reply.
use super::*;
use crate::database::recovery;
use std::io::{Read, Write};

fn dropped(port: u16, body: &Value, player: &str, after_commit: bool) -> Result<()> {
    let bytes = serde_json::to_vec(body)?;
    let mut socket = crate::game::connect(port)?;
    write!(
        socket,
        "POST /v1/rpc/team.move HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nAuthorization: Bearer {player}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        bytes.len()
    )?;
    if after_commit {
        socket.write_all(&bytes)?;
        let mut head = [0u8];
        socket.read_exact(&mut head)?;
        ensure!(head[0] == b'H', "Missing reply after committed move");
    } else {
        socket.write_all(&bytes[..bytes.len() - 1])?;
    }
    Ok(())
}

pub(super) fn idle(g: &Game, players: &[String]) -> Result<()> {
    for p in players {
        ensure!(
            rpc(g, "team.current", json!({}), p)?
                == json!({"state":"idle","match_id":null,"queue_id":null,"expires_at":null}),
            "Player still busy"
        );
    }
    Ok(())
}

pub(super) fn sql(pg: &Cluster, query: &str) -> Result<String> {
    pg.sql_as("teams", USER, query)
}

pub(super) fn blocked(
    pg: &Cluster,
    member: &Value,
    advance: &str,
    request: impl FnOnce() -> Result<Value>,
) -> Result<Value> {
    crate::pg::while_blocked(
        |q| sql(pg, q),
        5,
        &format!(
            "PERFORM id FROM keldryon.accounts WHERE id={} FOR UPDATE;",
            member["id"]
        ),
        advance,
        request,
    )
}

pub(super) fn expire(queue: &Value) -> String {
    format!(
        "UPDATE keldryon.team_queue SET deadline=clock_timestamp() WHERE queue_id={};",
        queue["queue_id"]
    )
}
pub(super) fn expire_game(pg: &Cluster, key: &Value) -> Result<()> {
    sql(
        pg,
        &format!(
            "UPDATE keldryon.matches SET deadline=clock_timestamp() WHERE match_id={}",
            key["match_id"]
        ),
    )?;
    Ok(())
}

fn preflight(g: &Game, pg: &Cluster, teams: &mut Teams) -> Result<()> {
    let [a, b, c, d] = teams.seats()?;
    let left = teams.tickets[0].clone();
    let right = teams.tickets[1].clone();
    let party = json!({"party_id":left["party_id"]});
    let sql = |q: &str| sql(pg, q);
    g.call("team.join", left.clone(), Some(b), 403)?;
    g.call("team.join", add(&left, json!({"revision":1})), Some(a), 409)?;
    g.call(
        "team.join",
        add(&left, json!({"region":null})),
        Some(a),
        400,
    )?;
    rpc(g, "team.join", left.clone(), a)?;
    g.call(
        "queue.join",
        json!({"region":"test","turn_seconds":60}),
        Some(b),
        409,
    )?;
    rpc(
        g,
        "party.confirm",
        add(&party, json!({"revision":left["revision"],"ready":false})),
        b,
    )?;
    idle(g, &teams.tokens)?;
    g.call("team.join", left.clone(), Some(a), 409)?;
    ensure!(
        confirm(g, &teams.players[..2], "test")? == left,
        "Changed party revision"
    );
    let queue = rpc(g, "team.join", left.clone(), a)?;
    let queued = blocked(pg, &teams.players[1], &expire(&queue), || {
        rpc(g, "team.join", right.clone(), c)
    })?;
    ensure!(
        queued["state"] == "queued" && sql("SELECT count(*) FROM keldryon.matches")? == "0",
        "Expired ticket was paired"
    );
    cancel(g, &queued, d)?;
    idle(g, &teams.tokens)?;
    sql("UPDATE keldryon.budget_policy SET enabled=true")?;
    let queue = rpc(g, "team.join", left.clone(), a)?;
    ensure!(
        g.call("team.join", right.clone(), Some(c), 429)? == json!({"error":"capacity_full"})
            && rpc(g, "team.current", json!({}), b)? == queue
            && sql("SELECT count(*) FROM keldryon.matches")? == "0",
        "Denied pairing consumed ticket or match"
    );
    sql("UPDATE keldryon.budget_policy SET enabled=false")?;
    let key = json!({"match_id":rpc(g,"team.join",right,c)?["match_id"]});
    let ready = add(&key, json!({"accept":true}));
    g.call(
        "team.ready",
        add(&ready, json!({"region":"wrong"})),
        Some(a),
        409,
    )?;
    rpc(g, "team.ready", add(&ready, json!({"region":"test"})), a)?;
    for t in [b, c] {
        rpc(g, "team.ready", ready.clone(), t)?;
    }
    rpc(g, "party.leave", party.clone(), b)?;
    ensure!(
        rpc(g, "team.get", key, b)?["state"] == "declined",
        "Leaving party did not cancel readiness"
    );
    g.call("team.ready", ready, Some(d), 409)?;
    idle(g, &teams.tokens)?;
    rpc(
        g,
        "party.invite",
        add(&party, json!({"player_id":teams.players[1]["id"]})),
        a,
    )?;
    rpc(g, "party.accept", party, b)?;
    let updated = confirm(g, &teams.players[..2], "test")?;
    g.call("team.join", left, Some(a), 409)?;
    teams.tickets[0] = updated;
    let [a, _, c, d] = teams.seats()?;
    let key = teams.pair(g)?;
    ensure!(
        rpc(g, "team.ready", add(&key, json!({"accept":false})), d)?["state"] == "declined",
        "Decline ignored"
    );
    idle(g, &teams.tokens)?;
    let key = teams.pair(g)?;
    teams.accept(g, &key)?;
    expire_game(pg, &key)?;
    g.call("team.move", movement(&key, 0, 2), Some(a), 409)?;
    ensure!(
        rpc(g, "team.get", key, c)?["state"] == "expired",
        "Deadline ignored"
    );
    idle(g, &teams.tokens)?;
    for t in &teams.tokens {
        ensure!(
            rpc(g, "team.history", json!({}), t)? == json!({"items":[]})
                && rpc(g, "wallet.get", json!({}), t)? == json!({"coins":0}),
            "Declined game changed history or balance"
        );
    }
    Ok(())
}

fn reconcile(g: &Game, teams: &Teams, key: &Value, wins: &[Value]) -> Result<()> {
    for (i, t) in teams.tokens.iter().enumerate() {
        let result = rpc(g, "team.get", key.clone(), t)?;
        ensure!(
            result["state"] == "finished"
                && result["version"] == 4
                && result["winner_team"] == 2
                && result["expires_at"].is_null(),
            "Wrong team result"
        );
        let expected:Vec<_>=wins.iter().rev().map(|id|json!({"match_id":id,"ruleset":"relay","revision":1,"team":i/2+1,"winner_team":2,"won":i>=2})).collect();
        ensure!(
            rpc(g, "team.history", json!({}), t)?["items"] == json!(expected),
            "Inconsistent full history"
        );
        let page = rpc(
            g,
            "team.history",
            json!({"before":key["match_id"],"limit":1}),
            t,
        )?;
        ensure!(
            page["items"] == json!(&expected[1..]),
            "Incorrect history page"
        );
        let earned = if i >= 2 { wins } else { &[] };
        ensure!(
            rpc(g, "wallet.get", json!({}), t)? == json!({"coins":10*earned.len()}),
            "Incorrect balance"
        );
        let rank = if earned.is_empty() {
            Value::Null
        } else {
            json!(i - 1)
        };
        ensure!(
            rpc(g, "leaderboard.me", json!({}), t)? == json!({"rank":rank,"score":earned.len()}),
            "Incorrect ranking"
        );
        let history = rpc(g, "wallet.history", json!({}), t)?;
        let ledger = history["items"].as_array().context("Missing ledger")?;
        ensure!(
            ledger.len() == earned.len()
                && ledger
                    .iter()
                    .zip(earned.iter().rev())
                    .all(|(r, id)| r["match_id"] == *id && r["coins"] == 10 && r["points"] == 1),
            "Incorrect team ledger"
        );
        let grants = rpc(g, "inventory.history", json!({}), t)?;
        let grants = grants["grants"].as_array().context("Missing item grants")?;
        ensure!(
            grants.len() == earned.len().min(1)
                && grants.first().map(|v| &v["match_id"]) == earned.first(),
            "Incorrect grant history"
        );
        let expected = if earned.is_empty() {
            json!([])
        } else {
            json!([{"item":"victory_pin","quantity":1}])
        };
        ensure!(
            rpc(g, "inventory.list", json!({}), t)?["items"] == expected,
            "Wrong inventory"
        );
    }
    idle(g, &teams.tokens)
}

pub(super) fn exercise(bin: &Path, env: &Env, pg: &Cluster) -> Result<()> {
    let sql = |q: &str| sql(pg, q);
    let g = Game::start(bin, env)?;
    let mut teams = Teams::new(&g, 2)?;
    preflight(&g, pg, &mut teams)?;
    let key = teams.pair(&g)?;
    let [a, b, c, d] = teams.seats()?;
    let outsider = g.register()?;
    let external = Some(token(&outsider)?);
    let ready = add(&key, json!({"accept":true}));
    g.call("team.get", key.clone(), external, 404)?;
    g.call("team.ready", ready.clone(), external, 404)?;
    g.call("match.get", key.clone(), Some(a), 404)?;
    g.call("match.ready", ready, Some(a), 409)?;
    let state = teams.accept(&g, &key)?;
    let seats: Vec<_> = teams
        .players
        .iter()
        .enumerate()
        .map(|(i, p)| json!({"account_id":p["id"],"team":i/2+1,"ready":true}))
        .collect();
    ensure!(state["seats"] == json!(seats), "Wrong seat identities");
    let first = movement(&key, 0, 1);
    g.call("team.move", first.clone(), external, 404)?;
    g.call("team.move", first.clone(), Some(b), 409)?;
    g.call("team.move", movement(&key, 0, 3), Some(a), 409)?;
    g.call(
        "match.move",
        add(&key, json!({"version":0,"take":1})),
        Some(a),
        409,
    )?;
    g.call(
        "queue.join",
        json!({"region":"test","turn_seconds":60}),
        Some(d),
        409,
    )?;
    ensure!(
        rpc(&g, "team.get", key.clone(), b)? == state,
        "Invalid move changed state"
    );
    let attempts = race(|| g.call_any("team.move", first.clone(), Some(a), &[200, 409]))?;
    ensure!(
        attempts.iter().filter(|r| r["version"] == 1).count() == 1
            && attempts.contains(&json!({"error":"conflict"})),
        "Duplicate first move"
    );
    let saved = rpc(&g, "team.get", key.clone(), d)?;
    ensure!(
        saved["board"] == json!({"scores":[1,0],"next":2}),
        "Wrong first move"
    );
    dropped(g.port, &movement(&key, 1, 2), c, false)?;
    rpc(&g, "auth.logout", json!({}), c)?;
    g.call("team.get", key.clone(), Some(c), 401)?;
    g.stop()?;
    let g = Game::start(bin, env)?;
    let fresh = recovery::sign_in(&g, &teams.players[2])?;
    teams.tokens[2] = token(&fresh)?.to_owned();
    let [_, b, c, d] = teams.seats()?;
    ensure!(
        rpc(&g, "team.get", key.clone(), c)? == saved,
        "Incomplete move persisted"
    );
    rpc(&g, "team.move", movement(&key, 1, 2), c)?;
    let before = rpc(&g, "team.move", movement(&key, 2, 1), b)?;
    ensure!(
        before["board"] == json!({"scores":[2,2],"next":3}),
        "Unexpected state before finish"
    );
    let finish = movement(&key, 3, 2);
    sql(&format!(
        "ALTER TABLE keldryon.item_grants ADD CONSTRAINT reject_last CHECK(account_id<>{}) NOT VALID",
        teams.players[3]["id"]
    ))?;
    g.call("team.move", finish.clone(), Some(d), 400)?;
    sql("ALTER TABLE keldryon.item_grants DROP CONSTRAINT reject_last")?;
    ensure!(
        rpc(&g, "team.get", key.clone(), c)? == before,
        "Failed award retained the move"
    );
    for table in ["wallet_ledger", "item_grants"] {
        ensure!(
            sql(&format!("SELECT count(*) FROM keldryon.{table}"))? == "0",
            "Partial award persisted"
        );
    }
    ensure!(
        sql("SELECT count(*) FROM keldryon.team_seats WHERE won IS NOT NULL")? == "0",
        "Winner flag persisted after rollback"
    );
    dropped(g.port, &finish, d, true)?;
    ensure!(
        sql("SELECT count(*) FROM keldryon.wallet_ledger")? == "2",
        "Missing committed rewards"
    );
    g.stop()?;
    migrate(bin, env)?;
    let g = Game::start(bin, env)?;
    g.call("team.move", finish, Some(d), 409)?;
    let mut wins = vec![key["match_id"].clone()];
    reconcile(&g, &teams, &key, &wins)?;
    for (i, expected) in [(0, "f"), (2, "t")] {
        ensure!(
            sql(&format!(
                "SELECT keldryon.award_match({},{})",
                teams.players[i]["id"], wins[0]
            ))? == expected,
            "Incorrect replayed award"
        );
    }
    let second = teams.pair(&g)?;
    teams.accept(&g, &second)?;
    rpc(
        &g,
        "party.leave",
        json!({"party_id":teams.tickets[1]["party_id"]}),
        d,
    )?;
    for (i, seat) in [0, 2, 1, 3].into_iter().enumerate() {
        rpc(
            &g,
            "team.move",
            movement(&second, i, 1 + i % 2),
            &teams.tokens[seat],
        )?;
    }
    wins.push(second["match_id"].clone());
    reconcile(&g, &teams, &second, &wins)?;
    ensure!(
        sql("SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger")? == "4|40|4"
            && sql("SELECT count(*) FROM keldryon.item_grants")? == "2",
        "Incorrect durable totals"
    );
    let duel = recovery::begin(&g, &teams.tokens[0], d)?;
    recovery::finish(&g, &teams.tokens[0], d, &duel)?;
    ensure!(
        rpc(&g, "wallet.get", json!({}), d)? == json!({"coins":30})
            && rpc(&g, "inventory.history", json!({}), d)?["grants"]
                .as_array()
                .is_some_and(|grants| grants.len() == 1),
        "Duel changed previous grants"
    );
    g.stop()
}
