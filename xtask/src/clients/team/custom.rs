//! Create the same starter users build. Only the integration check adds the fault binary.
use super::*;
use std::time::{Duration, Instant};

fn create(root: &Path, path: &Path) -> Result<()> {
    fs::create_dir(path).context("Choose a new directory for the game")?;
    let project = path.canonicalize()?;
    let root = root.canonicalize()?;
    let shared = project
        .components()
        .zip(root.components())
        .take_while(|(a, b)| a == b)
        .count();
    let mut relative = PathBuf::new();
    for _ in project.components().skip(shared) {
        relative.push("..");
    }
    relative.extend(root.components().skip(shared));
    let source = root.join("examples/custom-rules");
    let dependency =
        serde_json::to_string(relative.to_str().context("Expected UTF-8 project path")?)?;
    let manifest =
        fs::read_to_string(source.join("Cargo.toml.in"))?.replace("\"@KELDRYON@\"", &dependency);
    fs::create_dir(project.join("src"))?;
    fs::write(project.join("Cargo.toml"), manifest)?;
    fs::copy(root.join("Cargo.lock"), project.join("Cargo.lock"))?;
    fs::copy(source.join("game.rs"), project.join("src/main.rs"))?;
    Ok(())
}

fn begin(g: &Game, size: usize) -> Result<(Value, Vec<String>, Value)> {
    let players = player_group(g, 2 * size)?;
    let join = |members: &[Value]| {
        rpc(
            g,
            "team.join",
            prepare(g, members, "local")?,
            token(&members[0])?,
        )
    };
    ensure!(
        join(&players[..size])?["state"] == "queued",
        "Team did not queue"
    );
    let matched = join(&players[size..])?;
    ensure!(matched["state"] == "ready", "Team match not ready");
    let key = json!({"match_id":matched["match_id"]});
    let mut board = Value::Null;
    let mut tokens = Vec::new();
    for p in &players {
        board = rpc(
            g,
            "team.ready",
            add(&key, json!({"accept":true})),
            token(p)?,
        )?;
        tokens.push(token(p)?.to_owned());
    }
    ensure!(
        board["state"] == "playing" && board["version"] == 0,
        "Wrong custom game start"
    );
    let seats = board["seats"].as_array().context("Missing team seats")?;
    ensure!(
        seats.len() == players.len()
            && seats
                .iter()
                .enumerate()
                .all(|(i, s)| s["team"] == i / size + 1 && s["account_id"] == players[i]["id"]),
        "Custom seat mismatch"
    );
    Ok((key, tokens, board))
}

fn beacons(env: &Env, bin: &Path, faults: &Path, pg: &Cluster) -> Result<()> {
    let g = Game::start(bin, env)?;
    let (key, t, board) = begin(&g, 3)?;
    ensure!(
        board["ruleset"] == "beacons"
            && board["revision"] == 1
            && board["board"] == json!({"lit":vec![false;6]}),
        "Wrong beacons setup"
    );
    let action = |version, command| add(&key, json!({"version":version,"command":command}));
    for invalid in [
        json!({"beacon":1}),
        json!({"beacon":"0"}),
        json!({"beacon":0,"actor":1}),
    ] {
        ensure!(
            g.call("team.move", action(0, invalid), Some(&t[0]), 409)?
                == json!({"error":"conflict"}),
            "Unexpected beacon rejection"
        );
    }
    ensure!(
        rpc(&g, "team.get", key.clone(), &t[1])? == board,
        "Invalid beacon changed board"
    );
    let first = rpc(&g, "team.move", action(0, json!({"beacon":0})), &t[0])?;
    ensure!(
        first["board"] == json!({"lit":[true,false,false,false,false,false]})
            && first["version"] == 1,
        "Beacon did not light"
    );
    for version in [0, 1] {
        g.call(
            "team.move",
            action(version, json!({"beacon":0})),
            Some(&t[0]),
            409,
        )?;
    }
    ensure!(
        rpc(&g, "team.get", key.clone(), &t[3])? == first,
        "Duplicate beacon changed board"
    );
    g.stop()?;
    let incompatible = output(Command::new(faults).env_clear().envs(env), 8)?;
    ensure!(
        !incompatible.status.success()
            && incompatible.stdout.is_empty()
            && serde_json::from_slice::<Value>(&incompatible.stderr)?["event"] == "error",
        "Wrong ruleset loaded a live board"
    );

    let g = Game::start(bin, env)?;
    ensure!(
        rpc(&g, "team.get", key.clone(), &t[5])? == first,
        "Lost beacon after restart"
    );
    for (version, seat) in [(1, 4), (2, 1)] {
        let state = rpc(
            &g,
            "team.move",
            action(version, json!({"beacon":seat})),
            &t[seat],
        )?;
        ensure!(
            state["version"] == version + 1 && state["winner_team"].is_null(),
            "Premature beacon win"
        );
    }
    let finish = action(3, json!({"beacon":2}));
    let attempts = race(|| g.call_any("team.move", finish.clone(), Some(&t[2]), &[200, 409]))?;
    ensure!(
        attempts.contains(&json!({"error":"conflict"})),
        "Missing duplicate rejection"
    );
    let done = attempts
        .iter()
        .find(|v| v.get("version").is_some())
        .context("Missing beacon result")?;
    ensure!(
        done["state"] == "finished"
            && done["winner_team"] == 1
            && done["version"] == 4
            && done["board"] == json!({"lit":[true,true,true,false,true,false]}),
        "Wrong winner or board"
    );
    g.stop()?;
    let g = Game::start(bin, env)?;
    g.call("team.move", finish, Some(&t[2]), 409)?;
    for (seat, player) in t.iter().enumerate() {
        ensure!(
            rpc(&g, "team.get", key.clone(), player)? == *done,
            "Divergent board after restart"
        );
        ensure!(
            rpc(&g, "wallet.get", json!({}), player)? == json!({"coins":if seat<3{10}else{0}}),
            "Incorrect beacon reward"
        );
        let entry = add(
            &key,
            json!({"ruleset":"beacons","revision":1,"team":seat/3+1,"winner_team":1,"won":seat<3}),
        );
        ensure!(
            rpc(&g, "team.history", json!({}), player)?["items"] == json!([entry]),
            "Inconsistent team history"
        );
    }
    g.stop()?;
    ensure!(
        pg.sql_as(
            "custom",
            USER,
            "SELECT count(*) FROM keldryon.team_games WHERE winner_team=1 AND version=4"
        )? == "1"
            && pg.sql_as(
                "custom",
                USER,
                "SELECT count(*) FROM keldryon.wallet_ledger"
            )? == "3",
        "Missing or duplicate durable reward"
    );
    Ok(())
}

