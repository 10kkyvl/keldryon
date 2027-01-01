//! Bounded loopback workloads. Keep setup and validation outside delivery timers.
use super::{
    competition::{Competition, get},
    projects::nonce,
    recovery::token,
};
use crate::game::{self, Env, Game};
use anyhow::{Context, Result, anyhow, bail, ensure};
use serde_json::{Value, json};
use std::{
    env,
    path::{Path, PathBuf},
    thread,
    time::{Duration, Instant},
};

pub(crate) mod relay;
pub use relay::load;

fn binary(root: &Path, smoke: bool) -> Result<PathBuf> {
    let path = if smoke {
        game::binary(root)
    } else {
        env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("target"))
            .join("release/keldryon")
    };
    ensure!(path.is_file(), "Build the selected binary first");
    Ok(path)
}

fn percentile_ns(sorted: &[u128], p: usize) -> u128 {
    sorted[(sorted.len() * p).div_ceil(100) - 1]
}

fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

mod soak;
pub use soak::soak;

const MOVES: [u64; 6] = [3, 2, 3, 2, 1, 1];
const MAX_RSS_KIB: u64 = 128 * 1024;

fn smoke(args: &[String]) -> Result<bool> {
    match args {
        [] => Ok(false),
        [flag] if flag == "--smoke" => Ok(true),
        _ => bail!("Only --smoke is accepted"),
    }
}

fn project(root: &Path, smoke: bool) -> Result<(Competition, String)> {
    let mut db = Competition::using(binary(root, smoke)?)?;
    let admin = nonce()?;
    db.env.insert("KELDRYON_ADMIN_TOKEN".into(), admin.clone());
    db.env.insert("KELDRYON_METRICS".into(), "1".into());
    Ok((db, admin))
}

fn snapshot(g: &Game, admin: &str, status: u16) -> Result<Value> {
    let request = format!(
        "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin}\r\nConnection: close\r\n\r\n"
    );
    let (_, body) = game::http(g.port, request.as_bytes(), &[status])?;
    if status != 200 {
        return Ok(Value::Null);
    }
    Ok(serde_json::from_slice(&body)?)
}

fn wait_empty(g: &Game, admin: &str) -> Result<Value> {
    let limit = Instant::now() + Duration::from_secs(3);
    loop {
        let state = snapshot(g, admin, 200)?;
        let relay = state["relay"]
            .as_object()
            .context("Missing relay metrics")?;
        if [
            "connections",
            "relay_bytes",
            "relay_events",
            "pool_active",
            "pool_waiting",
        ]
        .iter()
        .all(|&key| state[key] == 0)
            && relay.values().all(|value| value == 0)
            && state["project"]["playing"] == 0
            && state["project"]["waiting"] == 0
        {
            return Ok(state);
        }
        ensure!(Instant::now() < limit, "Stop: live objects did not drain");
        thread::sleep(Duration::from_millis(25));
    }
}

fn rss(game: &Game) -> Result<u64> {
    use std::process::Command;
    let out = crate::process::output(
        Command::new("ps").args(["-o", "rss=", "-p", &game.pid().to_string()]),
        2,
    )?;
    ensure!(out.status.success(), "Server RSS missing");
    Ok(std::str::from_utf8(&out.stdout)?.trim().parse()?)
}

fn p99_ms(samples: &mut [u128]) -> f64 {
    samples.sort_unstable();
    percentile_ns(samples, 99) as f64 / 1e6
}
mod metrics;
pub use metrics::metrics;

mod multiload;
pub use multiload::multiload;

use std::sync::{Condvar, Mutex};

// A dropped participant must fail the batch within the budget instead of
// leaving other workers permanently blocked at std::sync::Barrier.
struct Gate {
    remaining: Mutex<usize>,
    ready: Condvar,
    timeout: Duration,
}
impl Gate {
    fn new(count: usize, seconds: u64) -> Self {
        Self {
            remaining: Mutex::new(count),
            ready: Condvar::new(),
            timeout: Duration::from_secs(seconds),
        }
    }
    fn wait(&self) -> Result<()> {
        let mut count = self
            .remaining
            .lock()
            .map_err(|_| anyhow!("Gate poisoned"))?;
        ensure!(*count > 0, "Unexpected gate participant");
        *count -= 1;
        if *count == 0 {
            self.ready.notify_all();
        } else {
            let (count, _) = self
                .ready
                .wait_timeout_while(count, self.timeout, |n| *n > 0)
                .map_err(|_| anyhow!("Gate poisoned"))?;
            ensure!(*count == 0, "Timed out waiting for workload peers");
        }
        Ok(())
    }
}
fn percentiles(sorted: &[u128]) -> String {
    [50, 95, 99]
        .map(|p| format!("p{p}_ms={:.3}", percentile_ns(sorted, p) as f64 / 1e6))
        .join(" ")
}
mod arena;
pub use arena::arena_load;
