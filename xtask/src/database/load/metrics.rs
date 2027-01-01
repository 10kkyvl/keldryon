//! Saturate the local pool and compare matched sequences with metrics on and off.
use super::super::{
    competition::players,
    recovery::{begin, finish},
};
use super::*;
use relay::Guest;
use std::collections::BTreeSet;

fn keys(tree: &Value) -> Result<BTreeSet<String>> {
    fn walk(tree: &Value, prefix: &str, out: &mut BTreeSet<String>) -> Result<()> {
        for (key, value) in tree.as_object().context("Metrics are not an object")? {
            let name = format!("{prefix}.{key}");
            if value.is_object() {
                walk(value, &name, out)?;
            } else {
                ensure!(value.is_u64() && out.insert(name), "Invalid metric");
            }
        }
        Ok(())
    }
    let mut names = BTreeSet::new();
    walk(tree, "", &mut names)?;
    Ok(names)
}

fn until(db: &Competition, query: &str, expected: &str) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(3);
    while db.sql(query)? != expected {
        ensure!(Instant::now() < deadline, "Missing advisory lock wait");
        thread::sleep(Duration::from_millis(5));
    }
    Ok(())
}

fn blocked(db: &Competition, g: &Game, accounts: &[Value; 8], admin: &str) -> Result<()> {
    // Start the ninth RPC only after PostgreSQL sees eight live transactions
    // waiting for the same lock, not after an arbitrary scheduler delay.
    let condition = "SELECT count(*) FROM pg_locks WHERE locktype='advisory' AND classid=384271 AND objid=5 AND NOT granted";
    thread::scope(|scope| {
        let lock = scope.spawn(|| {
            db.sql(&format!(
                "DO $$ DECLARE stop timestamptz := clock_timestamp()+interval '4 seconds';
            BEGIN PERFORM pg_advisory_xact_lock(384271,5);
            WHILE ({condition}) < 8 LOOP
                IF clock_timestamp()>stop THEN RAISE EXCEPTION 'Missing queue'; END IF;
                PERFORM pg_sleep(0.005);
            END LOOP;
            PERFORM pg_sleep(0.35); END $$"
            ))
        });
        until(db, "SELECT pg_try_advisory_xact_lock(384271,5)", "f")?;
        let jobs = accounts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                scope.spawn(move || {
                    get(
                        g,
                        "queue.join",
                        json!({"region":format!("region-{i}"),"turn_seconds":60}),
                        token(p)?,
                    )
                })
            })
            .collect::<Vec<_>>();
        until(db, condition, "8")?;
        let auth = scope.spawn(|| get(g, "auth.me", json!({}), token(&accounts[0])?));
        let deadline = Instant::now() + Duration::from_secs(1);
        loop {
            let stats = snapshot(g, admin, 200)?;
            if stats["pool_waiting"]
                .as_u64()
                .context("Missing pool queue")?
                > 0
            {
                ensure!(stats["pool_active"] == 8 && stats.get("project") == Some(&Value::Null));
                break;
            }
            ensure!(
                Instant::now() < deadline && !auth.is_finished(),
                "Missed pool queue"
            );
        }
        lock.join().map_err(|_| anyhow!("Lock thread aborted"))??;
        ensure!(
            auth.join().map_err(|_| anyhow!("Auth thread aborted"))??["id"] == accounts[0]["id"]
        );
        let mut tickets = Vec::new();
        for job in jobs {
            let ticket = job.join().map_err(|_| anyhow!("Queue thread aborted"))??;
            ensure!(ticket["state"] == "queued");
            tickets.push(ticket);
        }
        let waiting = snapshot(g, admin, 200)?;
        ensure!(waiting["project"]["waiting"] == 8);
        for (player, ticket) in accounts.iter().zip(tickets) {
            ensure!(
                get(
                    g,
                    "queue.cancel",
                    json!({"queue_id":ticket["queue_id"]}),
                    token(player)?
                )?["cancelled"]
                    == true
            );
        }
        let game_lock = waiting["game_lock"]["max_us"]
            .as_u64()
            .context("Missing lock time")?;
        let pool = waiting["pool"]["max_us"]
            .as_u64()
            .context("Missing pool time")?;
        ensure!(
            game_lock >= 300_000 && pool >= 150_000,
            "Waits were not recorded"
        );
        println!("Measured lock and pool waits (us) {game_lock} {pool}");
        Ok(())
    })
}

