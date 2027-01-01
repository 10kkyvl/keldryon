//! Two live guests at a time, two games per second, with fixed stop conditions.
use super::{relay::Guest, *};

const P99_MS: f64 = 100.;
const MAX_GROWTH_KIB: u64 = 32 * 1024;
const HZ: u64 = 2;

pub(super) fn guard(memory: u64, baseline: u64, tail: f64) -> Result<()> {
    ensure!(
        (1..=MAX_RSS_KIB).contains(&memory),
        "Stop: RSS exceeds the process ceiling"
    );
    ensure!(
        memory.saturating_sub(baseline) <= MAX_GROWTH_KIB,
        "Stop: RSS growth above first interval"
    );
    ensure!(tail <= P99_MS, "Stop: p99 exceeded the latency budget");
    Ok(())
}

struct Interval<'a> {
    game: &'a Game,
    admin: &'a str,
    latency: Vec<u128>,
    requests: u64,
    connections: u64,
    rss_peak: u64,
}

impl Interval<'_> {
    fn rpc(&mut self, op: &str, body: Value, t: Option<&str>) -> Result<Value> {
        let start = Instant::now();
        let answer = self.game.call(op, body, t, 200)?;
        self.latency.push(start.elapsed().as_nanos());
        self.requests += 1;
        Ok(answer)
    }

    fn step(&mut self, n: u64, baseline: Option<u64>, a: &mut Value, b: &Value) -> Result<()> {
        if n.is_multiple_of(10 * HZ) {
            ensure!(self.rpc("auth.logout", json!({}), Some(token(a)?))?["revoked"] == true);
            let fresh = self.rpc(
                "auth.login",
                json!({"name":a["name"],"secret":a["secret"]}),
                None,
            )?;
            ensure!(fresh["id"] == a["id"]);
            a["token"] = fresh["token"].clone();
        }
        let mut x = Guest::new(self.game.port)?;
        let mut y = Guest::new(self.game.port)?;
        let joined = x.call(json!({"op":"create"}))?;
        let room = &joined["room"];
        ensure!(
            y.call(json!({"op":"join","room":room}))? == joined,
            "Join failed"
        );
        let settings = json!({"region":"duel-1","turn_seconds":60});
        let players = [Some(token(a)?), Some(token(b)?)];
        ensure!(self.rpc("queue.join", settings.clone(), players[0])?["state"] == "queued");
        if n.is_multiple_of(HZ) {
            let state = snapshot(self.game, self.admin, 200)?;
            ensure!(
                state["project"]["waiting"] == 1
                    && state["relay"]["rooms"] == 1
                    && state["relay"]["guests"] == 2
            );
            self.connections = self.connections.max(
                state["connections"]
                    .as_u64()
                    .context("Missing connection count")?,
            );
            let memory = rss(self.game)?;
            self.rss_peak = self.rss_peak.max(memory);
            guard(memory, baseline.unwrap_or(memory), 0.)?;
        }
        let before = Instant::now();
        let echo = x.call(json!({"op":"say","room":room,"text":"ping"}))?;
        ensure!(
            echo == y.read()?
                && echo == json!({"event":"message","room":room,"text":"ping","from":x.id}),
            "Relay echo mismatch"
        );
        self.latency.push(before.elapsed().as_nanos());
        let pair = self.rpc("queue.join", settings, players[1])?;
        let id = &pair["match_id"];
        for t in players {
            self.rpc("match.ready", json!({"match_id":id,"accept":true}), t)?;
        }
        let mut state = Value::Null;
        for (version, take) in MOVES.iter().enumerate() {
            state = self.rpc(
                "match.move",
                json!({"match_id":id,"version":version,"take":take}),
                players[version % 2],
            )?;
        }
        ensure!(state["state"] == "finished" && state["winner_id"] == b["id"]);
        x.leave()?;
        y.leave()?;
        Ok(())
    }
}

pub fn soak(root: &Path, args: &[String]) -> Result<()> {
    let smoke = smoke(args)?;
    let (seconds, interval) = if smoke { (6, 3) } else { (600, 60) };
    let (db, admin) = project(root, smoke)?;
    let g = db.start()?;
    wait_empty(&g, &admin)?;
    let mut a = g.register()?;
    let b = g.register()?;
    let mut baseline = None;
    let mut requests = 2;
    let start = Instant::now();
    for part in 0..seconds / interval {
        let mut run = Interval {
            game: &g,
            admin: &admin,
            latency: Vec::new(),
            requests,
            connections: 0,
            rss_peak: 0,
        };
        for i in 0..interval * HZ {
            let n = part * interval * HZ + i;
            run.step(n, baseline, &mut a, &b)?;
            let deadline = start + Duration::from_millis((n + 1) * 1000 / HZ);
            let now = Instant::now();
            ensure!(
                now <= deadline + Duration::from_secs(1),
                "Stop: pacing fell behind by over one second"
            );
            thread::sleep(deadline.saturating_duration_since(now));
        }
        let state = wait_empty(&g, &admin)?;
        requests = run.requests;
        ensure!(state["rpc"]["count"] == requests, "RPC counter drift");
        ensure!(
            ["rpc_errors", "queue_overflows", "connection_refusals"]
                .iter()
                .all(|&k| state[k] == 0)
        );
        let tail = p99_ms(&mut run.latency);
        let memory = run.rss_peak;
        guard(memory, *baseline.get_or_insert(memory), tail)?;
        let peak = state["peak_relay_bytes"]
            .as_u64()
            .context("Missing relay peak")?;
        println!(
            "seconds={} rss_peak_kib={memory} p99_ms={tail:.3} connections={} waiting=1 relay_peak_bytes={peak} drained=1 errors=0 rpc={requests}",
            (part + 1) * interval,
            run.connections
        );
    }
    let matches = seconds * HZ;
    ensure!(
        db.sql("SELECT count(*) FROM keldryon.wallet_ledger")?
            .parse::<u64>()?
            == matches
    );
    ensure!(get(&g, "wallet.get", json!({}), token(&b)?)?["coins"] == matches * 10);
    ensure!(get(&g, "wallet.get", json!({}), token(&a)?)?["coins"] == 0);
    g.stop()?;
    db.cluster.close()?;
    println!(
        "Mixed load OK: {matches} finished games, {} guests, live objects at baseline",
        matches * 2
    );
    Ok(())
}

pub(super) fn test_limits() -> Result<()> {
    for (memory, baseline, latency) in [
        (MAX_RSS_KIB + 1, 0, 0.),
        (MAX_GROWTH_KIB + 2, 1, 0.),
        (1, 1, P99_MS + 1.),
    ] {
        ensure!(
            guard(memory, baseline, latency).is_err_and(|e| e.to_string().starts_with("Stop:")),
            "Load ceiling not enforced"
        );
    }
    Ok(())
}
