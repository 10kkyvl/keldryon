//! Count actual relay bytes, reconcile worker timings and exercise pinned revisions on restart.
use super::*;
use crate::{
    checks::token,
    database::load::relay::{Guest, Socket},
};
use std::{sync::Barrier, time::Instant};

fn relay(port: u16, count: usize) -> Result<()> {
    let mut guests = (0..count)
        .map(|_| Guest::new(port))
        .collect::<Result<Vec<_>>>()?;
    let room = guests[0].call(json!({"op":"create"}))?["room"].clone();
    for guest in &mut guests[1..] {
        ensure!(
            guest.call(json!({"op":"join","room":room}))?["room"] == room,
            "Join mismatch"
        );
    }
    let (mut incoming, mut outgoing, mut deliveries) = (0, 0, 0);
    let start = Instant::now();
    for (i, run) in [true, false].into_iter().enumerate() {
        let source = &mut guests[i % count];
        let text = json!({"run":run}).to_string();
        let command = json!({"op":"say","room":room,"text":text});
        let packet = Socket::frame(&command)?;
        source.socket.send(&packet)?;
        let size = serde_json::to_vec(&command)?.len();
        ensure!(
            size < 126 && packet.len() == size + 6,
            "Unexpected masked input frame length"
        );
        incoming += packet.len();
        let expected = json!({"event":"message","room":room,"from":source.id,"text":text});
        let size = serde_json::to_vec(&expected)?.len();
        for guest in &mut guests {
            let (length, event) = guest.socket.read_counted(true)?;
            ensure!(
                size < 126 && length == size + 2 && event == expected,
                "Relay event mismatch"
            );
            outgoing += length;
            deliveries += 1;
        }
    }
    let elapsed = start.elapsed().as_nanos();
    ensure!(deliveries == count * 2, "Incomplete broadcast");
    println!(
        "relay recipients={count} in={incoming} out={outgoing} deliveries={deliveries} elapsed_ns={elapsed}"
    );
    Ok(())
}

fn worker(
    root: &Path,
    g: &Game,
    mut setup: Value,
    tokens: [&str; 2],
    pause: u64,
) -> Result<(Value, u128)> {
    let key = json!({"match_id":setup["match_id"]});
    let token = setup
        .as_object_mut()
        .and_then(|o| o.remove("server_token"))
        .context("No server token")?;
    let token = token.as_str().context("Invalid server token")?;
    let worker = Worker::launch(root, setup, token.to_owned())?;
    for _ in 0..2 {
        ensure!(
            g.call("server.started", key.clone(), Some(token), 200)? == json!({"started":true}),
            "Repeated server start failed"
        );
    }
    let tickets = || {
        tokens
            .map(|t| g.call("arena.ticket", key.clone(), Some(t), 200))
            .into_iter()
            .collect::<Result<Vec<_>>>()
    };
    let issued = tickets()?;
    ensure!(issued == tickets()?, "Ticket changed on replay");
    for (ticket, field) in issued.iter().zip(["first_ticket", "second_ticket"]) {
        ensure!(
            ticket["server"] == "local" && ticket["ticket"] == worker.setup[field],
            "Incorrect seat ticket"
        );
    }
    drill::play_allocated(worker, Duration::from_millis(pause))
}

