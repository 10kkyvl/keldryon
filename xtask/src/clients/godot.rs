use super::*;
use sha2::{Digest, Sha256};
use std::{
    io::{Seek, Write},
    os::unix::fs::PermissionsExt,
};
use tempfile::tempfile;

pub(super) fn executable(name: &str) -> Option<PathBuf> {
    let path = Path::new(name);
    let bin = if path.components().count() > 1 {
        path.to_path_buf()
    } else {
        env::split_paths(&env::var_os("PATH")?)
            .map(|dir| dir.join(name))
            .find(|p| {
                p.metadata()
                    .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
            })?
    };
    bin.canonicalize().ok()
}

fn addon(root: &Path, project: &Path) -> Result<()> {
    let target = project.join("addons/keldryon");
    fs::create_dir_all(&target)?;
    let source = root.join("addons/keldryon");
    for file in [
        "arena.gd",
        "client.gd",
        "guest.gd",
        "operations.gd",
        "rotation.gd",
        "LICENSE",
    ] {
        let path = source.join(file);
        ensure!(
            path.canonicalize()? == path && path.is_file(),
            "Unexpected Godot SDK path"
        );
        fs::copy(path, target.join(file))?;
    }
    Ok(())
}

pub(super) fn script(root: &Path, project: &Path, engine: &str, source: &Path) -> Result<Command> {
    let bin = executable(engine).context("Godot not found. Use --engine PATH.")?;
    fs::write(project.join("project.godot"), "config_version=5\n")?;
    addon(root, project)?;
    fs::copy(source, project.join("main.gd"))?;
    let mut cmd = Command::new(bin);
    cmd.current_dir(project)
        .arg("--headless")
        .arg("--path")
        .arg(project)
        .args(["--script", "res://main.gd"]);
    Ok(cmd)
}

fn scene(
    bin: &Path,
    project: &Path,
    show: bool,
    port: u16,
    host: bool,
    own: &Value,
    peer: &Value,
) -> Result<String> {
    let mut input = tempfile()?;
    let actor = json!({"port":port,"host":host,"name":own["name"],"secret":own["secret"],"id":own["id"],"peer":peer["id"]});
    writeln!(input, "{actor}")?;
    input.rewind()?;
    let mut cmd = Command::new(bin);
    cmd.current_dir(project)
        .env_clear()
        .env("HOME", project)
        .env("PATH", "/usr/bin:/bin")
        .env("LC_ALL", "C")
        .arg("--path")
        .arg(project)
        .stdin(input);
    if show {
        cmd.args(["--position", if host { "40,100" } else { "610,100" }]);
        for k in [
            "DISPLAY",
            "XAUTHORITY",
            "WAYLAND_DISPLAY",
            "XDG_RUNTIME_DIR",
        ] {
            if let Some(v) = env::var_os(k) {
                cmd.env(k, v);
            }
        }
    } else {
        cmd.arg("--headless");
    }
    cmd.args(["--", "--pair"]);
    if show {
        cmd.arg("--show");
    }
    let result = success(&mut cmd, 30)?;
    let mut reports = std::str::from_utf8(&result.stdout)?
        .lines()
        .filter_map(|line| line.strip_prefix("PAIR_OK "));
    let digest = reports
        .next()
        .context("Godot scene did not confirm a completed game")?;
    ensure!(
        result.stderr.is_empty() && digest.len() == 64 && reports.next().is_none(),
        "Invalid Godot scene output"
    );
    Ok(digest.to_owned())
}

