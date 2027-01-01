//! Interrupt the local PostgreSQL link before writes and after commits. Each launch
//! uses a new process with its assignment and admin credential on a private pipe.
use super::*;
use crate::{checks::token, database::pg_link::private_link};
use std::{io::Read, os::unix::process::ExitStatusExt, sync::Barrier};

fn dispatcher() -> Result<()> {
    let (port, body, admin, status): (u16, Value, String, u16) =
        serde_json::from_reader(std::io::stdin().take(16384))?;
    let reply = crate::game::call_at(port, "admin.assign", body, Some(&admin), status)?;
    match (status, &reply["created"], &reply["error"]) {
        (200, Value::Bool(created), _) => println!("{created}"),
        (503, _, error) if error == "unavailable" => println!("unavailable"),
        _ => bail!("Unexpected dispatch reply"),
    }
    Ok(())
}

fn submit(port: u16, body: &Value, admin: &str, status: u16, expected: &str) -> Result<()> {
    let mut peer = Peer::spawn(
        Command::new(env::current_exe()?)
            .env_clear()
            .args(["assignment", "--dispatcher"]),
    )?;
    peer.send(&json!([port, body, admin, status]).to_string())?;
    peer.close_input();
    peer.expect(expected, 8)?;
    peer.finish(1)
}

