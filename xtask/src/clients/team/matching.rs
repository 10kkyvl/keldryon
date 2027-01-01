//! Distinguish measured round trips from the controlled rating and queue boundaries.
use super::standard::{blocked, expire, expire_game, idle, sql};
use super::*;
use std::time::Instant;

fn latency(g: &Game, t: &str) -> Result<u128> {
    let mut samples = [0; 3];
    for sample in &mut samples {
        let start = Instant::now();
        rpc(g, "auth.me", json!({}), t)?;
        *sample = start.elapsed().as_nanos();
    }
    samples.sort_unstable();
    Ok(samples[1].div_ceil(1_000_000))
}

pub(super) fn measured(g: &Game, pg: &Cluster) -> Result<()> {
    let teams = Teams::new(g, 3)?;
    let [a, b, c, d, e, f] = teams.seats()?;
    let [left, right, third] = &teams.tickets[..] else {
        bail!("Expected three parties");
    };
    let join = |ticket: &Value, player: &str| rpc(g, "team.join", ticket.clone(), player);
    let current = |player: &str| rpc(g, "team.current", json!({}), player);
    let decline = |response: &Value, player: &str| {
        rpc(
            g,
            "team.ready",
            json!({"match_id":response["match_id"],"accept":false}),
            player,
        )
    };
    let age = |q: &Value, seconds: u32| {
        sql(
            pg,
            &format!(
                "UPDATE keldryon.team_queue SET
        queued_at=statement_timestamp()-interval '{seconds} seconds',
        deadline=statement_timestamp()+interval '{} seconds'
        WHERE queue_id={}",
                300 - seconds,
                q["queue_id"]
            ),
        )
    };
    let pair = [
        add(left, json!({"latency_ms":latency(g,a)?.max(latency(g,b)?)})),
        add(
            right,
            json!({"latency_ms":latency(g,c)?.max(latency(g,d)?)}),
        ),
    ];
    let results = race(|| join(&pair[0], a))?;
    ensure!(
        results[0] == results[1]
            && results[0] == current(b)?
            && sql(pg, "SELECT count(*) FROM keldryon.team_queue")? == "1",
        "Duplicate measured queue"
    );
    g.call(
        "team.join",
        add(&pair[0], json!({"region":"other"})),
        Some(a),
        409,
    )?;
    g.call("team.join", left.clone(), Some(a), 409)?;
    ensure!(
        current(a)? == results[0] && join(&pair[1], c)?["state"] == "ready",
        "Unexpected measured match"
    );
    let key = json!({"match_id":current(d)?["match_id"]});
    let original = rpc(g, "team.get", key.clone(), b)?;
    ensure!(original["region"] == "test", "Wrong region");
    let ready = add(&key, json!({"accept":true}));
    g.call("team.ready", ready.clone(), Some(a), 400)?;
    g.call(
        "team.ready",
        add(&ready, json!({"region":null})),
        Some(b),
        400,
    )?;
    g.call(
        "team.ready",
        add(&ready, json!({"region":"other"})),
        Some(d),
        409,
    )?;
    ensure!(
        rpc(g, "team.get", key.clone(), c)? == original,
        "Invalid region changed readiness"
    );
    for (i, t) in [a, b, c, d].into_iter().enumerate() {
        let state = rpc(g, "team.ready", add(&ready, json!({"region":"test"})), t)?;
        ensure!(
            state["state"] == if i == 3 { "playing" } else { "ready" },
            "Bad regional readiness"
        );
    }
    expire_game(pg, &key)?;
    for invalid in [
        Value::Null,
        json!(0),
        json!(151),
        json!(-1),
        json!(1.5),
        json!("5"),
        json!(false),
    ] {
        g.call(
            "team.join",
            add(left, json!({"latency_ms":invalid})),
            Some(a),
            400,
        )?;
    }
    let first = add(left, json!({"latency_ms":1}));
    let second = add(right, json!({"latency_ms":101}));
    let middle = add(third, json!({"latency_ms":51}));
    let q1 = join(&first, a)?;
    g.call(
        "team.join",
        add(&first, json!({"latency_ms":2})),
        Some(a),
        409,
    )?;
    age(&q1, 120)?;
    let q2 = join(&second, c)?;
    ensure!(q2["state"] == "queued", "Unexpected latency pairing");
    let key = json!({"match_id":join(&middle,e)?["match_id"]});
    let board = rpc(g, "team.get", key.clone(), f)?;
    let seats = board["seats"].as_array().context("Missing matched seats")?;
    ensure!(
        seats.len() == 4
            && seats
                .iter()
                .zip([0, 1, 4, 5])
                .all(|(s, i)| s["account_id"] == teams.players[i]["id"])
            && current(d)? == q2,
        "Equal latency tie violated FIFO"
    );
    decline(&key, f)?;
    cancel(g, &q2, d)?;
    idle(g, &teams.tokens)?;

    join(&first, a)?;
    join(&second, c)?;
    let member = &teams.players[1];
    let matched = blocked(
        pg,
        member,
        &format!(
            "UPDATE keldryon.accounts SET disabled=true WHERE id={};",
            member["id"]
        ),
        || join(&middle, e),
    )?;
    sql(
        pg,
        &format!(
            "UPDATE keldryon.accounts SET disabled=false WHERE id={}",
            member["id"]
        ),
    )?;
    idle(g, &teams.tokens[..2])?;
    ensure!(
        matched["state"] == "ready" && matched == current(d)?,
        "Disabled candidate blocked valid match"
    );
    decline(&matched, e)?;

    let q1 = join(&first, a)?;
    age(&q1, 200)?;
    for alternate in [
        right.clone(),
        add(right, json!({"region":"other","latency_ms":1})),
        add(right, json!({"latency_ms":52})),
    ] {
        let q2 = join(&alternate, c)?;
        ensure!(q2["state"] == "queued", "Widening crossed a queue boundary");
        cancel(g, &q2, d)?;
    }
    cancel(g, &q1, b)?;
    let q1 = join(left, a)?;
    g.call("team.join", left.clone(), Some(a), 409)?;
    cancel(g, &q1, b)?;

    // Score only the non-leader. Preserve the 2.5-point average.
    let points = |start, end| {
        sql(
            pg,
            &format!(
                "INSERT INTO keldryon.wallet_ledger(account_id,match_id)
        SELECT {},7000000000000000+i FROM generate_series({start},{end}) i",
                teams.players[3]["id"]
            ),
        )
    };
    points(1, 5)?;
    let second = add(right, json!({"latency_ms":51}));
    let q1 = join(&first, a)?;
    ensure!(
        join(&second, c)?["state"] == "queued" && join(&first, a)? == q1,
        "Mean rating rounded down"
    );
    age(&q1, 30)?;
    let matched = join(&first, a)?;
    ensure!(matched["state"] == "ready", "Rating band did not widen");
    let key = json!({"match_id":matched["match_id"]});
    ensure!(
        rpc(g, "team.get", key.clone(), b)?["seats"][0]["account_id"] == teams.players[0]["id"],
        "Party order changed"
    );
    decline(&key, a)?;

    let q1 = join(&first, a)?;
    let q2 = join(&second, c)?;
    age(&q1, 30)?;
    let expired = blocked(pg, &teams.players[3], &expire(&q1), || join(&first, a))?;
    ensure!(
        expired["state"] == "idle" && current(c)? == q2,
        "Expired recheck consumed other ticket"
    );
    cancel(g, &q2, d)?;

    points(6, 20)?;
    let q1 = join(&first, a)?;
    age(&q1, 120)?;
    let matched = join(&second, c)?;
    ensure!(
        matched["state"] == "ready",
        "Rating boundary excluded a valid pair"
    );
    decline(&matched, b)?;
    points(21, 21)?;
    let q1 = join(&first, a)?;
    age(&q1, 240)?;
    let q2 = join(&second, c)?;
    ensure!(q2["state"] == "queued", "Rating cap bypassed");
    cancel(g, &q1, b)?;
    cancel(g, &q2, d)?;
    idle(g, &teams.tokens)?;
    println!("Loopback RTT, region consent, FIFO, rating limits and ticket retries OK");
    Ok(())
}

