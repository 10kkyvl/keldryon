//! Run the documented client programs against the local binary. Use disposable accounts only.
mod admission;
mod arena;
mod cluster;
mod edge;
mod godot;
mod lobby;
mod peer;
mod program;
mod session;
mod team;
mod unity;

pub use admission::admission;
pub use arena::{arena, arena_clients, assignment, dispatch, installed_arena, studio_to_arena};
pub use cluster::cluster;
pub use edge::{edge, installed_edge};
pub use godot::godot;
pub use lobby::lobby_room;
pub use session::player_session;
pub use team::{custom_rules, team_game, team_smoke};
pub use unity::unity;

use crate::{
    checks::{accounts, local},
    game::{Env, Game, binary, migrate},
    pg::Cluster,
    process::output,
};
use anyhow::{Context, Result, bail, ensure};
use program::Client;
use serde_json::{Value, json};
use std::{
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Output, Stdio},
    thread,
};
use tempfile::Builder;

const CLIENTS: [&str; 5] = ["ts", "go", "lua", "rust", "godot"];
const HTTP: [&str; 4] = ["lua", "ts", "go", "rust"];
const USER: &str = "keldryon";

fn project(root: &Path, db: &str) -> Result<(Cluster, Env)> {
    project_with(&binary(root), db)
}

fn project_with(bin: &Path, db: &str) -> Result<(Cluster, Env)> {
    let pg = Cluster::new()?;
    ensure!(
        pg.sql("postgres", "SHOW server_version_num")?
            .parse::<u32>()?
            / 10000
            == 16,
        "Use PostgreSQL 16 for client checks"
    );
    pg.sql("postgres", "CREATE ROLE keldryon LOGIN")?;
    pg.sql("postgres", &format!("CREATE DATABASE {db} OWNER keldryon"))?;
    let env = accounts(&pg, db, USER)?;
    migrate(bin, &env)?;
    Ok((pg, env))
}

fn clean(cmd: &mut Command, port: u16) -> &mut Command {
    cmd.env_clear()
        .env("PORT", port.to_string())
        .stdin(Stdio::null());
    for name in [
        "PATH",
        "HOME",
        "TMPDIR",
        "LUA_PATH",
        "LUA_CPATH",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "GOPATH",
        "GOCACHE",
    ] {
        if let Some(value) = env::var_os(name) {
            cmd.env(name, value);
        }
    }
    cmd
}

fn success(cmd: &mut Command, seconds: u64) -> Result<Output> {
    let out = output(cmd, seconds)?;
    ensure!(
        out.status.success(),
        "Client command failed ({})",
        out.status
    );
    Ok(out)
}

fn args_value<'a>(params: &mut std::slice::Iter<'a, String>, option: &str) -> Result<&'a str> {
    params
        .next()
        .map(String::as_str)
        .filter(|s| !s.is_empty() && !s.starts_with("--"))
        .with_context(|| format!("Missing value for {option}"))
}

#[derive(Default)]
struct Options<'a> {
    engine: Option<&'a str>,
    language: Option<&'a str>,
    mode: Option<&'a str>,
}

impl<'a> Options<'a> {
    fn parse(args: &'a [String], examples: bool) -> Result<Self> {
        let mut opt = Options::default();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            match arg.as_str() {
                "--engine" if opt.engine.is_none() => opt.engine = Some(args_value(&mut it, arg)?),
                "--sdk" | "--guest" | "--resume" | "--rotation" | "--replay"
                    if examples && opt.mode.is_none() =>
                {
                    opt.mode = Some(&arg[2..])
                }
                lang if CLIENTS.contains(&lang) && opt.language.is_none() => {
                    opt.language = Some(lang)
                }
                _ => bail!("Unexpected or duplicate client option"),
            }
        }
        Ok(opt)
    }

    fn engine(&self) -> &str {
        self.engine.unwrap_or("godot")
    }
}

fn example_cmd(
    root: &Path,
    work: &Path,
    language: &str,
    name: &str,
    engine: &str,
    http: bool,
) -> Result<Command> {
    let mut cmd = Command::new(match language {
        "godot" => {
            return godot::script(
                root,
                work,
                engine,
                &root.join(format!("sdk/examples/{name}.gd")),
            );
        }
        "ts" => "node",
        "lua" => "lua",
        "go" => "go",
        "rust" => "cargo",
        _ => bail!("Unknown client"),
    });
    let folder = match (http, language) {
        (true, _) => root.to_path_buf(),
        (_, "ts") => root.join("sdk"),
        _ => root.join("sdk").join(language),
    };
    cmd.current_dir(folder);
    match (http, language) {
        (true, "rust") => cmd.args([
            "run",
            "--locked",
            "--quiet",
            "--manifest-path",
            "examples/http/rust/Cargo.toml",
        ]),
        (true, "go") => cmd.args(["run", "examples/http/profile.go"]),
        (true, "ts") => cmd.arg("examples/http/profile.mts"),
        (true, "lua") => cmd.arg("examples/http/profile.lua"),
        (false, "rust") => cmd.args(["run", "--locked", "--quiet", "--example", name]),
        (false, "go") => cmd.arg("run").arg(format!("./examples/{name}")),
        (false, "ts") => cmd.arg(format!("examples/{name}.mts")),
        (false, "lua") => cmd.arg(format!("examples/{name}.lua")),
        _ => bail!("Unknown example"),
    };
    Ok(cmd)
}

