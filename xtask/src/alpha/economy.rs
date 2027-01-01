use super::*;
use std::time::Instant;
use time::{OffsetDateTime, format_description::well_known::Rfc3339};

fn competing_awards(s: &Suite, id: u64, winner: u64, challenger: u64) -> Result<()> {
    // Release the first insert only after PostgreSQL sees the competing insert blocked.
    let hold=format!("DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '5 seconds';
        BEGIN
            IF NOT keldryon.award_match({winner}, {id}) THEN RAISE EXCEPTION 'Initial award failed'; END IF;
            PERFORM pg_advisory_xact_lock({id});
            WHILE NOT EXISTS (
                SELECT FROM pg_locks WHERE NOT granted AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'No competing insert'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
        END; $$;");
    thread::scope(|scope| -> Result<()> {
        let first = scope.spawn(|| s.sql(&hold));
        let deadline = Instant::now() + Duration::from_secs(5);
        while s.sql(&format!("SELECT pg_try_advisory_xact_lock({id})"))? == "t" {
            ensure!(
                !first.is_finished() && Instant::now() < deadline,
                "Initial award unavailable"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let second = s.sql(&format!("SELECT keldryon.award_match({challenger}, {id})"))?;
        first.join().map_err(|_| anyhow!("Award interrupted"))??;
        ensure!(second == if winner == challenger { "t" } else { "f" });
        Ok(())
    })
}

fn empty(g: &Game, t: &str) -> Result<()> {
    ensure!(rpc(g, "wallet.get", json!({}), t)? == json!({"coins":0}));
    ensure!(rpc(g, "wallet.history", json!({}), t)? == json!({"items":[]}));
    ensure!(rpc(g, "leaderboard.me", json!({}), t)? == json!({"rank":null,"score":0}));
    Ok(())
}
pub(super) fn run(s: &Suite, g: &Game) -> Result<()> {
    let [player, other] = players(g)?;
    let t = token(&player)?;
    empty(g, t)?;
    ensure!(array(&rpc(g, "leaderboard.top", json!({"limit":1}), t)?["items"])?.len() <= 1);
    for op in [
        "wallet.get",
        "wallet.history",
        "leaderboard.me",
        "leaderboard.top",
    ] {
        ensure!(g.call(op, json!({}), None, 401)? == json!({"error":"unauthorized"}));
        ensure!(
            deny(g, op, json!({"account_id":other["id"]}), t, 400)?
                == json!({"error":"invalid_input"})
        );
    }
    for op in ["wallet.history", "leaderboard.top"] {
        for limit in [json!(0), json!(101), json!(1.5), json!(true), Value::Null] {
            deny(g, op, json!({"limit":limit}), t, 400)?;
        }
    }
    for cursor in [json!(0), json!(-1), json!(1u64 << 53), Value::Null] {
        deny(g, "wallet.history", json!({"before":cursor}), t, 400)?;
    }
    deny(g, "wallet.award", json!({"match_id":1}), t, 404)?;
    deny(g, "leaderboard.submit", json!({"score":1}), t, 404)?;
    ensure!(rpc(g, "wallet.get", json!({}), t)? == json!({"coins":0}));

    let [player, other] = players(g)?;
    let (t, u) = (token(&player)?, token(&other)?);
    let (a, b) = (num(&player["id"])?, num(&other["id"])?);
    let id = 9_000_000_000_000_000;
    competing_awards(s, id, a, a)?;
    competing_awards(s, id + 1, a, b)?;
    let award = |p: u64, offset: u64| {
        s.sql(&format!(
            "SELECT keldryon.award_match({p}, {})",
            id + offset
        ))
    };
    ensure!(award(a, 0)? == "t" && award(b, 0)? == "f");
    s.sql(&format!(
        "BEGIN; SELECT keldryon.award_match({b}, {}); ROLLBACK",
        id + 2
    ))?;
    ensure!(rpc(g, "wallet.get", json!({}), t)? == json!({"coins":20}));
    empty(g, u)?;
    let history = rpc(g, "wallet.history", json!({}), t)?;
    let rows = array(&history["items"])?;
    ensure!(rows.len() == 2 && rows[0]["match_id"] == id + 1 && rows[1]["match_id"] == id);
    let format = regex::Regex::new(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d\.\d{1,6}Z$")?;
    for row in rows {
        ensure!(row["coins"] == 10 && row["points"] == 1);
        let date = row["created_at"].as_str().context("Missing timestamp")?;
        ensure!(
            format.is_match(date) && OffsetDateTime::parse(date, &Rfc3339).is_ok(),
            "Expected UTC"
        );
    }
    ensure!(rpc(g, "wallet.history", json!({"limit":1}), t)?["items"] == json!([rows[0]]));
    let cursor = json!({"before":rows[0]["id"]});
    ensure!(rpc(g, "wallet.history", cursor.clone(), t)?["items"] == json!([rows[1]]));
    ensure!(rpc(g, "wallet.history", cursor, u)?["items"] == json!([]));
    for n in [2, 3] {
        ensure!(award(b, n)? == "t");
    }
    let top = || rpc(g, "leaderboard.top", json!({"limit":100}), t);
    let entries = top()?;
    let place = rpc(g, "leaderboard.me", json!({}), t)?;
    let rank = usize::try_from(num(&place["rank"])?)?;
    ensure!(place["score"] == 2 && rank > 0);
    for (index, p) in [(rank, &player), (rank + 1, &other)] {
        ensure!(
            entries["items"][index - 1]
                == json!({"rank":index,"account_id":p["id"],"name":p["name"],"score":2})
        );
    }
    ensure!(award(b, 4)? == "t");
    ensure!(num(&rpc(g, "leaderboard.me", json!({}), u)?["rank"])? <= rank as u64);
    ensure!(rpc(g, "leaderboard.me", json!({}), t)? == json!({"rank":rank+1,"score":2}));
    s.sql(&format!(
        "UPDATE keldryon.accounts SET disabled=true WHERE id={b}"
    ))?;
    deny(g, "wallet.get", json!({}), u, 401)?;
    ensure!(rpc(g, "leaderboard.me", json!({}), t)? == place);
    ensure!(
        array(&top()?["items"])?
            .iter()
            .all(|r| r["account_id"] != b)
    );
    Ok(())
}