fn compare(db: &mut Competition, admin: &str, account: &Value) -> Result<()> {
    let mut samples = [Vec::new(), Vec::new()];
    let t = token(account)?;
    // Alternating matched workloads on the same database and account.
    for enabled in [0, 1, 1, 0, 0, 1] {
        db.env
            .insert("KELDRYON_METRICS".into(), enabled.to_string());
        let g = db.start()?;
        if enabled == 0 {
            snapshot(&g, admin, 404)?;
        }
        for _ in 0..30 {
            get(&g, "auth.me", json!({}), t)?;
        }
        for _ in 0..300 {
            let before = Instant::now();
            ensure!(get(&g, "auth.me", json!({}), t)?["id"] == account["id"]);
            samples[enabled].push(before.elapsed().as_nanos());
        }
        if enabled == 1 {
            ensure!(snapshot(&g, admin, 200)?["rpc"]["count"] == 330);
        }
        g.stop()?;
    }
    let mut medians = [0.; 2];
    for (enabled, series) in samples.iter_mut().enumerate() {
        let p99 = p99_ms(series);
        let n = series.len();
        let p50 = (series[n / 2 - 1] + series[n / 2]) as f64 / 2e6;
        medians[enabled] = p50;
        println!("metrics={enabled} samples={n} p50_ms={p50:.3} p99_ms={p99:.3}");
    }
    println!(
        "Median change: {:.2}%",
        (medians[1] / medians[0] - 1.) * 100.
    );
    Ok(())
}

pub fn metrics(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask metrics");
    let (mut db, admin) = project(root, true)?;
    let g = db.start()?;
    snapshot(&g, &nonce()?, 403)?;
    let initial = snapshot(&g, &admin, 200)?;
    ensure!(initial["rpc"]["count"] == 0);
    let accounts = players::<8>(&g)?;
    blocked(&db, &g, &accounts, &admin)?;
    let state = wait_empty(&g, &admin)?;
    ensure!(
        state["rpc"]["count"] == 25
            && state["pool"]["count"] == 25
            && state["game_lock"]["count"] == 16
    );
    ensure!(state["rpc_errors"] == 0);
    g.call("auth.me", json!({}), None, 401)?;
    ensure!(snapshot(&g, &admin, 200)?["rpc_errors"] == 1);
    for _ in 0..1000 {
        let mut guest = Guest::new(g.port)?;
        ensure!(guest.call(json!({"op":"create"}))?["event"] == "joined");
    }
    let state = wait_empty(&g, &admin)?;
    for name in ["peak_relay_events", "peak_relay_bytes"] {
        ensure!(state[name].as_u64().context("Missing relay peak")? > 0);
    }
    let names = keys(&state)?;
    ensure!(
        names == keys(&initial)? && names.len() < 40,
        "Unbounded metrics series"
    );
    let encoded = serde_json::to_vec(&state)?;
    // Keep the original budget, including spaces after JSON separators.
    let padding = encoded
        .iter()
        .filter(|&&b| matches!(b, b',' | b':'))
        .count();
    ensure!(encoded.len() + padding < 1500, "Oversized metrics snapshot");
    let (a, b) = (token(&accounts[0])?, token(&accounts[1])?);
    let started = begin(&g, a, b)?;
    let id = started["match_id"].as_u64().context("Missing match ID")?;
    ensure!(snapshot(&g, &admin, 200)?["project"]["playing"] == 1);
    db.sql(&format!(
        "UPDATE keldryon.match_leases SET expires_at=statement_timestamp() WHERE match_id={id}"
    ))?;
    let other = db.start()?;
    finish(&other, a, b, &started)?;
    other.stop()?;
    ensure!(snapshot(&g, &admin, 200)?["project"]["epoch_changes"] == 1);
    println!(
        "Fixed series after 1000 room IDs: {}; one lease epoch change",
        names.len()
    );
    g.stop()?;

    db.env.insert("KELDRYON_RATE_LIMITS".into(), "1".into());
    let limited = db.start()?;
    for _ in 0..6 {
        limited.register()?;
    }
    ensure!(
        limited.call("auth.register", json!({"name":"excess"}), None, 429)?
            == json!({"error":"rate_limited"})
    );
    ensure!(snapshot(&limited, &admin, 200)?["rate_limited"] == 1);
    limited.stop()?;
    db.env.remove("KELDRYON_RATE_LIMITS");
    compare(&mut db, &admin, &accounts[0])?;
    soak::test_limits()?;
    db.cluster.close()
}
