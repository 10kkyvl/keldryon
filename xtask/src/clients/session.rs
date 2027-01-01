//! Expire a real session while the associated SDK waits for the database.
use super::peer::Peer;
use super::*;
use crate::database::projects::Projects;
use std::time::{Duration, Instant};

fn expire(projects: &Projects, actor: i64, operation: &str, peer: &mut Peer) -> Result<()> {
    // The save waits before authentication, the poll waits after it.
    let lock = match operation {
        "save" => format!("PERFORM FROM keldryon.accounts WHERE id={actor} FOR UPDATE;"),
        "wait" => "LOCK TABLE keldryon.notifications IN ACCESS EXCLUSIVE MODE;".to_owned(),
        _ => bail!("Invalid expiry operation"),
    };
    let hold = format!(
        "
        DO $$
        DECLARE deadline timestamptz := clock_timestamp() + interval '5 seconds';
        BEGIN
            {lock}
            PERFORM pg_advisory_xact_lock(384271, 0);
            WHILE NOT EXISTS (
                SELECT FROM pg_locks WHERE NOT granted
                AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
            ) LOOP
                IF clock_timestamp() > deadline THEN RAISE EXCEPTION 'Missing wait'; END IF;
                PERFORM pg_sleep(0.01);
            END LOOP;
            UPDATE keldryon.sessions SET expires_at=clock_timestamp()
            WHERE account_id={actor} AND expires_at > clock_timestamp();
            IF NOT FOUND THEN RAISE EXCEPTION 'Missing live session'; END IF;
        END $$;"
    );
    thread::scope(|scope| -> Result<()> {
        let task = scope.spawn(|| projects.sql("first", USER, &hold));
        let deadline = Instant::now() + Duration::from_secs(5);
        while projects.sql("first", USER, "SELECT pg_try_advisory_xact_lock(384271, 0)")? == "t" {
            ensure!(
                Instant::now() < deadline && !task.is_finished(),
                "Missing session fixture lock"
            );
            thread::sleep(Duration::from_millis(10));
        }
        peer.send(operation)?;
        let end = Instant::now() + Duration::from_secs(6);
        task.join()
            .map_err(|_| anyhow::anyhow!("Session fixture interrupted"))??;
        ensure!(Instant::now() <= end, "Session expiry timed out");
        Ok(())
    })
}