fn launch_cancel(g: &Game, admin: &str, outsider: &str) -> Result<()> {
    let (job, pair) = start_match(g, "arena")?;
    let id = &job["match_id"];
    let control = json!({"match_id":id,"server":"local","action":"inspect"});
    let server = format!("arena_{}", token()?);
    let launch = json!({"match_id":id,"server":"local","server_token":server});
    let admin = Some(admin);
    ensure!(
        g.call("admin.assignment", control.clone(), admin, 200)?["state"] == "available",
        "Assignment unavailable"
    );
    g.call("admin.assign", launch.clone(), Some(outsider), 401)?;
    let mut changed = launch.clone();
    changed["server_token"] = json!("invalid");
    g.call("admin.assign", changed.clone(), admin, 400)?;
    let mut first = g.call("admin.assign", launch.clone(), admin, 200)?;
    ensure!(
        first["created"] == true && first["first_ticket"] != first["second_ticket"],
        "First launch is not unique"
    );
    first["created"] = json!(false);
    ensure!(
        g.call("admin.assign", launch.clone(), admin, 200)? == first,
        "Lost launch reply changed assignment"
    );
    changed["server_token"] = json!(format!("arena_{}", token()?));
    g.call("admin.assign", changed, admin, 409)?;
    let mut other = launch.clone();
    other["server"] = json!("other");
    g.call("admin.assign", other, admin, 409)?;
    let pending = g.call("admin.assignment", control, admin, 200)?;
    ensure!(
        pending["state"] == "pending" && !pending["expires_at"].is_null(),
        "Expected pending job"
    );
    g.call(
        "admin.assignment",
        json!({"match_id":id,"server":"other","action":"cancel"}),
        admin,
        409,
    )?;
    for _ in 0..2 {
        ensure!(
            g.call(
                "admin.assignment",
                json!({"match_id":id,"server":"local","action":"cancel"}),
                admin,
                200
            )?["state"]
                == "cancelled",
            "Cancellation failed"
        );
    }
    g.call("server.started", job.clone(), Some(&server), 409)?;
    g.call("admin.assign", launch, admin, 409)?;
    ensure!(
        g.call("match.get", job, Some(&pair[0]), 200)?["state"] == "expired",
        "Cancelled match revived"
    );
    Ok(())
}

struct Receipt {
    server: String,
    result: Value,
    winner: String,
    total: u128,
    simulation: u128,
}

fn measure(
    root: &Path,
    g: &Game,
    pg: &Cluster,
    admin: &str,
    outsider: &str,
    pause: u64,
) -> Result<Receipt> {
    let (key, [winner, other]) = start_match(g, "arena")?;
    let id = &key["match_id"];
    let first = Some(winner.as_str());
    let before = g.call("match.get", key.clone(), first, 200)?;
    ensure!(
        before["turn_id"].is_null(),
        "Arena should not have a pending turn"
    );
    g.call(
        "match.move",
        json!({"match_id":id,"version":0,"take":1}),
        first,
        409,
    )?;
    ensure!(
        g.call("match.get", key.clone(), Some(&other), 200)? == before,
        "Unexpected move"
    );
    let body = json!({"match_id":id,"server":"local"});
    g.call("admin.allocate", body.clone(), Some(outsider), 401)?;
    let issued = g.call("admin.allocate", body.clone(), Some(admin), 200)?;
    g.call("admin.allocate", body, Some(admin), 409)?;
    g.call("arena.ticket", key.clone(), first, 404)?;
    let foreign = format!("arena_{}", token()?);
    g.call("server.started", key.clone(), Some(&foreign), 401)?;
    let server = issued["server_token"]
        .as_str()
        .context("Missing token")?
        .to_owned();
    let auth = Some(server.as_str());
    g.call(
        "server.result",
        json!({"match_id":id,"ticks":10,"simulation_ns":5,"winner_id":issued["first_id"]}),
        auth,
        409,
    )?;
    let (result, total) = worker(root, g, issued, [&winner, &other], pause)?;
    g.call("arena.ticket", key.clone(), Some(outsider), 404)?;
    g.call("server.result", result.clone(), Some(&foreign), 401)?;
    let mut changed = result.clone();
    changed["winner_id"] = json!(999999);
    g.call("server.result", changed, auth, 409)?;
    ensure!(
        g.call("wallet.get", json!({}), first, 200)? == json!({"coins":0}),
        "Premature settlement"
    );
    let gate = Barrier::new(2);
    let submit = || -> Result<bool> {
        gate.wait();
        g.call("server.result", result.clone(), auth, 200)?["recorded"]
            .as_bool()
            .context("Missing receipt marker")
    };
    thread::scope(|scope| -> Result<()> {
        let a = scope.spawn(submit);
        let b = submit()?;
        ensure!(
            a.join()
                .map_err(|_| anyhow::anyhow!("Receipt interrupted"))??
                != b,
            "Expected one accepted receipt"
        );
        Ok(())
    })?;
    let ticks = result["ticks"].as_u64().context("Missing ticks")?;
    let mut changed = result.clone();
    changed["ticks"] = json!(ticks + 1);
    g.call("server.result", changed, auth, 409)?;
    g.call("arena.ticket", key.clone(), first, 404)?;
    for (player, coins) in [(&winner, 10), (&other, 0)] {
        ensure!(
            g.call("wallet.get", json!({}), Some(player), 200)? == json!({"coins":coins}),
            "Unexpected settlement"
        );
    }
    ensure!(
        g.call("match.get", key.clone(), Some(&other), 200)?["winner_id"] == result["winner_id"],
        "Winner mismatch"
    );
    let simulation = u128::from(result["simulation_ns"].as_u64().context("Missing timing")?);
    ensure!(
        sql(
            pg,
            &format!(
                "SELECT count(*) FROM keldryon.arena_results JOIN keldryon.wallet_ledger USING(match_id) WHERE match_id={id} AND simulation_ns={simulation}"
            )
        )? == "1",
        "Expected a single durable settlement"
    );
    println!(
        "arena ticks={ticks} elapsed_ns={total} simulation_ns={simulation} other_ns={}",
        total - simulation
    );
    Ok(Receipt {
        server,
        result,
        winner,
        total,
        simulation,
    })
}