pub fn assignment(root: &Path, args: &[String]) -> Result<()> {
    if args == ["--dispatcher"] {
        return dispatcher();
    }
    ensure!(args.is_empty(), "Usage: cargo xtask assignment");
    let (pg, mut env) = project(root, "assignments")?;
    let link = private_link(&pg, b"UPDATE keldryon.match_rules SET dispatched=true")?;
    env.insert(
        "KELDRYON_DATABASE_URL".into(),
        link.url("assignments", USER),
    );
    for (key, value) in [("NAME", "local"), ("REGION", "test"), ("SLOTS", "1")] {
        env.insert(format!("KELDRYON_NODE_{key}"), value.into());
    }
    let g = Game::start(&binary(root), &env)?;
    let admin = env["KELDRYON_ADMIN_TOKEN"].as_str();
    let owner = Some(admin);
    let free = || {
        g.call("admin.nodes", json!({}), owner, 200)?["nodes"][0]["free"]
            .as_u64()
            .context("Missing worker capacity")
    };
    let sql = |query: &str| pg.sql_as("assignments", USER, query);
    ensure!(free()? == 1, "Expected one empty slot");
    for fault in ["before_update", "after_commit"] {
        let (key, players) = start_match(&g, "arena")?;
        let id = &key["match_id"];
        let inspect = json!({"match_id":id,"server":"local","action":"inspect"});
        let cancel = json!({"match_id":id,"server":"local","action":"cancel"});
        let server = format!("arena_{}", token()?);
        let launch = json!({"match_id":id,"server":"local","server_token":server});
        ensure!(free()? == 0, "Unreserved assignment");
        link.arm(fault)?;
        submit(g.port, &launch, admin, 503, "unavailable")?;
        ensure!(link.offline() && !link.armed(), "Missing database cut");
        let committed = fault == "after_commit";
        ensure!(
            sql(&format!(
                "SELECT count(*) FROM keldryon.arena_dispatch WHERE match_id={id}"
            ))? == if committed { "1" } else { "0" },
            "Wrong assignment commit count"
        );
        link.reconnect();
        let status = g.call("admin.assignment", inspect.clone(), owner, 200)?;
        ensure!(
            status["state"] == if committed { "pending" } else { "available" },
            "Wrong state after restart"
        );
        submit(
            g.port,
            &launch,
            admin,
            200,
            if committed { "false" } else { "true" },
        )?;
        let receipt = g.call("admin.assign", launch.clone(), owner, 200)?;
        ensure!(
            receipt["created"] == false && free()? == 0,
            "Launch duplicated"
        );
        ensure!(
            g.call("admin.assignment", inspect.clone(), owner, 200)?["expires_at"]
                == status["expires_at"],
            "Retry extended a lease"
        );
        g.call(
            "admin.allocate",
            json!({"match_id":id,"server":"local"}),
            owner,
            409,
        )?;
        let report =
            json!({"match_id":id,"winner_id":receipt["first_id"],"ticks":8,"simulation_ns":400});
        let auth = Some(server.as_str());
        if committed {
            ensure!(
                g.call("server.started", key, auth, 200)?["started"] == true,
                "Committed worker could not start"
            );
            ensure!(
                g.call("admin.assignment", inspect.clone(), owner, 200)?["state"] == "started",
                "Worker not started"
            );
            g.call("admin.assign", launch, owner, 409)?;
            g.call("admin.assignment", cancel.clone(), owner, 409)?;
            ensure!(free()? == 0, "Slot released early");
            for recorded in [true, false] {
                ensure!(
                    g.call("server.result", report.clone(), auth, 200)?["recorded"] == recorded,
                    "Unexpected result replay"
                );
            }
            g.call("admin.assignment", cancel, owner, 409)?;
            ensure!(
                g.call("admin.assignment", inspect, owner, 200)?
                    == json!({"state":"finished","winner_id":receipt["first_id"],"expires_at":null}),
                "Finished assignment changed"
            );
        } else {
            let cancelled = || g.call("admin.assignment", cancel.clone(), owner, 200);
            ensure!(cancelled()?["state"] == "cancelled", "Cancel failed");
            g.call("server.started", key, auth, 409)?;
            g.call("server.result", report, auth, 409)?;
            ensure!(cancelled()?["state"] == "cancelled", "Cancel replay failed");
        }
        ensure!(
            free()? == 1
                && g.call("wallet.get", json!({}), Some(&players[0]), 200)?["coins"]
                    == if committed { 10 } else { 0 },
            "Slot or award mismatch"
        );
        println!("{fault} dispatcher restarted, one assignment and one released slot");
    }
    let (mut key, mut players) = start_match(&g, "arena")?;
    let job = g.call(
        "admin.allocate",
        json!({"match_id":key["match_id"],"server":"race"}),
        owner,
        200,
    )?;
    let cancel = json!({"match_id":key["match_id"],"server":"race","action":"cancel"});
    let gate = Barrier::new(2);
    let (started, cancelled) = thread::scope(|scope| -> Result<_> {
        let start = scope.spawn(|| {
            gate.wait();
            g.call_any(
                "server.started",
                key.clone(),
                job["server_token"].as_str(),
                &[200, 409],
            )
        });
        gate.wait();
        let cancelled = g.call_any("admin.assignment", cancel, owner, &[200, 409])?;
        Ok((
            start
                .join()
                .map_err(|_| anyhow::anyhow!("Launch interrupted"))??,
            cancelled,
        ))
    })?;
    let released = cancelled.get("state").is_some();
    ensure!(
        started.get("started").is_some() != released && free()? == u64::from(released),
        "Launch and cancellation disagreed"
    );
    if released {
        (key, players) = start_match(&g, "arena")?;
        let job = g.call(
            "admin.allocate",
            json!({"match_id":key["match_id"],"server":"expiry"}),
            owner,
            200,
        )?;
        ensure!(
            g.call(
                "server.started",
                key.clone(),
                job["server_token"].as_str(),
                200
            )?["started"]
                == true,
            "Expiry worker not started"
        );
    }
    let guest = g.register()?;
    let id = &key["match_id"];
    sql(&format!(
        "UPDATE keldryon.arena_dispatch SET issued_at=statement_timestamp()-interval '11 seconds' WHERE match_id={id}"
    ))?;
    ensure!(
        g.call("arena.ticket", key.clone(), Some(&players[0]), 404)?
            == json!({"error":"ticket_expired"}),
        "No ticket expiry"
    );
    ensure!(
        g.call("arena.ticket", key.clone(), guest["token"].as_str(), 404)?
            == json!({"error":"not_found"}),
        "Foreign ticket details exposed"
    );
    println!("Legacy start/cancel race OK");
    let expire = |id: &Value| {
        sql(&format!(
            "UPDATE keldryon.matches SET deadline=statement_timestamp() WHERE match_id={id}"
        ))
    };
    expire(id)?;
    ensure!(free()? == 1, "Slot held after expiry");
    let (key, players) = start_match(&g, "arena")?;
    let id = &key["match_id"];
    let mut job = g.call(
        "admin.allocate",
        json!({"match_id":id,"server":"interrupted"}),
        owner,
        200,
    )?;
    let token = job
        .as_object_mut()
        .and_then(|o| o.remove("server_token"))
        .context("Missing token")?;
    let auth = token.as_str();
    let mut worker = Worker::launch(root, job, String::new())?;
    ensure!(
        g.call("server.started", key.clone(), auth, 200)?["started"] == true,
        "No live worker"
    );
    worker.peer.child.kill()?;
    ensure!(
        crate::process::wait(&mut worker.peer.child, 3)?.signal() == Some(libc::SIGKILL),
        "Worker did not terminate"
    );
    ensure!(free()? == 0, "Premature release after SIGKILL");
    expire(id)?;
    ensure!(
        free()? == 1
            && g.call(
                "admin.assignment",
                json!({"match_id":id,"server":"interrupted","action":"inspect"}),
                owner,
                200
            )?["state"]
                == "expired",
        "Interrupted slot not released"
    );
    g.call("server.started", key.clone(), auth, 409)?;
    g.call(
        "server.result",
        json!({"match_id":id,"winner_id":worker.setup["first_id"],"ticks":1,"simulation_ns":1}),
        auth,
        409,
    )?;
    ensure!(
        free()? == 1 && g.call("wallet.get", json!({}), Some(&players[0]), 200)?["coins"] == 0,
        "Late result changed slot or wallet"
    );
    println!("Worker SIGKILL held slot until simulated expiry, no late result");
    g.stop()?;
    link.close()?;
    pg.close()
}
