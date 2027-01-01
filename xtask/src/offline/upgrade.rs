//! Exercise distinct trusted builds and retain the original database as a control.
use super::{control, directory, drill, private, process::ready, read, release, user};
use crate::{
    database::{dump, game_env, new_cluster, recovery, restore},
    game::{self, Env, Game},
    process::output,
};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

#[path = "previous.rs"]
mod previous;

const NEW: &str = "0.4.0";
pub(super) const JOURNAL: &str = "SELECT version FROM keldryon.schema_migrations ORDER BY version";
const TARGET: u32 = 25;

fn journal(size: u32) -> String {
    (1..=size)
        .map(|n| n.to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn current_journal() -> String {
    journal(TARGET)
}

fn check_build(path: &Path, label: &str) -> Result<()> {
    let info = path
        .symlink_metadata()
        .with_context(|| format!("Upgrade unverified. Missing or unreadable {label} build"))?;
    // SAFETY: geteuid has no preconditions.
    let user = unsafe { libc::geteuid() };
    ensure!(
        info.is_file()
            && info.uid() == user
            && info.mode() & 0o022 == 0
            && info.mode() & 0o100 != 0
            && (1..=release::BIN_LIMIT).contains(&info.len()),
        "Expected a private, trusted {label} executable"
    );
    Ok(())
}

fn stage(folder: &Path, builds: &[(&Path, &str)]) -> Result<PathBuf> {
    directory(folder)?;
    let workspace = folder.join("studio");
    for &(binary, label) in builds {
        drill::signed(folder, binary, label)?;
    }
    fs::remove_file(folder.join("private.pem"))?;
    control::enroll(&workspace, &folder.join("public.pem"))?;
    for &(_, label) in builds {
        fs::rename(folder.join(label), workspace.join("bundles").join(label))?;
    }
    Ok(workspace)
}

fn switch(workspace: &Path, op: &str, version: &str, previous: Option<&str>) -> Result<()> {
    let token = read(&workspace.join("access.token"), 65, Some(0o400))?;
    let request = drill::request(
        &token,
        op,
        &format!("{op}-{}", version.replace('.', "-")),
        Some(version),
    );
    let result = control::request(workspace, &request)?;
    ensure!(
        result == json!({"current":version,"previous":previous})
            && release::status(&workspace.join("node"))? == result,
        "wrong release selected"
    );
    Ok(())
}

fn launch(binary: &Path, game: &Env, migrate: bool, reject: bool) -> Result<()> {
    let mut command = Command::new(binary);
    if migrate {
        command.arg("migrate");
    }
    let result = output(command.env_clear().envs(game).stdin(Stdio::null()), 20)?;
    if reject {
        let error = json!({"event":"error","reason":"database unavailable or incompatible schema, check configuration and migrations"});
        ensure!(
            result.status.code() == Some(1)
                && result.stdout.is_empty()
                && serde_json::from_slice::<Value>(&result.stderr).is_ok_and(|v| v == error),
            "Expected an incompatible schema refusal"
        );
    } else {
        ensure!(
            result.status.success()
                && result.stdout == b"{\"event\":\"migrated\"}\n"
                && result.stderr.is_empty(),
            "Migration failed"
        );
    }
    Ok(())
}

pub(super) fn ready_game(binary: &Path, game: &Env) -> Result<Game> {
    let running = Game::start(binary, game)?;
    ready(running.port).context("Game not ready")?;
    Ok(running)
}

fn verify_rollback(game: Game, s: &recovery::Snapshot) -> Result<()> {
    let first = recovery::sign_in(&game, &s.players[0])?;
    let second = recovery::sign_in(&game, &s.players[1])?;
    let a = recovery::token(&first)?;
    let b = recovery::token(&second)?;
    recovery::records(&game, a, b, &s.profile, &s.save)?;
    ensure!(
        recovery::rewards(&game, a, b, &[&s.done])? == s.history,
        "rollback history mismatch"
    );
    for turn in [&s.done, &s.playing] {
        ensure!(
            game.call(
                "match.get",
                json!({"match_id":turn["match_id"]}),
                Some(a),
                200
            )? == *turn,
            "rollback match changed"
        );
    }
    for token in [a, b] {
        ensure!(game.call("auth.logout", json!({}), Some(token), 200)? == json!({"revoked":true}));
    }
    game.stop()
}

fn drill(previous: &Path, old: &str, new: &Path, clients: Option<(&Path, &str)>) -> Result<()> {
    let source = journal(match old {
        "0.1.0" => 8,
        "0.2.0" => 10,
        "0.3.0" => 15,
        "0.4.0" if clients.is_some() => 18,
        _ => bail!("unsupported previous version"),
    });
    let cluster = new_cluster()?;
    let root = cluster.path();
    // Different unpublished 0.4.0 builds require separate pins and workspaces.
    let initial = if clients.is_some() {
        stage(&root.join("before"), &[(previous, old)])?
    } else {
        stage(&root.join("before"), &[(previous, old), (new, NEW)])?
    };
    let original_binary = initial.join("node/current/keldryon");
    cluster.sql("postgres", "CREATE DATABASE original OWNER keldryon")?;
    let original = game_env(&cluster, "original");
    switch(&initial, "install", old, None)?;
    launch(&original_binary, &original, true, false)?;
    ensure!(
        cluster.sql("original", JOURNAL)? == source,
        "Expected the {old} schema"
    );
    let game = ready_game(&original_binary, &original)?;
    let snapshot = recovery::seed(&game)?;
    game.stop()?;
    let archive = root.join("before.dump");
    dump(&cluster, &archive, "original")?;
    private(&archive.metadata()?, 0o600)?;
    let sessions = "SELECT count(*) FROM keldryon.sessions";
    ensure!(cluster.sql("original", sessions)? == "2");
    let restored = |name: &str| -> Result<Env> {
        restore(&cluster, &archive, name)?;
        ensure!(
            cluster.sql(name, JOURNAL)? == source && cluster.sql(name, sessions)? == "0",
            "invalid pre-migration copy"
        );
        Ok(game_env(&cluster, name))
    };
    let fallback = restored("fallback")?;
    verify_rollback(ready_game(&original_binary, &fallback)?, &snapshot)?;
    ensure!(cluster.sql("fallback", sessions)? == "0");

    let workspace = if clients.is_some() {
        let staged = stage(&root.join("after"), &[(new, NEW)])?;
        switch(&staged, "install", NEW, None)?;
        staged
    } else {
        switch(&initial, "install", NEW, Some(old))?;
        initial.clone()
    };
    let binary = &workspace.join("node/current/keldryon");
    let candidate = restored("candidate")?;
    launch(binary, &candidate, false, true)?;
    ensure!(cluster.sql("candidate", JOURNAL)? == source);

    // Late refusal must roll the entire DDL transaction back.
    let broken = restored("broken")?;
    cluster.sql(
        "broken",
        "INSERT INTO keldryon.schema_migrations(version) VALUES (999)",
    )?;
    launch(binary, &broken, true, true)?;
    ensure!(cluster.sql("broken", JOURNAL)? == format!("{source}\n999"));
    let mut absent = vec![
        "match_snapshots",
        "match_commands",
        "request_windows",
        "arena_snapshots",
        "team_games",
        "match_finishes",
        "incidents",
    ];
    if old != NEW {
        absent.extend([
            "cluster_nodes",
            "secret_rotations",
            "rule_defaults",
            "arena_dispatch",
        ]);
    }
    if matches!(old, "0.1.0" | "0.2.0") {
        absent.extend(["staff", "item_grants", "party_members"]);
    }
    if old == "0.1.0" {
        absent.extend(["match_leases", "budget_policy"]);
    }
    for table in absent {
        ensure!(
            cluster.sql(
                "broken",
                &format!("SELECT to_regclass('keldryon.{table}') IS NULL")
            )? == "t",
            "failed migration left {table}"
        );
    }

    launch(binary, &candidate, true, false)?;
    ensure!(
        cluster.sql("candidate", JOURNAL)? == current_journal(),
        "Expected the 0.4.0 schema"
    );
    ensure!(
        cluster.sql(
            "candidate",
            "SELECT count(*) FROM keldryon.match_rules WHERE ruleset='sparks' AND revision=1"
        )? == "2"
    );
    let grants = "SELECT count(*) FROM keldryon.item_grants";
    ensure!(cluster.sql("candidate", grants)? == "1");
    let game = ready_game(binary, &candidate)?;
    recovery::verify(&game, &snapshot)?;
    game.stop()?;
    ensure!(cluster.sql("candidate", grants)? == "1");
    if let Some((source, engine)) = clients {
        let game = ready_game(binary, &candidate)?;
        previous::profiles(source, engine, game.port)?;
        game.stop()?;
        let profiles =
            "SELECT count(*) FROM keldryon.player_data WHERE name='' AND data->>'level'='1'";
        ensure!(
            cluster.sql("candidate", profiles)? == "5" && cluster.sql("fallback", profiles)? == "0"
        );
        control::revoke(&workspace)?;
    } else {
        switch(&workspace, "rollback", old, None)?;
    }
    control::revoke(&initial)?;
    launch(&original_binary, &candidate, false, true)?;
    verify_rollback(ready_game(&original_binary, &fallback)?, &snapshot)?;
    let rewards = "SELECT count(*) FROM keldryon.wallet_ledger";
    ensure!(
        cluster.sql("candidate", JOURNAL)? == current_journal()
            && cluster.sql("candidate", rewards)? == "2"
    );
    for name in ["original", "fallback"] {
        ensure!(cluster.sql(name, JOURNAL)? == source && cluster.sql(name, rewards)? == "1");
    }
    cluster.close()
}

pub fn upgrade(root: &Path, args: &[String]) -> Result<()> {
    let mut candidate = false;
    let (mut binary, mut engine, mut report, mut label) = (None, None, None, None);
    let mut options = args.iter().map(String::as_str);
    while let Some(flag) = options.next() {
        let (name, value) = flag
            .split_once('=')
            .map_or((flag, None), |(key, value)| (key, Some(value)));
        let slot = match name {
            "--candidate" if !candidate && value.is_none() => {
                candidate = true;
                continue;
            }
            "--report" => &mut report,
            "--engine" => &mut engine,
            "--from-version" => &mut label,
            "--help" | "-h" => {
                println!(
                    "upgrade [--from-version 0.1.0|0.2.0|0.3.0] PREVIOUS\nupgrade --candidate --engine GODOT --report FILE"
                );
                return Ok(());
            }
            _ if !flag.starts_with('-') && binary.is_none() => {
                binary = Some(flag);
                continue;
            }
            _ => bail!("Unexpected upgrade argument"),
        };
        ensure!(slot.is_none(), "Duplicate upgrade option");
        let item = value
            .or_else(|| options.next())
            .context("Expected upgrade argument")?;
        ensure!(
            !item.is_empty() && !item.starts_with('-'),
            "Invalid upgrade argument"
        );
        *slot = Some(item);
    }
    user()?;
    let current = game::binary(root);
    if candidate {
        let (None, Some(engine), Some(report), None) = (binary, engine, report, label) else {
            bail!("--candidate needs --engine and a new --report file, without a binary");
        };
        previous::candidate(root, &current, engine, Path::new(report))?;
        println!("Previous clients, migration and rollback verified");
    } else {
        let (Some(binary), None, None) = (binary, engine, report) else {
            bail!("Upgrade unverified. Provide a trusted previous binary or use --candidate");
        };
        let old = label.unwrap_or("0.1.0");
        let previous = Path::new(binary);
        check_build(previous, old)?;
        check_build(&current, NEW)?;
        ensure!(
            fs::read(previous)? != fs::read(&current)?,
            "Upgrade unverified. Identical binaries"
        );
        drill(previous, old, &current, None)?;
        println!(
            "Signed {old} -> {NEW} -> {old} OK, failed migration rolled back, later writes isolated"
        );
    }
    Ok(())
}