fn run_example(root: &Path, lang: &str, mode: &str, port: u16, engine: &str) -> Result<()> {
    let (name, expected) = match mode {
        "http" | "sdk" => ("profile", "level=1"),
        "guest" => (mode, "guest=ok"),
        "resume" => (mode, "resume=ok"),
        "rotation" => (mode, "rotation=ok"),
        "replay" => (mode, "replay=ok"),
        _ => bail!("Unsupported example mode"),
    };
    let work = Builder::new().prefix("keldryon-example-").tempdir()?;
    let mut cmd = example_cmd(root, work.path(), lang, name, engine, mode == "http")?;
    let result = success(
        clean(&mut cmd, port),
        if lang == "godot" { 40 } else { 240 },
    )
    .with_context(|| format!("Could not run {lang} {mode}. Check the client toolchain."))?;
    let mut lines = std::str::from_utf8(&result.stdout)?
        .trim()
        .lines()
        .filter(|s| lang != "godot" || (!s.is_empty() && !s.starts_with("Godot Engine ")));
    ensure!(
        lines.next() == Some(expected) && lines.next().is_none(),
        "Unexpected {lang} {mode} example output"
    );
    println!("{lang} {expected}");
    Ok(())
}

pub fn examples(root: &Path, args: &[String]) -> Result<()> {
    let options = Options::parse(args, true)?;
    let mode = options.mode.unwrap_or("http");
    let clients = match (mode, options.language) {
        ("http", Some("godot")) => bail!("Use --sdk for Godot"),
        (_, Some(lang)) => vec![lang],
        ("http", None) => HTTP.to_vec(),
        (_, None) if options.engine.is_some() => CLIENTS.to_vec(),
        _ => CLIENTS[..4].to_vec(),
    };
    let (pg, env) = if matches!(mode, "guest" | "resume") {
        (None, local())
    } else {
        let (pg, env) = project(root, "examples")?;
        (Some(pg), env)
    };
    let game = Game::start(&binary(root), &env)?;
    for lang in &clients {
        run_example(root, lang, mode, game.port, options.engine())?;
    }
    game.stop()?;
    if let Some(pg) = pg {
        let sql = |q| pg.sql_as("examples", USER, q);
        let rows = match mode {
            "replay" => Some("SELECT count(*) FROM keldryon.object_receipts"),
            "rotation" => None,
            _ => Some(
                "SELECT count(*) FROM keldryon.player_data WHERE name='' AND data->>'level'='1'",
            ),
        };
        if let Some(query) = rows {
            ensure!(
                sql(query)? == clients.len().to_string(),
                "Incorrect saved profile or receipt count"
            );
        }
        ensure!(
            sql("SELECT count(*) FROM keldryon.sessions")? == "0",
            "Live session after examples"
        );
        pg.close()?;
    }
    Ok(())
}

fn rpc_count(game: &Game, admin: &str) -> Result<u64> {
    let request = format!(
        "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin}\r\nConnection: close\r\n\r\n"
    );
    let (_, body) = crate::game::http(game.port, request.as_bytes(), &[200])?;
    serde_json::from_slice::<Value>(&body)?["rpc"]["count"]
        .as_u64()
        .context("Missing RPC count")
}

pub fn start_match(game: &Game, ruleset: &str) -> Result<(Value, [String; 2])> {
    let players = [game.register()?, game.register()?];
    let (id, tokens) = start_match_with(game, &players, ruleset)?;
    Ok((json!({"match_id":id}), tokens.map(str::to_owned)))
}
fn start_match_with<'a>(
    game: &Game,
    players: &'a [Value; 2],
    ruleset: &str,
) -> Result<(i64, [&'a str; 2])> {
    let tokens = [
        players[0]["token"]
            .as_str()
            .context("First player token missing")?,
        players[1]["token"]
            .as_str()
            .context("Second player token missing")?,
    ];
    let settings = json!({"region":"test","turn_seconds":60,"ruleset":ruleset});
    ensure!(
        game.call("queue.join", settings.clone(), Some(tokens[0]), 200)?["state"] == "queued",
        "First player did not queue"
    );
    let id = game.call("queue.join", settings, Some(tokens[1]), 200)?["match_id"]
        .as_i64()
        .context("Match ID missing")?;
    let accept = json!({"match_id":id,"accept":true});
    game.call("match.ready", accept.clone(), Some(tokens[0]), 200)?;
    let state = game.call("match.ready", accept, Some(tokens[1]), 200)?;
    ensure!(
        state["state"] == "playing" && state["version"] == 0,
        "Game did not start at version zero"
    );
    Ok((id, tokens))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn example_options() {
        let args = [
            "--resume".into(),
            "godot".into(),
            "--engine".into(),
            "Godot 4.8".into(),
        ];
        let opts = Options::parse(&args, true).unwrap();
        assert_eq!(opts.language, Some("godot"));
        assert_eq!(opts.mode, Some("resume"));
        assert_eq!(opts.engine(), "Godot 4.8");
        assert!(Options::parse(&args, false).is_err());
        assert!(Options::parse(&["--sdk".into(), "--resume".into()], true).is_err());
        assert!(Options::parse(&["--engine".into()], true).is_err());
    }
}
