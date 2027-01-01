//! Concurrent API-hosted matches. Keep sockets open until both seats agree.
use super::*;
use crate::database::{
    arena_rejoin::{Match, Seat},
    competition::rows,
};
use std::collections::BTreeMap;

const P99_MS: f64 = 400.;
type Winners = BTreeMap<u64, u64>;

fn play(
    mut seat: Seat,
    lane: usize,
    winner: usize,
    uid: u64,
    launch: &Gate,
    finish: &Gate,
) -> Result<(Seat, Vec<u128>, Value)> {
    launch.wait()?;
    let mut times = Vec::new();
    let mut history = Vec::new();
    let mut receive = |seat: &mut Seat| -> Result<Value> {
        let state = seat.state(json!({"seat":lane,"mode":"turn","held":[false,false]}))?;
        let inputs = rows(&state, "inputs")?;
        ensure!(inputs.starts_with(&history) && inputs.iter().all(|m| m == 1 || m == 2));
        ensure!(state["accepted"] == state["positions"]);
        ensure!(
            state["ready"]
                == !state["terminal"]
                    .as_bool()
                    .context("Missing terminal state")?
        );
        history.clone_from(inputs);
        Ok(state)
    };
    let mut state = Value::Null;
    for seq in 1..=10 {
        if seq == 10 {
            finish.wait()?;
            if lane != winner {
                break;
            }
        }
        let start = Instant::now();
        seat.send(seq, true)?;
        loop {
            state = receive(&mut seat)?;
            let ack = state["accepted"][lane]
                .as_u64()
                .context("Missing acknowledgement")?;
            if ack >= seq {
                ensure!(ack == seq && state["terminal"] == (seq == 10));
                break;
            }
            // A peer update may precede our own acknowledgement.
            ensure!(state["terminal"] == false);
        }
        times.push(start.elapsed().as_nanos());
    }
    while state["terminal"] == false {
        state = receive(&mut seat)?;
    }
    ensure!(state["winner_id"] == uid && state["ticks"] == 19);
    ensure!(state["positions"][winner] == 10 && state["inputs"][18] == (1 << winner));
    Ok((seat, times, state))
}

fn reconcile(db: &Competition, winners: &Winners) -> Result<()> {
    let rows = db.sql(
        "SELECT m.match_id,m.winner_id,r.winner_id,r.ticks,w.account_id,w.coins,w.points,
            g.account_id,g.achievement,g.item,g.quantity
        FROM keldryon.match_state m
        FULL JOIN keldryon.arena_results r USING(match_id)
        FULL JOIN keldryon.wallet_ledger w USING(match_id)
        FULL JOIN keldryon.item_grants g USING(match_id)
        ORDER BY m.match_id",
    )?;
    // Include the warmup. Every winner is a fresh account.
    let expected = winners
        .iter()
        .map(|(mid, uid)| format!("{mid}|{uid}|{uid}|19|{uid}|10|1|{uid}|first_win|victory_pin|1"));
    ensure!(
        rows.lines().eq(expected),
        "Arena receipt, ledger or grant mismatch"
    );
    Ok(())
}

fn check_rss(g: &Game) -> Result<u64> {
    let memory = rss(g)?;
    ensure!(
        (1..=MAX_RSS_KIB).contains(&memory),
        "Stop: server RSS above budget"
    );
    Ok(memory)
}