fn failures(env: &Env, bin: &Path) -> Result<()> {
    let g = Game::start(bin, env)?;
    let (key, t, initial) = begin(&g, 4)?;
    ensure!(
        initial["ruleset"] == "probe" && initial["revision"] == 7,
        "Wrong probe revision"
    );
    let probe = |name: &str, status, version| {
        g.call(
            "team.move",
            add(&key, json!({"version":version,"command":{"test":name}})),
            Some(&t[4]),
            status,
        )
    };
    ensure!(
        probe(&"é".repeat(507), 409, 0)? == json!({"error":"conflict"}),
        "UTF-8 bytes not counted"
    );
    for name in [
        "fail",
        "crash",
        "foreign",
        "unreadable",
        "overflow",
        "flood",
        "slow",
    ] {
        let start = Instant::now();
        ensure!(
            probe(name, 503, 0)? == json!({"error":"unavailable"})
                && start.elapsed() < Duration::from_secs(2),
            "Unexpected handling of {name}"
        );
        ensure!(
            rpc(&g, "team.get", key.clone(), &t[7])? == initial,
            "Failed rule changed board"
        );
    }
    ensure!(
        probe(&"x".repeat(1013), 200, 0)?["board"] == json!({"data":"x".repeat(1013)})
            && probe("boundary", 200, 1)?["board"] == json!({"data":"x".repeat(8181)})
            && probe("finish", 200, 2)?["winner_team"] == 2,
        "Boundary or finish failed"
    );
    g.stop()
}

pub fn custom_rules(root: &Path, args: &[String]) -> Result<()> {
    if let [flag, path] = args
        && flag == "--create"
    {
        return create(root, Path::new(path));
    }
    ensure!(
        args.is_empty(),
        "Usage: cargo xtask custom-rules [--create PATH]"
    );
    let work = Builder::new().prefix("studio game ").tempdir()?;
    let project = work.path().canonicalize()?.join("project");
    create(root, &project)?;
    fs::create_dir(project.join("src/bin"))?;
    fs::copy(
        root.join("examples/custom-rules/faults.rs"),
        project.join("src/bin/faults.rs"),
    )?;
    let target = project.join("target");
    success(
        Command::new("cargo")
            .current_dir(&project)
            .args(["build", "--offline", "--target-dir"])
            .arg(&target),
        240,
    )
    .context("Build the game server and cache its dependencies before custom-rules")?;
    let bin = target.join("debug/beacons");
    let faults = target.join("debug/faults");
    let bad = output(Command::new(&faults).env_clear().arg("incompatible"), 5)?;
    ensure!(
        !bad.status.success()
            && bad.stdout.is_empty()
            && serde_json::from_slice::<Value>(&bad.stderr)?
                == json!({"event":"error","reason":"incompatible game registration"}),
        "Unexpected registration response"
    );
    let (pg, env) = project_with(&bin, "custom")?;
    beacons(&env, &bin, &faults, &pg)?;
    failures(&env, &faults)?;
    pg.close()?;
    println!("Custom rules OK for 3v3, 4v4, restart, limits, failures and one result");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn starter_is_separate_from_faults_and_never_overwrites_an_existing_game() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let temp = tempfile::tempdir()?;
        let game = temp.path().join("Game with spaces");
        create(root, &game)?;
        let manifest: toml::Table = fs::read_to_string(game.join("Cargo.toml"))?.parse()?;
        let dep = manifest["dependencies"]["keldryon"]["path"]
            .as_str()
            .unwrap();
        assert!(!Path::new(dep).is_absolute());
        assert_eq!(game.join(dep).canonicalize()?, root.canonicalize()?);
        assert!(!game.join("src/bin").exists());
        fs::write(game.join("src/main.rs"), "owned")?;
        assert!(create(root, &game).is_err());
        assert_eq!(fs::read_to_string(game.join("src/main.rs"))?, "owned");
        Ok(())
    }
}