pub(super) fn regional(bin: &Path, env: &Env, pg: &Cluster) -> Result<()> {
    let mut node = env.clone();
    for (k, v) in [("NAME", "first"), ("REGION", "test"), ("SLOTS", "1")] {
        node.insert(format!("KELDRYON_NODE_{k}"), v.into());
    }
    let g = Game::start(bin, &node)?;
    let peer = Game::start(bin, env)?;
    let teams = Teams::new(&g, 2)?;
    let [a, b, c, d] = teams.seats()?;
    let foreign = add(
        &teams.tickets[0],
        json!({"region":"other","latency_ms":150}),
    );
    ensure!(
        g.call("team.join", foreign, Some(a), 503)? == json!({"error":"region_unavailable"}),
        "Unexpected regional admission"
    );
    let key = teams.pair(&peer)?;
    let route = rpc(&peer, "match.route", key.clone(), d)?;
    ensure!(
        route["owner"] == rpc(&g, "match.route", key.clone(), a)?["node"]
            && route["owner"] != route["node"],
        "Bad regional owner"
    );
    let capacity = || sql(pg, "SELECT active,free FROM keldryon.cluster_capacity");
    let grants = || {
        sql(
            pg,
            &format!(
                "SELECT count(*) FROM keldryon.wallet_ledger WHERE match_id={}",
                key["match_id"]
            ),
        )
    };
    ensure!(capacity()? == "1|0", "Missing reservation");
    let not_owner = json!({"error":"not_owner"});
    ensure!(
        peer.call(
            "team.ready",
            add(&key, json!({"accept":true})),
            Some(d),
            409
        )? == not_owner,
        "Peer accepted readiness"
    );
    teams.accept(&g, &key)?;
    rpc(&g, "team.move", movement(&key, 0, 2), a)?;
    let saved = rpc(&g, "team.move", movement(&key, 1, 1), c)?;
    sql(
        pg,
        "CREATE FUNCTION expire_owner() RETURNS trigger LANGUAGE plpgsql AS $$
        BEGIN
            UPDATE keldryon.cluster_nodes SET expires_at=clock_timestamp();
            RETURN NEW;
        END $$;
        CREATE TRIGGER expire_owner AFTER INSERT ON keldryon.wallet_ledger
        FOR EACH ROW EXECUTE FUNCTION expire_owner()",
    )?;
    let finish = movement(&key, 2, 2);
    ensure!(
        g.call("team.move", finish.clone(), Some(b), 409)? == not_owner
            && rpc(&peer, "team.get", key.clone(), d)? == saved
            && grants()? == "0",
        "Stale owner committed a result"
    );
    sql(
        pg,
        "DROP TRIGGER expire_owner ON keldryon.wallet_ledger; DROP FUNCTION expire_owner()",
    )?;
    ensure!(
        rpc(&g, "team.move", finish, b)?["winner_team"] == 1
            && capacity()? == "0|1"
            && grants()? == "2",
        "Retry lost rewards or capacity"
    );
    peer.stop()?;
    g.stop()
}