fn play(root: &Path, engine: &Path, show: bool) -> Result<()> {
    let (pg, env) = project(root, "pair")?;
    let project = pg.path().join("Keldryon Pair");
    fs::create_dir(&project)?;
    for source in ["project.godot", "pair.tscn", "pair.gd"] {
        fs::copy(
            root.join("examples/godot").join(source),
            project.join(source),
        )?;
    }
    addon(root, &project)?;
    let bin = binary(root);
    let game = Game::start(&bin, &env)?;
    let (a, b) = (game.register()?, game.register()?);
    let reports = thread::scope(|scope| -> Result<_> {
        let left = scope.spawn(|| scene(engine, &project, show, game.port, true, &a, &b));
        let right = scene(engine, &project, show, game.port, false, &b, &a);
        Ok([
            left.join()
                .map_err(|_| anyhow::anyhow!("Godot peer interrupted"))??,
            right?,
        ])
    })?;
    let first = a["token"].as_str();
    let second = b["token"].as_str();
    let history = game.call("wallet.history", json!({}), second, 200)?;
    ensure!(
        history["items"]
            .as_array()
            .is_some_and(|rows| rows.len() == 1),
        "Expected one award"
    );
    let key = json!({"match_id":history["items"][0]["match_id"]});
    let mut state = game.call("match.get", key.clone(), first, 200)?;
    ensure!(
        state["state"] == "finished"
            && state["winner_id"] == b["id"]
            && state["version"] == 6
            && state["remaining"] == 0,
        "Unexpected match outcome"
    );
    state.sort_all_objects();
    let digest = format!("{:x}", Sha256::digest(serde_json::to_vec(&state)?));
    ensure!(
        reports.iter().all(|r| r == &digest),
        "Godot and server snapshots differ"
    );
    game.stop()?;

    let game = Game::start(&bin, &env)?;
    ensure!(
        game.call("match.get", key, second, 200)? == state,
        "Match changed on restart"
    );
    ensure!(
        game.call("wallet.get", json!({}), first, 200)? == json!({"coins":0})
            && game.call("wallet.get", json!({}), second, 200)? == json!({"coins":10})
            && game.call("leaderboard.me", json!({}), second, 200)? == json!({"rank":1,"score":1})
            && game.call("wallet.history", json!({}), second, 200)?["items"] == history["items"]
            && state["match_id"] == history["items"][0]["match_id"]
            && game.call("wallet.history", json!({}), first, 200)?["items"] == json!([]),
        "Mismatched post-restart awards"
    );
    game.stop()?;
    pg.close()?;
    println!(
        "Two Godot clients, private lobby, max ID/null, stale version, restored sessions, equal state and one award after restart OK"
    );
    Ok(())
}

pub fn godot(root: &Path, args: &[String]) -> Result<()> {
    let (mut engine, mut require, mut show) = ("godot", false, false);
    let mut it = args.iter();
    while let Some(opt) = it.next() {
        match opt.as_str() {
            "--engine" => engine = args_value(&mut it, opt)?,
            "--require-engine" => require = true,
            "--show" => show = true,
            _ => bail!("Usage: cargo xtask godot [--engine PATH] [--require-engine] [--show]"),
        }
    }
    crate::generate::run(root, &["--check".into()])?;
    println!("Generation checked for all six SDKs");
    let Some(bin) = executable(engine) else {
        ensure!(
            !require && !show && engine == "godot",
            "Godot unavailable. Use --engine PATH."
        );
        println!("SKIPPED Godot scene: engine unavailable");
        return Ok(());
    };
    let result = success(Command::new(&bin).arg("--version"), 10)?;
    let ver = regex::Regex::new(r"^(4\.8(?:\.\d+)?|4\.7\.2)\.stable(?:\.|$)")?;
    let branch = ver
        .captures(std::str::from_utf8(&result.stdout)?.trim())
        .context("Expected Godot 4.8 stable or 4.7.2 stable")?;
    println!("Running Godot {}", &branch[1]);
    let tmp = Builder::new().prefix("keldryon-guest-").tempdir()?;
    let mut cmd = script(root, tmp.path(), engine, &root.join("sdk/tests/guest.gd"))?;
    let game = Game::start(&binary(root), &local())?;
    let out = success(clean(&mut cmd, game.port), 25)?;
    game.stop()?;
    ensure!(
        std::str::from_utf8(&out.stdout)?
            .lines()
            .any(|s| s == "guest checks OK"),
        "Guest checks failed"
    );
    println!("Godot event validation, idle wait and disconnect OK");
    play(root, &bin, show)
}