fn batch(
    db: &Competition,
    g: &Game,
    admin: &str,
    winners: &mut Winners,
    count: usize,
    phase: &str,
) -> Result<()> {
    let setup = Instant::now();
    let launch = Gate::new(count * 2 + 1, 8);
    let mut matches = Vec::new();
    let mut pairs = Vec::new();
    let mut gates = Vec::new();
    for i in 0..count {
        let m = Match::new(g, "arena")?;
        let winner = i % 2;
        ensure!(winners.insert(m.id, m.ids[winner]).is_none());
        pairs.push([m.seat(g.port, 0)?, m.seat(g.port, 1)?]);
        matches.push(m);
        gates.push(Gate::new(2, 4));
    }
    let (old, begin, end, mut peak, mut times) = thread::scope(|scope| -> Result<_> {
        let launch = &launch;
        let mut jobs = Vec::new();
        for (i, seats) in pairs.into_iter().enumerate() {
            let finish = &gates[i];
            let winner = i % 2;
            let uid = matches[i].ids[winner];
            for (lane, mut seat) in seats.into_iter().enumerate() {
                let limit = Instant::now() + Duration::from_secs(8);
                while seat.state(json!({"seat":lane,"accepted":[0,0],"terminal":false}))?["ready"]
                    != true
                {
                    ensure!(Instant::now() < limit, "Seat did not become ready");
                }
                jobs.push(scope.spawn(move || play(seat, lane, winner, uid, launch, finish)));
            }
        }
        let old = snapshot(g, admin, 200)?;
        ensure!(old["connections"] == count * 2 && old["project"]["playing"] == count);
        let mut peak = check_rss(g)?;
        let begin = Instant::now();
        launch.wait()?;
        let mut next = begin + Duration::from_millis(50);
        while jobs.iter().any(|job| !job.is_finished()) {
            if Instant::now() >= next {
                ensure!(
                    begin.elapsed() < Duration::from_secs(25),
                    "Stop: Arena timed out"
                );
                peak = peak.max(check_rss(g)?);
                next = Instant::now() + Duration::from_millis(50);
            }
            thread::sleep(Duration::from_millis(1));
        }
        let mut results = jobs
            .into_iter()
            .map(|job| job.join().map_err(|_| anyhow!("Arena worker aborted"))?)
            .collect::<Result<Vec<_>>>()?;
        let end = Instant::now();
        let mut times = Vec::new();
        for [(_, left, a), (_, right, b)] in results.as_chunks_mut::<2>().0 {
            a["seat"] = 1.into();
            ensure!(*a == *b, "Players disagree on terminal state");
            times.append(left);
            times.append(right);
        }
        Ok((old, begin, end, peak, times))
    })?;
    let drained = wait_empty(g, admin)?;
    let closed = Instant::now();
    let last = check_rss(g)?;
    peak = peak.max(last);
    ensure!(
        closed - end <= Duration::from_secs(3),
        "Stop: Arena did not drain in three seconds"
    );
    ensure!(
        [
            "rpc_errors",
            "queue_overflows",
            "connection_refusals",
            "rate_limited"
        ]
        .iter()
        .all(|&k| drained[k] == 0)
    );
    for (i, m) in matches.iter().enumerate() {
        let winner = i % 2;
        let state = get(g, "match.get", m.key(), &m.tokens[1 - winner])?;
        ensure!(state["state"] == "finished" && state["winner_id"] == m.ids[winner]);
        for (lane, t) in m.tokens.iter().enumerate() {
            ensure!(
                get(g, "wallet.get", json!({}), t)? == json!({"coins":if lane==winner{10}else{0}})
            );
        }
    }
    reconcile(db, winners)?;
    wait_empty(g, admin)?;
    ensure!(times.len() == count * 19);
    let p99 = p99_ms(&mut times);
    println!(
        "phase={phase} matches={count} sockets={} acks={} setup_ms={:.1} play_ms={:.1} drain_ms={:.1} rss_peak_kib={peak} rss_end_kib={last} errors=0 drained=1",
        2 * count,
        times.len(),
        ms(begin - setup),
        ms(end - begin),
        ms(closed - end)
    );
    println!("{}", percentiles(&times));
    for name in ["game_lock", "pool"] {
        let delta = |key: &str| {
            drained[name][key]
                .as_u64()?
                .checked_sub(old[name][key].as_u64()?)
        };
        let n = delta("count").context("Missing counter")?;
        if name == "game_lock" {
            ensure!(n >= times.len() as u64, "Missing Arena lock samples");
        }
        if n > 0 {
            let mean = delta("total_us").context("Missing wait")? as f64 / n as f64;
            println!("{name}_samples={n} mean_wait_us={mean:.1}");
        }
    }
    ensure!(
        p99 <= P99_MS,
        "Stop: Arena acknowledgement p99 above budget"
    );
    Ok(())
}

pub fn arena_load(root: &Path, args: &[String]) -> Result<()> {
    let smoke = smoke(args)?;
    let (mut db, admin) = project(root, smoke)?;
    db.env.insert("KELDRYON_ARENA_RESUME".into(), "1".into());
    let g = db.start()?;
    wait_empty(&g, &admin)?;
    let mut winners = Winners::new();
    if !smoke {
        batch(&db, &g, &admin, &mut winners, 8, "warmup")?;
    }
    batch(
        &db,
        &g,
        &admin,
        &mut winners,
        if smoke { 4 } else { 32 },
        "play",
    )?;
    g.stop()?;
    db.cluster.close()?;
    println!("Arena load OK, both seats and all awards verified");
    Ok(())
}