fn sql(pg: &Cluster, statement: &str) -> Result<String> {
    pg.sql_as("alpha", "migrator", statement)
}

fn abandoned(g: &Game, pg: &Cluster, admin: &str) -> Result<()> {
    let (key, pair) = start_match(g, "arena")?;
    let id = &key["match_id"];
    let issued = g.call(
        "admin.allocate",
        json!({"match_id":id,"server":"late"}),
        Some(admin),
        200,
    )?;
    sql(
        pg,
        &format!("UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={id}"),
    )?;
    ensure!(
        g.call("match.current", json!({}), Some(&pair[1]), 200)?["state"] == "idle",
        "Expired player still busy"
    );
    g.call(
        "server.started",
        key.clone(),
        issued["server_token"].as_str(),
        409,
    )?;
    ensure!(
        g.call("match.get", key.clone(), Some(&pair[0]), 200)?["state"] == "expired",
        "Missing expiry"
    );
    sql(
        pg,
        &format!(
            "UPDATE keldryon.arena_dispatch SET issued_at=statement_timestamp()-interval '11 seconds' WHERE match_id={id}"
        ),
    )?;
    let deadline = Instant::now() + Duration::from_secs(3);
    while sql(
        pg,
        &format!(
            "SELECT first_ticket IS NULL AND second_ticket IS NULL FROM keldryon.arena_dispatch WHERE match_id={id}"
        ),
    )? != "t"
    {
        ensure!(Instant::now() < deadline, "Abandoned tickets retained");
        thread::sleep(Duration::from_millis(50));
    }
    let (key, _) = start_match(g, "arena")?;
    let id = &key["match_id"];
    let body = json!({"match_id":id,"server":"orphan"});
    g.call("admin.allocate", body.clone(), Some(admin), 200)?;
    sql(
        pg,
        &format!("DELETE FROM keldryon.arena_dispatch WHERE match_id={id}"),
    )?;
    g.call("admin.allocate", body, Some(admin), 409)?;
    Ok(())
}

