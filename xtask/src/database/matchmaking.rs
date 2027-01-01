//! Compare deterministic FIFO and measured queues to a live team trace.
use super::{
    competition::{Competition, get, players, rows},
    recovery::{begin, finish, token},
};
use crate::game::Game;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path};
mod traffic;
use traffic::{SEED, traffic};

const HORIZON: u32 = 1800;
const TTL: u32 = 300;
const MAX_WAIT_P95: f64 = 120.;
const MAX_UNPAIRED_PERCENT: f64 = 10.;

#[derive(Debug, PartialEq, Eq)]
struct Party {
    at: u32,
    region: &'static str,
    rtt: Option<u32>,
    wins: [u32; 2],
    cancel_at: Option<u32>,
}

impl Party {
    fn gap(&self, b: &Self) -> u32 {
        self.wins
            .iter()
            .sum::<u32>()
            .abs_diff(b.wins.iter().sum::<u32>())
    }
    fn skip(&self, b: &Self, measured: bool) -> Option<&'static str> {
        if self.region != b.region {
            return Some("region");
        }
        if !measured {
            return None;
        }
        match (self.rtt, b.rtt) {
            (None, None) => None,
            (Some(m), Some(n)) if m.abs_diff(n) > 50 => Some("rtt"),
            (Some(_), Some(_)) if self.gap(b) > 2 * (2 + 2 * ((b.at - self.at) / 30)).min(10) => {
                Some("rating")
            }
            (Some(_), Some(_)) => None,
            _ => Some("mode"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Action {
    Expire,
    Cancel,
    Join,
}

fn events(parties: &[Party]) -> impl Iterator<Item = (u32, Action, usize)> {
    let mut order = Vec::new();
    for (i, p) in parties.iter().enumerate() {
        order.push((p.at, Action::Join, i));
        order.push((p.at + TTL, Action::Expire, i));
        if let Some(at) = p.cancel_at {
            order.push((at, Action::Cancel, i));
        }
    }
    // Expiry wins over a simultaneous cancellation or join.
    order.sort_unstable();
    order.into_iter().take_while(|(at, _, _)| *at < HORIZON)
}

#[derive(Default, PartialEq, Eq)]
struct Decisions {
    pairs: Vec<(usize, usize)>,
    waiting: Vec<usize>,
    cancelled: Vec<usize>,
    expired: Vec<usize>,
}

impl Decisions {
    fn remove(&mut self, i: usize, action: Action) {
        if action == Action::Expire {
            self.expired.push(i);
        } else {
            self.cancelled.push(i);
        }
    }

    fn check_hand(&self, measured: bool) -> Result<()> {
        let label = |i: usize| char::from(b"ABCDEFGHIJLMNOYKZQ"[i]);
        let trace = |data: &[usize]| data.iter().copied().map(label).collect::<String>();
        let pairs = self
            .pairs
            .iter()
            .map(|&(a, b)| format!("{}{}", label(a), label(b)))
            .collect::<Vec<_>>()
            .join(" ");
        let expected = if measured {
            "AC BE DG FH LM NO"
        } else {
            "AB CD EF GH LM NO YZ"
        };
        ensure!(pairs == expected, "Wrong pair order");
        ensure!(trace(&self.cancelled) == "I" && trace(&self.waiting) == "Q");
        ensure!(trace(&self.expired) == if measured { "JYKZ" } else { "JK" });
        Ok(())
    }
}
#[derive(Default, PartialEq, Eq)]
struct Outcome {
    decisions: Decisions,
    skipped: BTreeMap<(&'static str, &'static str), usize>,
}

fn simulate(parties: &[Party], measured: bool) -> Result<Outcome> {
    let mut result = Outcome::default();
    let d = &mut result.decisions;
    for (_, action, i) in events(parties) {
        let p = &parties[i];
        if action != Action::Join {
            if let Some(pos) = d.waiting.iter().position(|&j| j == i) {
                d.waiting.remove(pos);
                d.remove(i, action);
            }
            continue;
        }
        let found = d.waiting.iter().position(|&j| {
            if let Some(reason) = parties[j].skip(p, measured) {
                *result.skipped.entry((p.region, reason)).or_default() += 1;
                false
            } else {
                true
            }
        });
        if let Some(pos) = found {
            d.pairs.push((d.waiting.remove(pos), i));
        } else {
            ensure!(d.waiting.len() < 512, "Stop: team queue capacity exceeded");
            d.waiting.push(i);
        }
    }
    let mut all = d.waiting.clone();
    all.extend(&d.cancelled);
    all.extend(&d.expired);
    for &(i, j) in &d.pairs {
        all.extend([i, j]);
        let (a, b) = (&parties[i], &parties[j]);
        let age = b.at.checked_sub(a.at).context("ticket out of order")?;
        ensure!(a.region == b.region && age < TTL && a.cancel_at.is_none_or(|at| b.at < at));
        if measured {
            ensure!(a.rtt.is_some() == b.rtt.is_some());
            if let (Some(x), Some(y)) = (a.rtt, b.rtt) {
                ensure!(x.abs_diff(y) <= 50);
                // Independent check at all four widening boundaries.
                let steps = [30, 60, 90, 120].iter().filter(|&&t| age >= t).count() as u32;
                ensure!(a.gap(b) <= 2 * (2 + 2 * steps));
            }
        }
    }
    all.sort_unstable();
    ensure!(
        all.into_iter().eq(0..parties.len()),
        "Lost or duplicated party"
    );
    Ok(result)
}

struct Spread {
    median: f64,
    p95: f64,
    max: f64,
}

fn spread(mut v: Vec<f64>) -> Result<Spread> {
    v.sort_by(f64::total_cmp);
    let max = *v.last().context("No pairs in workload")?;
    let n = v.len();
    Ok(Spread {
        median: (v[(n - 1) / 2] + v[n / 2]) / 2.,
        p95: v[(n * 95).div_ceil(100) - 1],
        max,
    })
}

impl std::fmt::Display for Spread {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}/{}", self.median, self.p95, self.max)
    }
}

fn report(parties: &[Party], result: &Outcome, region: &str, baseline: Option<f64>) -> Result<f64> {
    let include = |name: &str| region == "all" || name == region;
    let count = |v: &[usize]| v.iter().filter(|&&i| include(parties[i].region)).count();
    let skips = |key: &str| {
        result
            .skipped
            .iter()
            .filter(|&(&(source, reason), _)| include(source) && reason == key)
            .map(|(_, n)| *n)
            .sum::<usize>()
    };
    let d = &result.decisions;
    let mut waits = Vec::new();
    let mut ratings = Vec::new();
    let mut delays = Vec::new();
    for &(i, j) in &d.pairs {
        let (a, b) = (&parties[i], &parties[j]);
        if include(a.region) {
            waits.extend([f64::from(b.at - a.at), 0.]);
            ratings.push(f64::from(a.gap(b)) / 2.);
            let (x, y) = a.rtt.zip(b.rtt).context("missing workload RTT")?;
            delays.push(f64::from(x.abs_diff(y)));
        }
    }
    let waiting = count(&d.waiting);
    let cancelled = count(&d.cancelled);
    let expired = count(&d.expired);
    let missed = waiting + cancelled + expired;
    let total = waits.len() + missed;
    let pairs = ratings.len();
    let w = spread(waits)?;
    let r = spread(ratings)?;
    let ms = spread(delays)?;
    let mode = if baseline.is_some() {
        "measured"
    } else {
        "fifo"
    };
    println!(
        "{mode} region={region} arrivals={total} pairs={pairs} wait_s={}/{} unpaired={missed} waiting={waiting} cancelled={cancelled} expired={expired} rating_gap={r} rtt_gap_ms={ms} skipped_region={} skipped_rtt={} skipped_rating={} skipped_mode={}",
        w.median,
        w.p95,
        skips("region"),
        skips("rtt"),
        skips("rating"),
        skips("mode")
    );
    if let Some(previous) = baseline {
        let met = w.p95 <= MAX_WAIT_P95
            && (missed * 100) as f64 / total as f64 <= MAX_UNPAIRED_PERCENT
            && r.p95 < previous;
        println!(
            "region={region} quality_target={}",
            if met { "met" } else { "missed" }
        );
    }
    Ok(r.p95)
}

// C chooses the older of A and B. D misses B by half a point.
// F and H have no latency estimate and must pair separately.
fn hand() -> Vec<Party> {
    let entry = |at, region, rtt, wins, cancel_at| Party {
        at,
        region,
        rtt,
        wins,
        cancel_at,
    };
    vec![
        entry(0, "east", Some(20), [0, 0], None),
        entry(1, "east", Some(71), [0, 0], None),
        entry(2, "east", Some(45), [0, 0], None),
        entry(3, "east", Some(70), [2, 3], None),
        entry(4, "east", Some(100), [0, 0], None),
        entry(5, "east", None, [2, 3], None),
        entry(6, "east", Some(120), [2, 3], None),
        entry(7, "east", None, [0, 0], None),
        entry(8, "rare", Some(50), [0, 0], Some(10)),
        entry(10, "rare", Some(50), [0, 0], None),
        entry(11, "east", Some(40), [0, 0], None),
        entry(41, "east", Some(40), [4, 4], None),
        entry(42, "east", Some(40), [0, 0], None),
        entry(162, "east", Some(40), [10, 10], None),
        entry(200, "east", Some(40), [0, 0], None),
        entry(310, "rare", Some(50), [0, 0], None),
        entry(350, "east", Some(40), [10, 11], None),
        entry(1799, "rare", Some(50), [0, 0], None),
    ]
}

fn compare() -> Result<()> {
    let parties = traffic();
    println!("seed={SEED} seconds={HORIZON} wait=p50/p95 gap=p50/p95/max");
    let mut baseline = BTreeMap::new();
    for measured in [false, true] {
        simulate(&hand(), measured)?
            .decisions
            .check_hand(measured)?;
        let outcome = simulate(&parties, measured)?;
        ensure!(outcome == simulate(&traffic(), measured)?, "Replay drift");
        for region in ["all", "east", "west", "rare"] {
            let rating = report(&parties, &outcome, region, baseline.get(region).copied())?;
            baseline.insert(region, rating);
        }
    }
    Ok(())
}

struct Team {
    players: [Value; 2],
    settings: Value,
}

pub(crate) fn prepare(g: &Game, pair: &[Value; 2], region: &str) -> Result<Value> {
    let [owner, member] = pair;
    let (a, b) = (token(owner)?, token(member)?);
    get(g, "friend.request", json!({"player_id":member["id"]}), a)?;
    get(g, "friend.accept", json!({"player_id":owner["id"]}), b)?;
    let party = get(g, "party.create", json!({"capacity":2}), a)?;
    let mut invite = party.clone();
    invite["player_id"] = member["id"].clone();
    get(g, "party.invite", invite, a)?;
    get(g, "party.accept", party, b)?;
    let party = get(g, "party.get", json!({}), a)?;
    let settings =
        json!({"party_id":party["party_id"],"revision":party["revision"],"region":region});
    for t in [a, b] {
        get(
            g,
            "party.confirm",
            json!({"party_id":party["party_id"],"revision":party["revision"],"ready":true}),
            t,
        )?;
    }
    Ok(settings)
}

fn teams(g: &Game, parties: &[Party]) -> Result<Vec<Team>> {
    let loser = g.register()?;
    let loser = token(&loser)?;
    let mut result = Vec::new();
    for party in parties {
        let pair = players::<2>(g)?;
        // Input scores come from actual duel awards, never SQL.
        for (p, wins) in pair.iter().zip(party.wins) {
            let t = token(p)?;
            for _ in 0..wins {
                let start = begin(g, loser, t)?;
                finish(g, loser, t, &start)?;
            }
            ensure!(get(g, "leaderboard.me", json!({}), t)?["score"] == wins);
        }
        let settings = prepare(g, &pair, party.region)?;
        result.push(Team {
            players: pair,
            settings,
        });
    }
    Ok(result)
}

fn observe(
    db: &Competition,
    g: &Game,
    parties: &[Party],
    teams: &[Team],
    measured: bool,
) -> Result<Decisions> {
    let mut d = Decisions::default();
    let mut pending = Vec::<(usize, u64)>::new();
    for (at, action, i) in events(parties) {
        let party = &parties[i];
        let [a, b] = &teams[i].players;
        let (leader, member) = (token(a)?, token(b)?);
        let current = pending.iter().position(|&(j, _)| i == j);
        if action != Action::Join && current.is_none() {
            continue;
        }
        if !pending.is_empty() {
            // Align tickets with virtual time only in this disposable database.
            let times = pending
                .iter()
                .map(|&(j, id)| format!("({id},{})", at - parties[j].at))
                .collect::<Vec<_>>()
                .join(",");
            db.sql(&format!(
                "UPDATE keldryon.team_queue q SET
                queued_at=statement_timestamp()-age_s*interval '1 second',
                deadline=statement_timestamp()+(300-age_s)*interval '1 second'
                FROM (VALUES {times}) t(id,age_s) WHERE q.queue_id=t.id"
            ))?;
        }
        if action != Action::Join {
            let (_, ticket) = pending.remove(current.context("ticket missing")?);
            let receipt = get(g, "team.cancel", json!({"queue_id":ticket}), member)?;
            ensure!(receipt["cancelled"] == (action == Action::Cancel));
            ensure!(get(g, "team.current", json!({}), leader)?["state"] == "idle");
            d.remove(i, action);
            continue;
        }
        let mut args = teams[i].settings.clone();
        if measured && let Some(ms) = party.rtt {
            args["latency_ms"] = ms.into();
        }
        let state = get(g, "team.join", args, leader)?;
        ensure!(get(g, "team.current", json!({}), member)? == state);
        if state["state"] == "queued" {
            let ticket = state["queue_id"].as_u64().context("ticket missing")?;
            pending.push((i, ticket));
            ensure!(db.sql(&format!("SELECT deadline-queued_at BETWEEN interval '299.999 seconds' AND interval '300 seconds'
                    FROM keldryon.team_queue WHERE queue_id={ticket}"))?=="t");
            continue;
        }
        ensure!(state["state"] == "ready");
        let fixture = get(g, "team.get", json!({"match_id":state["match_id"]}), member)?;
        let seats = rows(&fixture, "seats")?;
        ensure!(seats.len() == 4);
        let index = pending
            .iter()
            .position(|&(j, _)| teams[j].players[0]["id"] == seats[0]["account_id"])
            .context("unknown opposing team")?;
        let (other, _) = pending.remove(index);
        ensure!(
            seats.iter().map(|seat| &seat["account_id"]).eq(teams[other]
                .players
                .iter()
                .chain(&teams[i].players)
                .map(|account| &account["id"]))
        );
        ensure!(fixture["region"] == party.region && fixture["state"] == "ready");
        d.pairs.push((other, i));
        ensure!(
            get(
                g,
                "team.ready",
                json!({"match_id":state["match_id"],"accept":false}),
                leader
            )?["state"]
                == "declined"
        );
    }
    for (i, ticket) in pending {
        d.waiting.push(i);
        let t = token(&teams[i].players[0])?;
        ensure!(get(g, "team.current", json!({}), t)?["queue_id"] == ticket);
        ensure!(get(g, "team.cancel", json!({"queue_id":ticket}), t)?["cancelled"] == true);
    }
    ensure!(db.sql("SELECT count(*) FROM keldryon.team_queue WHERE deadline>now()")? == "0");
    Ok(d)
}

pub fn matchmaking(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask matchmaking");
    compare()?;
    let db = Competition::new(root, args)?;
    let g = db.start()?;
    let parties = hand();
    let teams = teams(&g, &parties)?;
    for measured in [false, true] {
        let seen = observe(&db, &g, &parties, &teams, measured)?;
        seen.check_hand(measured)?;
        ensure!(
            seen == simulate(&parties, measured)?.decisions,
            "Server and simulation disagree"
        );
    }
    g.stop()?;
    db.cluster.close()?;
    println!("Matchmaking OK, repeatable stream and both hand traces verified on PostgreSQL");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn published_stream() {
        let parties = traffic();
        for (measured, pairs, waiting, cancelled, expired) in
            [(false, 896, 1, 6, 1), (true, 864, 12, 59, 1)]
        {
            let d = simulate(&parties, measured).unwrap().decisions;
            assert_eq!(
                (
                    d.pairs.len(),
                    d.waiting.len(),
                    d.cancelled.len(),
                    d.expired.len()
                ),
                (pairs, waiting, cancelled, expired)
            );
        }
    }
}
