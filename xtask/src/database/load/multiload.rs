//! Measure local writes and cross-node reads separately in three fresh clusters.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const PHASES: [(&str, usize, usize); 4] = [
    ("warmup", 8, 2),
    ("steady", 2, 48),
    ("peak", 8, 12),
    ("recovery", 2, 48),
];
const LIMIT_NS: u128 = 50_000_000;

#[derive(Default)]
struct Samples {
    writes: Vec<u128>,
    reads: Vec<u128>,
}

fn play(
    index: usize,
    nodes: [&Game; 2],
    accounts: &[Value; 2],
    ready: &Gate,
    completed: &AtomicUsize,
) -> Result<Samples> {
    let (owner, peer) = (nodes[index % 2], nodes[1 - index % 2]);
    let [a, b] = accounts;
    let tokens = [token(a)?, token(b)?];
    let settings = json!({"region":format!("local-{index}"),"turn_seconds":300});
    ensure!(get(owner, "queue.join", settings.clone(), tokens[0])?["state"] == "queued");
    let ticket = get(owner, "queue.join", settings, tokens[1])?;
    let id = &ticket["match_id"];
    let key = json!({"match_id":id});
    let accept = json!({"match_id":id,"accept":true});
    ensure!(get(owner, "match.ready", accept.clone(), tokens[0])?["state"] == "ready");
    let start = get(owner, "match.ready", accept, tokens[1])?;
    let mut deadline = start["expires_at"].as_u64().context("Missing deadline")?;
    ensure!(deadline > 0);
    ensure!(
        start
            == json!({"match_id":id,"first_id":a["id"],"second_id":b["id"],"first_ready":true,"second_ready":true,"turn_seconds":300,"state":"playing","expires_at":deadline,"turn_id":a["id"],"version":0,"remaining":12,"last_take":0,"winner_id":null}),
        "Unexpected start"
    );
    let mut route = get(owner, "match.route", key.clone(), tokens[0])?;
    let remote = get(peer, "match.route", key.clone(), tokens[1])?;
    ensure!(
        route["owner"] == route["node"] && route["node"] != remote["node"] && route["epoch"] == 1
    );
    route["node"] = remote["node"].clone();
    ensure!(route == remote, "Inconsistent route");

    // All matches in the batch must be live before any of them can finish.
    ready.wait()?;
    let mut samples = Samples::default();
    let mut remaining = 12;
    let mut expected = start;
    for (version, take) in MOVES.into_iter().enumerate() {
        let (actor, other) = (version % 2, 1 - version % 2);
        let body = json!({"match_id":id,"version":version,"take":take});
        remaining -= take;
        let begin = Instant::now();
        let saved = get(owner, "match.move", body, tokens[actor])?;
        if remaining > 0 {
            let next = saved["expires_at"]
                .as_u64()
                .context("Missing new deadline")?;
            ensure!(next >= deadline);
            deadline = next;
        }
        expected["version"] = (version + 1).into();
        expected["remaining"] = remaining.into();
        expected["last_take"] = take.into();
        expected["state"] = if remaining > 0 { "playing" } else { "finished" }.into();
        expected["turn_id"] = if remaining > 0 {
            accounts[other]["id"].clone()
        } else {
            Value::Null
        };
        expected["winner_id"] = if remaining > 0 {
            Value::Null
        } else {
            accounts[actor]["id"].clone()
        };
        expected["expires_at"] = if remaining > 0 {
            deadline.into()
        } else {
            Value::Null
        };
        ensure!(saved == expected, "Incorrect match state");
        samples.writes.push(begin.elapsed().as_nanos());
        completed.fetch_add(1, Ordering::Relaxed);

        let begin = Instant::now();
        ensure!(
            get(peer, "match.get", key.clone(), tokens[other])? == saved,
            "Stale peer read"
        );
        samples.reads.push(begin.elapsed().as_nanos());
        completed.fetch_add(1, Ordering::Relaxed);
    }
    Ok(samples)
}

fn phase(
    name: &str,
    clients: usize,
    rounds: usize,
    nodes: [&Game; 2],
    players: &[[Value; 2]],
) -> Result<u128> {
    let completed = AtomicUsize::new(0);
    let begin = Instant::now();
    let result = (|| -> Result<Samples> {
        let mut all = Samples::default();
        for _ in 0..rounds {
            let gate = Gate::new(clients, 8);
            thread::scope(|scope| -> Result<()> {
                let (gate, done) = (&gate, &completed);
                let jobs = players
                    .iter()
                    .take(clients)
                    .enumerate()
                    .map(|(i, p)| scope.spawn(move || play(i, nodes, p, gate, done)))
                    .collect::<Vec<_>>();
                for job in jobs {
                    let samples = job.join().map_err(|_| anyhow!("Worker aborted"))??;
                    all.writes.extend(samples.writes);
                    all.reads.extend(samples.reads);
                }
                Ok(())
            })?;
        }
        ensure!(
            all.writes.len() == clients * rounds * MOVES.len()
                && all.reads.len() == all.writes.len()
        );
        Ok(all)
    })();
    let count = completed.load(Ordering::Relaxed);
    let Ok(mut samples) = result else {
        bail!("phase={name} completed={count} errors=1. Discard partial results.");
    };
    println!(
        "phase={name} clients={clients} requests={count} errors=0 elapsed_ms={:.1}",
        ms(begin.elapsed())
    );
    let mut worst = 0;
    for (op, times) in [
        ("match.move", &mut samples.writes),
        ("match.get", &mut samples.reads),
    ] {
        times.sort_unstable();
        println!("  {op} requests={} {}", times.len(), percentiles(times));
        worst = worst.max(percentile_ns(times, 99));
    }
    Ok(worst)
}

pub fn multiload(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask multiload");
    let mut worst = 0;
    for number in 1..=3 {
        println!("trial={number}");
        let db = Competition::using(binary(root, false)?)?;
        let left = db.start()?;
        let right = db.start()?;
        ensure!(left.port != right.port);
        let count = PHASES.iter().map(|s| s.1).max().context("No load phases")?;
        let mut accounts = Vec::new();
        for _ in 0..count {
            accounts.push([left.register()?, right.register()?]);
        }
        for (name, clients, rounds) in PHASES {
            let p99 = phase(name, clients, rounds, [&left, &right], &accounts)?;
            if name != "warmup" {
                worst = worst.max(p99);
            }
        }
        right.stop()?;
        left.stop()?;
        db.cluster.close()?;
    }
    ensure!(worst <= LIMIT_NS, "Match p99 exceeded 50 ms ({worst} ns)");
    println!("Multiload OK: all measured p99 values at most 50 ms, zero errors");
    Ok(())
}
