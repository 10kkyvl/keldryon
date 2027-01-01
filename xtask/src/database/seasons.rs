//! Close UTC months from real wins with controlled finish timestamps.
use super::{
    competition::*,
    projects::race,
    recovery::{begin, play, token},
    *,
};
use crate::game::Game;
use serde_json::{Value, json};
use std::collections::BTreeMap;

fn wallet(g: &Game, t: &str) -> Result<[Value; 3]> {
    Ok([
        get(g, "wallet.get", json!({}), t)?,
        get(g, "wallet.history", json!({}), t)?,
        get(g, "leaderboard.me", json!({}), t)?,
    ])
}

pub fn seasons(root: &Path, args: &[String]) -> Result<()> {
    let db = Competition::new(root, args)?;
    let g = db.start()?;
    let p = players::<4>(&g)?;
    let (a, b, c, d) = (token(&p[0])?, token(&p[1])?, token(&p[2])?, token(&p[3])?);
    let top = "season.top";
    g.call(top, json!({}), None, 401)?;
    for month in [
        Value::Null,
        json!("2020-13"),
        json!("9999-01"),
        json!("2020-2"),
        json!("2020-00"),
        json!(2020),
    ] {
        g.call(top, json!({"month":month}), Some(a), 400)?;
    }
    for bad in [
        json!({"after":-1}),
        json!({"limit":null}),
        json!({"after":null}),
        json!({"limit":101}),
    ] {
        g.call(top, bad, Some(a), 400)?;
    }
    ensure!(
        get(&g, top, json!({}), a)?["items"] == json!([]),
        "nonempty season"
    );
    let times = [
        "2020-02-01T00:00:00Z",
        "2020-02-29T23:59:59.999999Z",
        "2020-03-01T00:00:00Z",
        "2020-03-01T00:00:00.000001Z",
        "2020-03-15T12:00:00Z",
    ];
    let mut finishes = BTreeMap::new();
    for (opponent, instant) in [b, c, c, b, d].into_iter().zip(times) {
        let result = play(&g, a, opponent)?;
        let id = result["match_id"].as_u64().context("missing match ID")?;
        ensure!(finishes.insert(id, instant).is_none(), "repeated match");
    }
    let ranks = [2, 2, 1]
        .into_iter()
        .enumerate()
        .map(|(i, score)| json!({"rank":i+1,"account_id":p[i+1]["id"],"score":score}))
        .collect::<Vec<_>>();
    ensure!(
        get(&g, top, json!({}), a)?["items"] == json!(ranks),
        "wrong current standings"
    );
    for (id, instant) in &finishes {
        db.sql(&format!(
            "UPDATE keldryon.match_finishes SET finished_at='{instant}' WHERE match_id={id}"
        ))?;
    }
    db.sql(&format!(
        "UPDATE keldryon.accounts SET disabled=true WHERE id={}",
        p[3]["id"]
    ))?;
    db.sql("ALTER DATABASE competition SET timezone='Pacific/Auckland'")?;
    let saved_wallet = wallet(&g, b)?;
    ensure!(
        saved_wallet[0] == json!({"coins":20})
            && saved_wallet[2] == json!({"rank":1,"score":2})
            && rows(&saved_wallet[1], "items")?.len() == 2,
        "unexpected wallet"
    );
    g.stop()?;

    // Reconstruct ranks from the journal and the UTC fixture independently.
    let ledger: Vec<Value> = serde_json::from_str(
        &db.sql("SELECT json_agg(row_to_json(w)) FROM keldryon.wallet_ledger w")?,
    )?;
    ensure!(ledger.len() == 5, "wrong ledger length");
    let g = db.start()?;
    let mut saved = Vec::new();
    for (month, end) in [("2020-02", "2020-03"), ("2020-03", "2020-04")] {
        let mut scores = BTreeMap::<u64, u64>::new();
        for row in &ledger {
            let stamp = finishes
                .get(&row["match_id"].as_u64().context("missing ledger match")?)
                .context("unknown match")?;
            if stamp.starts_with(month) && row["account_id"] != p[3]["id"] {
                *scores
                    .entry(row["account_id"].as_u64().context("missing player")?)
                    .or_default() += row["points"].as_u64().context("missing score")?;
            }
        }
        let mut sorted = scores.into_iter().collect::<Vec<_>>();
        sorted.sort_by_key(|&(id, score)| (std::cmp::Reverse(score), id));
        let items = sorted
            .iter()
            .enumerate()
            .map(|(i, (id, score))| json!({"rank":i+1,"account_id":id,"score":score}))
            .collect::<Vec<_>>();
        ensure!(
            items.len() == 2 && items.iter().all(|r| r["score"] == 1),
            "incorrect scores"
        );
        let expected = json!({"starts_at":format!("{month}-01T00:00:00Z"),"ends_at":format!("{end}-01T00:00:00Z"),"closed":true,"items":items});
        let responses = race(2, |i| get(&g, top, json!({"month":month}), [a, c][i]))?;
        ensure!(
            responses.iter().all(|r| r == &expected)
                && get(&g, top, json!({"month":month,"after":1,"limit":1}), a)?["items"]
                    == json!(&items[1..]),
            "closing or pagination failed"
        );
        saved.push((month, expected));
    }
    let fresh = get(&g, top, json!({}), a)?;
    ensure!(
        fresh["closed"] == false && fresh["items"] == json!([]),
        "wrong current season"
    );
    db.sql(&format!(
        "UPDATE keldryon.accounts SET disabled=(id={})",
        p[2]["id"]
    ))?;
    g.stop()?;
    db.migrate()?;
    let g = db.start()?;
    for (month, snapshot) in saved {
        ensure!(
            get(&g, top, json!({"month":month}), a)? == snapshot,
            "changed closed ranks"
        );
    }
    let count = |table: &str| db.sql(&format!("SELECT count(*) FROM keldryon.{table}"));
    ensure!(
        wallet(&g, b)? == saved_wallet
            && count("season_results")? == "4"
            && count("wallet_ledger")? == "5",
        "restart changed wallet or season results"
    );
    let id = begin(&g, a, b)?["match_id"]
        .as_u64()
        .context("missing match")?;
    let mut before = Value::Null;
    for (i, take) in [2, 3, 1].into_iter().enumerate() {
        before = get(
            &g,
            "match.move",
            json!({"match_id":id,"version":i+1,"take":take}),
            [b, a][i % 2],
        )?;
    }
    let last = json!({"match_id":id,"version":4,"take":3});
    let month = "date_trunc('month', statement_timestamp() AT TIME ZONE 'UTC')::date";
    let denied = db.while_blocked(
        format!("PERFORM match_id FROM keldryon.match_leases WHERE match_id={id} FOR UPDATE;"),
        format!("INSERT INTO keldryon.closed_seasons VALUES ({month});"),
        || g.call("match.move", last.clone(), Some(a), 409),
    )?;
    ensure!(
        denied == json!({"error":"conflict"})
            && get(&g, "match.get", json!({"match_id":id}), a)? == before
            && count("wallet_ledger")? == "5"
            && count("match_finishes")? == "5",
        "closed season accepted win"
    );
    db.sql(&format!(
        "DELETE FROM keldryon.closed_seasons WHERE month={month}"
    ))?;
    ensure!(
        get(&g, "match.move", last, a)?["state"] == "finished"
            && get(&g, top, json!({}), a)?["items"]
                == json!([{"rank":1,"account_id":p[0]["id"],"score":1}]),
        "win after reopened season failed"
    );
    g.stop()?;
    db.cluster.close()?;
    println!("UTC boundary, ledger reconciliation, closed ranks, restart and wallets OK");
    Ok(())
}
