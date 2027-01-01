//! Exhaust the published Twelve Sparks move tree independently of the server.
use super::{
    competition::{Competition, get, players, rows},
    recovery::token,
};
use crate::game::Game;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    collections::BTreeSet,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

fn games(left: u8, prefix: &mut Vec<u8>, paths: &mut Vec<Vec<u8>>) {
    if left == 0 {
        paths.push(prefix.clone());
    }
    for take in 1..=left.min(3) {
        if left > 1 && prefix.last() == Some(&take) {
            continue;
        }
        prefix.push(take);
        games(left - take, prefix, paths);
        prefix.pop();
    }
}

fn timed(g: &Game, op: &str, body: Value, t: &str, seconds: Option<u64>) -> Result<Value> {
    // Server, database and test run on one host. Bound the deadline by the RPC
    // itself, matching the database's truncation to whole milliseconds.
    let start = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    let result = get(g, op, body, t)?;
    let end = SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis();
    if let Some(seconds) = seconds {
        let deadline = result["expires_at"].as_u64().context("missing deadline")?;
        let offset = u128::from(seconds) * 1000;
        ensure!(
            (start + offset..=end + offset).contains(&u128::from(deadline)),
            "Wrong deadline on {op} ({seconds} seconds)"
        );
    } else {
        ensure!(
            result.get("expires_at") == Some(&Value::Null),
            "Finished game has a deadline"
        );
    }
    Ok(result)
}

struct Duel<'a> {
    ids: [&'a Value; 2],
    tokens: [&'a str; 2],
}

impl Duel<'_> {
    fn play(&self, g: &Game, other: &Game, moves: &[u8], index: usize) -> Result<(Value, usize)> {
        let [a, b] = self.tokens;
        let turn = [60, 300][index % 2];
        let settings = json!({"region":"rules","turn_seconds":turn});
        let ticket = timed(other, "queue.join", settings.clone(), a, Some(300))?;
        ensure!(ticket["state"] == "queued");
        let pair = timed(g, "queue.join", settings, b, Some(30))?;
        ensure!(pair["state"] == "ready");
        let id = &pair["match_id"];
        let key = json!({"match_id":id});
        ensure!(
            get(
                other,
                "queue.cancel",
                json!({"queue_id":ticket["queue_id"]}),
                a
            )? == json!({"cancelled":false})
        );
        let ready = json!({"match_id":id,"accept":true});
        let [first, second] = if index.is_multiple_of(2) {
            [b, a]
        } else {
            [a, b]
        };
        let confirmation = get(g, "match.ready", ready.clone(), first)?;
        ensure!(
            confirmation["state"] == "ready"
                && get(g, "match.ready", ready.clone(), first)? == confirmation
        );
        ensure!(confirmation["expires_at"] == pair["expires_at"]);
        let mut state = timed(g, "match.ready", ready, second, Some(turn))?;
        ensure!(
            [&ticket, &pair, &state]
                .iter()
                .all(|v| v["turn_seconds"] == turn)
        );
        ensure!([&state["first_id"], &state["second_id"]] == self.ids);
        ensure!(state["state"] == "playing" && state["turn_id"] == *self.ids[0]);
        ensure!(state["version"] == 0 && state["remaining"] == 12);
        let mut denied = 0;
        let mut left = 12;
        for (version, &take) in moves.iter().enumerate() {
            let actor = self.tokens[version % 2];
            let peer = self.tokens[1 - version % 2];
            let body = |n: u8| json!({"match_id":id,"version":version,"take":n});
            let reject = |n: u8, state: &Value| -> Result<()> {
                ensure!(
                    g.call("match.move", body(n), Some(actor), 409)? == json!({"error":"conflict"})
                );
                ensure!(
                    get(other, "match.get", key.clone(), peer)? == *state,
                    "Rejected move changed state"
                );
                Ok(())
            };
            for bad in 1..=3 {
                if bad > left || (version > 0 && left > 1 && moves[version - 1] == bad) {
                    reject(bad, &state)?;
                    denied += 1;
                }
            }
            let done = version + 1 == moves.len();
            state = timed(g, "match.move", body(take), actor, (!done).then_some(turn))?;
            left -= take;
            ensure!(state["state"] == if done { "finished" } else { "playing" });
            ensure!(
                state["remaining"] == left
                    && state["last_take"] == take
                    && state["version"] == version + 1
            );
            ensure!(
                &state["turn_id"]
                    == if done {
                        &Value::Null
                    } else {
                        self.ids[1 - version % 2]
                    }
            );
            ensure!(
                &state["winner_id"]
                    == if done {
                        self.ids[version % 2]
                    } else {
                        &Value::Null
                    }
            );
            if done {
                reject(take, &state)?;
            }
        }
        Ok((id.clone(), denied))
    }

    fn reconcile(&self, g: &Game, wins: &[Vec<Value>; 2]) -> Result<()> {
        for (i, &t) in self.tokens.iter().enumerate() {
            let earned = wins[i].len();
            let other = wins[1 - i].len();
            let rank = if earned > other
                || (earned == other && self.ids[i].as_u64() < self.ids[1 - i].as_u64())
            {
                1
            } else {
                2
            };
            ensure!(
                get(g, "wallet.get", json!({}), t)? == json!({"coins":10*earned}),
                "Wrong balance"
            );
            ensure!(get(g, "leaderboard.me", json!({}), t)? == json!({"rank":rank,"score":earned}));
            let history = get(g, "inventory.history", json!({}), t)?;
            let grants = rows(&history, "grants")?;
            ensure!(
                grants.len() == 1
                    && grants[0]["match_id"] == wins[i][0]
                    && grants[0]["achievement"] == "first_win"
            );
            ensure!(
                get(g, "inventory.list", json!({}), t)?["items"]
                    == json!([{"item":"victory_pin","quantity":1}])
            );
            let mut expected = wins[i].iter().rev();
            let mut page = json!({"limit":7});
            loop {
                let response = get(g, "wallet.history", page.clone(), t)?;
                let entries = rows(&response, "items")?;
                let Some(last) = entries.last() else {
                    break;
                };
                ensure!(entries.len() <= 7);
                for row in entries {
                    ensure!(row["coins"] == 10 && row["points"] == 1);
                    ensure!(
                        Some(&row["match_id"]) == expected.next(),
                        "Awards do not match wins"
                    );
                }
                page["before"] = last["id"].clone();
            }
            ensure!(expected.next().is_none(), "Missing awards");
        }
        Ok(())
    }
}

