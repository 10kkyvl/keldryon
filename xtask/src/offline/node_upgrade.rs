//! Replace one worker while its peer continues writing to the same database.
use super::{directory, drill, random_hex, read, release, upgrade};
use crate::{
    database::{dump, game_env, new_cluster, recovery},
    game::{self, Env, Game},
    process::output,
};
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::{
    env, fs,
    io::Seek,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

const OLD: &str = "1.0.0";
const NEW: &str = "1.1.0";

fn preflight(node: &Path, bundle: &Path, journal: &str, version: &str) -> Result<()> {
    ensure!(
        journal == upgrade::current_journal(),
        "schema change needs owner review"
    );
    ensure!(
        release::status(node)?["current"] == OLD
            && release::number(version)? > release::number(OLD)?,
        "unexpected release"
    );
    let data = read(&bundle.join("keldryon"), release::BIN_LIMIT, None)?;
    ensure!(
        read(&bundle.join("manifest"), 128, None)? == release::manifest(version, &data).as_bytes(),
        "candidate mismatch"
    );
    Ok(())
}

fn select(node: &Path, bundle: &Path) -> Result<PathBuf> {
    // If the first switch committed without returning, reuse the same slot only after re-verifying it.
    let mut state = release::status(node)?;
    if state["current"] == OLD {
        state = release::install(node, bundle, NEW)?;
    }
    ensure!(
        state == json!({"current":NEW,"previous":OLD}),
        "unexpected selection"
    );
    ensure!(
        read(&node.join("current/manifest"), 128, None)?
            == read(&bundle.join("manifest"), 128, None)?,
        "unexpected build"
    );
    Ok(fs::read_link(node.join("current"))?)
}

fn refused<T>(result: Result<T>, expected: &str) -> Result<()> {
    ensure!(
        result.is_err_and(|e| e.to_string() == expected),
        "expected refusal: {expected}"
    );
    Ok(())
}

fn worker(base: &Env, name: &str) -> Env {
    let mut config = base.clone();
    config.insert("KELDRYON_NODE_NAME".into(), name.into());
    config.insert("KELDRYON_NODE_REGION".into(), "local".into());
    config.insert("KELDRYON_NODE_SLOTS".into(), "1".into());
    config
}

fn verify_backup(archive: &Path, store: &Path, expected: &Value) -> Result<()> {
    let mut input = tempfile::tempfile()?;
    serde_json::to_writer(&mut input, expected)?;
    input.rewind()?;
    let result = output(
        Command::new(env::current_exe()?)
            .arg("verify-backup")
            .arg(archive)
            .arg(store)
            .args(["--keep-days", "7"])
            .stdin(input),
        120,
    )?;
    ensure!(
        result.status.success() && result.stderr.is_empty(),
        "snapshot verification failed"
    );
    let report: Value = serde_json::from_slice(&result.stdout)?;
    ensure!(
        report["schema"] == 25
            && serde_json::from_slice::<Value>(&fs::read(store.join("latest.json"))?)? == report,
        "snapshot marker missing"
    );
    Ok(())
}

#[derive(Clone, Copy, PartialEq)]
enum Trial {
    Healthy,
    Interrupted,
    Rollback,
}

fn scenario(root: &Path, mode: Trial) -> Result<()> {
    let cluster = new_cluster()?;
    cluster.sql("postgres", "CREATE DATABASE studio OWNER keldryon")?;
    let key = random_hex::<32>()?;
    let mut base = game_env(&cluster, "studio");
    base.insert("KELDRYON_ADMIN_TOKEN".into(), key.clone());
    let dir = cluster.path();
    let executable = game::binary(root);
    let node = &dir.join("node");
    let binary = &node.join("current/keldryon");
    let previous = drill::signed(dir, &executable, OLD)?;
    let candidate = &drill::signed(dir, &executable, NEW)?;
    fs::remove_file(dir.join("private.pem"))?;
    release::init(node, &dir.join("public.pem"))?;
    release::install(node, &previous, OLD)?;
    game::migrate(binary, &base)?;
    let blue = worker(&base, "blue");
    let green = worker(&base, "green");
    let faults = mode == Trial::Interrupted;
    let peer = Game::start(&executable, &green)?;
    let info = |name: &str| -> Result<Value> {
        let result = peer.call("admin.nodes", json!({}), Some(&key), 200)?;
        result["nodes"]
            .as_array()
            .context("missing worker inventory")?
            .iter()
            .find(|n| n["name"] == name)
            .cloned()
            .context("missing worker")
    };
    let drain = |generation: u64, seconds: u64, status: u16| {
        peer.call(
            "admin.drain",
            json!({"name":"blue","generation":generation,"seconds":seconds}),
            Some(&key),
            status,
        )
    };
    let current = upgrade::ready_game(binary, &blue)?;
    let a = peer.register()?;
    let b = peer.register()?;
    let (left, right) = (recovery::token(&a)?, recovery::token(&b)?);
    let first = recovery::begin(&current, left, right)?;
    let initial = info("blue")?;
    ensure!(initial["active"] == 1, "unexpected active count");
    let generation = initial["generation"]
        .as_u64()
        .context("missing worker generation")?;
    let journal = cluster.sql("studio", upgrade::JOURNAL)?;
    if faults {
        refused(
            preflight(node, candidate, &format!("{journal}\n999"), NEW),
            "schema change needs owner review",
        )?;
        refused(
            preflight(node, candidate, &journal, OLD),
            "unexpected release",
        )?;
        ensure!(cluster.sql("studio", upgrade::JOURNAL)? == journal);
        ensure!(info("blue")?["drain_until"].is_null());
    }
    preflight(node, candidate, &journal, NEW)?;
    if faults {
        ensure!(drain(generation + 1, 60, 409)? == json!({"error":"conflict"}));
        ensure!(info("blue")?["drain_until"].is_null());
    }
    let draining = drain(generation, 60, 200)?;
    let deadline = &draining["drain_until"];
    ensure!(
        deadline.as_i64().is_some_and(|d| d > 0)
            && draining["active"] == 1
            && draining["free"] == 0
    );
    ensure!(drain(generation, 120, 200)?["drain_until"] == *deadline);
    let done = recovery::finish(&current, left, right, &first)?;
    ensure!(info("blue")?["active"] == 0);
    recovery::rewards(&peer, left, right, &[&done])?;
    let profile = peer.call(
        "profile.put",
        json!({"owner_id":b["id"],"version":0,"data":{"level":7}}),
        Some(right),
        200,
    )?;
    current.stop()?;

    let isolated = || -> Result<Value> {
        let row = info("blue")?;
        ensure!(
            row["drain_until"] == *deadline && row["free"] == 0 && row["active"] == 0,
            "worker resumed early"
        );
        Ok(row)
    };
    ensure!(isolated()?["alive"] == false);
    let store = &dir.join("copies");
    directory(store)?;
    let archive = &dir.join("before.dump");
    dump(&cluster, archive, "studio")?;
    let expected = json!({"name":b["name"],"secret":b["secret"],"profile":profile,"match_id":done["match_id"]});
    verify_backup(archive, store, &expected)?;
    // The peer commits this save after the verified backup. Even rollback must retain it.
    let mut change = profile.clone();
    change["data"] = json!({"level":8});
    let updated = peer.call("profile.put", change, Some(right), 200)?;
    ensure!(
        updated["version"]
            .as_u64()
            .context("missing saved version")?
            > profile["version"]
                .as_u64()
                .context("missing original version")?
    );
    if faults {
        let signature = candidate.join("manifest.sig");
        let valid = fs::read(&signature)?;
        fs::write(&signature, &valid[..valid.len() - 1])?;
        refused(select(node, candidate), "invalid signature size")?;
        fs::write(&signature, &valid)?;
        ensure!(release::status(node)?["current"] == OLD && isolated()?["alive"] == false);
        // Discard the response after a real install. Recovery sees only the committed marker.
        release::install(node, candidate, NEW)?;
        let committed = fs::read_link(node.join("current"))?;
        ensure!(release::slot_version(committed.to_str().context("invalid slot")?)? == NEW);
        ensure!(select(node, candidate)? == committed);
    }
    let selected = select(node, candidate)?;
    let mut slots = 0;
    for entry in fs::read_dir(node)? {
        if entry?
            .file_name()
            .as_encoded_bytes()
            .starts_with(b"slot-1.1.0-")
        {
            slots += 1;
        }
    }
    ensure!(slots == 1, "more than one candidate slot");
    if mode != Trial::Healthy {
        let failed = output(
            Command::new(binary)
                .env_clear()
                .envs(&blue)
                .env("KELDRYON_PORT", peer.port.to_string())
                .stdin(Stdio::null()),
            10,
        )?;
        ensure!(
            !failed.status.success()
                && String::from_utf8_lossy(&failed.stderr).contains("bind failed"),
            "expected occupied port refusal"
        );
        ensure!(
            isolated()?["generation"] == generation
                && isolated()?["alive"] == false
                && info("green")?["free"] == 1
        );
        if mode == Trial::Rollback {
            ensure!(release::rollback(node, OLD)? == json!({"current":OLD,"previous":null}));
        } else {
            ensure!(select(node, candidate)? == selected);
        }
    }

    let replacement = upgrade::ready_game(binary, &blue)?;
    let fresh = isolated()?;
    ensure!(
        fresh["alive"] == true
            && fresh["generation"] == generation + 1
            && fresh["node"] != initial["node"]
    );
    let label = if mode == Trial::Rollback { OLD } else { NEW };
    ensure!(release::status(node)?["current"] == label);
    let resume = |value: &Value| -> Result<Value> {
        ensure!(
            replacement.call("profile.get", json!({"owner_id":b["id"]}), Some(right), 200)?
                == *value,
            "control read mismatch"
        );
        ensure!(
            replacement.call(
                "match.get",
                json!({"match_id":done["match_id"]}),
                Some(left),
                200
            )? == done,
            "unexpected result"
        );
        ensure!(isolated()?["node"] == fresh["node"], "replacement changed");
        drain(generation + 1, 0, 200)
    };
    if faults {
        refused(resume(&profile), "control read mismatch")?;
        ensure!(drain(generation, 0, 409)? == json!({"error":"conflict"}));
        ensure!(isolated()?["alive"] == true);
        let c = peer.register()?;
        let d = peer.register()?;
        let c = recovery::token(&c)?;
        let d = recovery::token(&d)?;
        let other = recovery::begin(&peer, c, d)?;
        ensure!(info("green")?["active"] == 1 && isolated()?["alive"] == true);
        recovery::finish(&peer, c, d, &other)?;
    }
    ensure!(resume(&updated)?["free"] == 1);
    ensure!(drain(generation + 1, 0, 200)?["free"] == 1);
    let next = recovery::begin(&replacement, left, right)?;
    let route = peer.call(
        "match.route",
        json!({"match_id":next["match_id"]}),
        Some(left),
        200,
    )?;
    ensure!(route["owner"] == fresh["node"]);
    let won = recovery::finish(&replacement, left, right, &next)?;
    recovery::rewards(&peer, left, right, &[&won, &done])?;
    replacement.stop()?;
    ensure!(peer.call("profile.get", json!({"owner_id":b["id"]}), Some(right), 200)? == updated);
    ensure!(cluster.sql("studio", upgrade::JOURNAL)? == journal);
    peer.stop()?;
    cluster.close()?;
    Ok(())
}

pub fn node_upgrade(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask node-upgrade");
    for (mode, name) in [
        (Trial::Healthy, "healthy"),
        (Trial::Interrupted, "interrupted"),
        (Trial::Rollback, "rollback"),
    ] {
        scenario(root, mode).with_context(|| format!("Two-worker {name} rehearsal failed"))?;
        println!(
            "Two-worker {name} OK: drained finish, checked route, two awards, later save preserved"
        );
    }
    Ok(())
}