pub fn dispatch(root: &Path, env: &Env, pg: &Cluster) -> Result<()> {
    let bin = binary(root);
    let g = Game::start(&bin, env)?;
    let admin = Some(env["KELDRYON_ADMIN_TOKEN"].as_str());
    ensure!(
        g.call("admin.nodes", json!({}), admin, 200)? == json!({"nodes":[]}),
        "Unexpected worker"
    );
    let grant = g.call("admin.grant", json!({"role":"dispatcher"}), admin, 200)?;
    let dispatcher = grant["token"].as_str().context("Missing dispatcher")?;
    let player = g.register()?;
    let outsider = player["token"].as_str().context("Missing player token")?;
    for count in [1, 3] {
        relay(g.port, count)?;
    }
    launch_cancel(&g, dispatcher, outsider)?;
    let baseline = measure(root, &g, pg, dispatcher, outsider, 0)?;
    let saved = measure(root, &g, pg, dispatcher, outsider, 350)?;
    ensure!(
        saved.total > baseline.total
            && saved.total - saved.simulation >= 350_000_000
            && saved.simulation < 350_000_000,
        "Input delay counted in simulation"
    );
    abandoned(&g, pg, dispatcher)?;
    g.call("admin.revoke_staff", json!({"id":grant["id"]}), admin, 200)?;
    let old = start_match(&g, "sparks")?;
    let rule = |revision, action| json!({"ruleset":"sparks","revision":revision,"action":action});
    g.call("admin.rule", rule(2, "activate"), admin, 200)?;
    let new = start_match(&g, "sparks")?;
    g.call("admin.rule", rule(1, "check_removal"), admin, 409)?;
    g.call("admin.rule", rule(3, "activate"), admin, 400)?;
    for (revision, (key, pair)) in [(1, &old), (2, &new)] {
        ensure!(
            g.call("match.revision", key.clone(), Some(&pair[0]), 200)?
                == json!({"ruleset":"sparks","revision":revision}),
            "Revision mismatch"
        );
    }
    g.call("match.revision", old.0.clone(), Some(&new.1[1]), 404)?;
    g.call("admin.rule", rule(1, "activate"), admin, 200)?;
    let (key, pair) = &new;
    let before = g.call("match.get", key.clone(), Some(&pair[0]), 200)?;
    let id = &key["match_id"];
    let revision = |n| {
        sql(
            pg,
            &format!("UPDATE keldryon.match_rules SET revision={n} WHERE match_id={id}"),
        )
    };
    revision(999)?;
    g.call(
        "match.move",
        json!({"match_id":id,"version":0,"take":1}),
        Some(&pair[0]),
        503,
    )?;
    ensure!(
        g.call("match.get", key.clone(), Some(&pair[1]), 200)? == before,
        "Unknown rules applied a move"
    );
    g.stop()?;
    let out = output(
        Command::new(&bin)
            .env_clear()
            .envs(env)
            .stdin(Stdio::null()),
        20,
    )?;
    ensure!(
        !out.status.success()
            && out.stdout.is_empty()
            && serde_json::from_slice::<Value>(&out.stderr)?["event"] == "error",
        "Server allowed an unknown revision"
    );
    for field in ["KELDRYON_DATABASE_URL", "KELDRYON_ADMIN_TOKEN"] {
        let secret = env[field].as_bytes();
        ensure!(
            !secret.is_empty() && !out.stderr.windows(secret.len()).any(|w| w == secret),
            "Startup logged a private setting"
        );
    }
    revision(2)?;
    migrate(&bin, env)?;
    let g = Game::start(&bin, env)?;
    ensure!(
        g.call("server.result", saved.result, Some(&saved.server), 200)?["recorded"] == false,
        "Replay recorded twice"
    );
    ensure!(
        g.call("wallet.get", json!({}), Some(&saved.winner), 200)? == json!({"coins":10}),
        "Lost reward after restart"
    );
    for (revision, (key, pair)) in [(1, old), (2, new)] {
        ensure!(
            g.call("match.revision", key.clone(), Some(&pair[1]), 200)?["revision"] == revision,
            "Restart changed revision"
        );
        let id = &key["match_id"];
        if revision == 2 {
            g.call(
                "match.move",
                json!({"match_id":id,"version":0,"take":3}),
                Some(&pair[0]),
                409,
            )?;
        }
        let moves: &[u8] = if revision == 1 {
            &[3, 2, 3, 2, 1, 1]
        } else {
            &[2, 1, 2, 1, 2, 1, 2, 1]
        };
        let mut state = Value::Null;
        for (version, take) in moves.iter().enumerate() {
            state = g.call(
                "match.move",
                json!({"match_id":id,"version":version,"take":take}),
                Some(&pair[version % 2]),
                200,
            )?;
        }
        ensure!(
            state["state"] == "finished"
                && state["version"] == moves.len()
                && g.call("wallet.get", json!({}), Some(&pair[1]), 200)? == json!({"coins":10}),
            "Pinned rules lost after restart"
        );
    }
    ensure!(
        g.call("admin.rule", rule(2, "check_removal"), admin, 200)?
            == json!({"active":1,"in_use":false}),
        "Stale revision in use"
    );
    g.stop()?;
    println!(
        "Pinned rules, rollback, dedicated server, one settlement after replay and restart OK"
    );
    Ok(())
}