pub fn rules(root: &Path, args: &[String]) -> Result<()> {
    let mut paths = Vec::new();
    games(12, &mut Vec::new(), &mut paths);
    ensure!(paths.len() == 72 && paths.iter().collect::<BTreeSet<_>>().len() == 72);
    ensure!(paths.iter().map(Vec::len).sum::<usize>() == 469);
    let db = Competition::new(root, args)?;
    let g = db.start()?;
    let other = db.start()?;
    let [a, b] = players(&g)?;
    let duel = Duel {
        ids: [&a["id"], &b["id"]],
        tokens: [token(&a)?, token(&b)?],
    };
    let mut wins = [Vec::new(), Vec::new()];
    let mut denied = 0;
    for (i, path) in paths.iter().enumerate() {
        let (id, count) = duel
            .play(&g, &other, path, i)
            .map_err(|e| anyhow::anyhow!("Game {i} failed: {e}"))?;
        wins[(path.len() - 1) % 2].push(id);
        denied += count;
    }
    other.stop()?;
    g.stop()?;
    ensure!(wins.each_ref().map(Vec::len) == [33, 39] && denied == 454);
    let restarted = db.start()?;
    duel.reconcile(&restarted, &wins)?;
    ensure!(db.sql("SELECT count(*) FROM keldryon.wallet_ledger")? == "72");
    ensure!(
        db.sql(
            "SELECT count(*) FROM keldryon.matches m
        JOIN keldryon.wallet_ledger w USING(match_id)
        WHERE m.winner_id=w.account_id AND w.coins=10 AND w.points=1"
        )? == "72"
    );
    restarted.stop()?;
    db.cluster.close()?;
    println!(
        "All 72 games, 469 legal moves, 454 illegal takes, 72 replays and awards after restart OK"
    );
    Ok(())
}