fn play(mut peer: Peer, game: &Game, admin: &str, projects: &Projects) -> Result<()> {
    // Wait for any compilation before starting the match's turn clock.
    let mut line = peer.line(240)?;
    if line.starts_with("Godot Engine ") {
        peer.expect("", 1)?;
        line = peer.line(8)?;
    }
    ensure!(line == "ready", "Session client did not signal readiness");
    let players = [game.register()?, game.register()?];
    let other = game.register()?;
    let account = &players[0];
    let (id, tokens) = start_match_with(game, &players, "sparks")?;
    for (version, take) in [3, 2, 3, 1].into_iter().enumerate() {
        game.call(
            "match.move",
            json!({"match_id":id,"version":version,"take":take}),
            Some(tokens[version % 2]),
            200,
        )?;
    }
    let actor = account["id"].as_i64().context("Player ID missing")?;
    let live = format!(
        "SELECT count(*) FROM keldryon.sessions WHERE account_id={actor} AND expires_at > clock_timestamp()"
    );
    let profile = format!(
        "SELECT version,data->>'level' FROM keldryon.player_data WHERE owner_id={actor} AND name=''"
    );
    let sql = |q: &str| projects.sql("first", USER, q);
    let count = || rpc_count(game, admin);
    let before = count()?;
    peer.send(&id.to_string())?;
    peer.send(tokens[0])?;
    peer.expect("saved", 8)?;
    ensure!(count()? == before + 3, "Expected three initial RPCs");
    let saved = sql(&profile)?;
    ensure!(saved.ends_with("|1"), "No level one profile");
    let resume = format!(
        "resume {}",
        account["secret"]
            .as_str()
            .context("Missing account credential")?
    );
    for operation in ["save", "wait"] {
        let before = count()?;
        expire(projects, actor, operation, &mut peer)?;
        if operation == "wait" {
            let changed = game.call(
                "friend.request",
                json!({"player_id":actor}),
                Some(tokens[1]),
                200,
            )?;
            ensure!(changed["changed"] == true, "Notification not delivered");
        }
        peer.expect("signed-out", 8)?;
        ensure!(
            count()? == before + if operation == "wait" { 2 } else { 1 },
            "Unexpected RPC on expiry"
        );
        ensure!(
            sql(&live)? == "0" && sql(&profile)? == saved,
            "Expired session changed profile or stayed active"
        );
        let before = count()?;
        peer.send(&resume)?;
        peer.expect("restored", 8)?;
        ensure!(
            count()? == before + 6 && sql(&live)? == "1",
            "Expected one confirmed login and five reads"
        );
    }
    let device = game.call(
        "auth.login",
        json!({"name":account["name"],"secret":account["secret"]}),
        None,
        200,
    )?;
    let token = device["token"].as_str();
    let sessions = game.call("auth.sessions", json!({}), token, 200)?;
    let mut previous = sessions["sessions"]
        .as_array()
        .context("Missing session list")?
        .iter()
        .filter(|s| s["current"] == false);
    let old = previous.next().context("No earlier session")?;
    ensure!(previous.next().is_none(), "Unexpected extra sessions");
    ensure!(
        game.call("auth.revoke", json!({"id":old["id"]}), token, 200)?["revoked"] == true,
        "Failed to revoke"
    );
    let before = count()?;
    peer.send("read")?;
    peer.expect("signed-out", 8)?;
    ensure!(
        count()? == before + 1 && sql(&live)? == "1",
        "Revocation retried or lost other session"
    );
    ensure!(
        game.call(
            "admin.access",
            json!({"id":actor,"disabled":true}),
            Some(admin),
            200
        )? == json!({"disabled":true,"revoked":1}),
        "Incorrect disable result"
    );
    let before = count()?;
    peer.send(&resume)?;
    peer.expect("denied", 8)?;
    ensure!(
        count()? == before + 1 && sql(&live)? == "0",
        "Disabled account regained access"
    );
    let before = count()?;
    peer.send(
        other["token"]
            .as_str()
            .context("Missing alternate account token")?,
    )?;
    peer.expect("session=ok", 8)?;
    peer.finish(8)?;
    ensure!(
        count()? == before + 6,
        "Unexpected RPC count for other account"
    );
    ensure!(
        game.call("auth.logout", json!({}), Some(tokens[1]), 200)?["revoked"] == true,
        "Logout failed"
    );
    ensure!(
        sql("SELECT count(*) FROM keldryon.sessions")? == "0" && sql(&profile)? == saved,
        "Live session or overwritten profile"
    );
    ensure!(
        sql(&format!(
            "SELECT count(*),sum(w.coins),sum(w.points),sum(g.quantity)
        FROM keldryon.wallet_ledger w JOIN keldryon.item_grants g USING (match_id,account_id)
        WHERE w.account_id={actor} AND w.match_id={id} AND g.item='victory_pin'"
        ))? == "1|10|1|1",
        "Unexpected session game rewards"
    );
    ensure!(
        sql(&format!(
            "SELECT count(*) FROM keldryon.notifications WHERE recipient_id={actor}"
        ))? == "1",
        "Unexpected notification count"
    );
    Ok(())
}

pub fn player_session(root: &Path, args: &[String]) -> Result<()> {
    let options = Options::parse(args, false)?;
    let cluster = Cluster::new()?;
    let projects = Projects::provision(root, &cluster)?;
    let mut env = projects.game("first", USER)?;
    env.insert("KELDRYON_METRICS".into(), "1".into());
    let game = Game::start(&binary(root), &env)?;
    for lang in CLIENTS {
        if options.language.is_some_and(|v| v != lang) {
            continue;
        }
        let work = Builder::new().prefix("keldryon-session-").tempdir()?;
        let mut cmd = example_cmd(root, work.path(), lang, "session", options.engine(), false)?;
        let peer = Peer::spawn(clean(&mut cmd, game.port))?;
        play(peer, &game, &env["KELDRYON_ADMIN_TOKEN"], &projects)
            .with_context(|| format!("{lang} session check failed"))?;
        println!("{lang} session=ok");
    }
    game.stop()?;
    drop(projects);
    cluster.close()
}