pub fn studio_to_arena(root: &Path, env: &Env) -> Result<()> {
    let g = Game::start(&binary(root), env)?;
    let admin = Some(env["KELDRYON_ADMIN_TOKEN"].as_str());
    let issuer = g.call("admin.grant", json!({"role":"identity"}), admin, 200)?;
    let dispatcher = g.call("admin.grant", json!({"role":"dispatcher"}), admin, 200)?;
    let linked = || -> Result<Value> {
        let player = g.register()?;
        let subject = &token()?[..32];
        let proof = |purpose: &str, target: &Value| -> Result<Value> {
            let offered = g.call(
                "admin.identity_proof",
                json!({"purpose":purpose,"subject":subject,"target_id":target}),
                issuer["token"].as_str(),
                200,
            )?;
            Ok(json!({"provider":offered["provider"],"proof":offered["proof"]}))
        };
        let mut data = proof("link", &player["id"])?;
        data["secret"] = player["secret"].clone();
        g.call("auth.link", data, player["token"].as_str(), 200)?;
        g.call("auth.logout", json!({}), player["token"].as_str(), 200)?;
        let fresh = g.call(
            "auth.login_external",
            proof("login", &Value::Null)?,
            None,
            200,
        )?;
        ensure!(
            fresh["id"] == player["id"],
            "Linked identity changed player"
        );
        Ok(fresh)
    };
    let players = [linked()?, linked()?];
    let (id, tokens) = start_match_with(&g, &players, "arena")?;
    let route = g.call("match.route", json!({"match_id":id}), Some(tokens[0]), 200)?;
    ensure!(route["owner"] == route["node"], "Wrong regional owner");
    let issued = g.call(
        "admin.allocate",
        json!({"match_id":id,"server":"local"}),
        dispatcher["token"].as_str(),
        200,
    )?;
    let (outcome, _) = worker(root, &g, issued.clone(), tokens, 0)?;
    ensure!(
        g.call(
            "server.result",
            outcome,
            issued["server_token"].as_str(),
            200
        )?["recorded"]
            == true,
        "Missing studio receipt"
    );
    ensure!(
        g.call("wallet.get", json!({}), Some(tokens[0]), 200)? == json!({"coins":10}),
        "Missing studio reward"
    );
    ensure!(
        g.call("admin.nodes", json!({}), admin, 200)?["nodes"][0]["free"] == 1,
        "Worker not released"
    );
    g.stop()?;
    println!("Studio login, regional pairing, worker, award and release OK");
    Ok(())
}
