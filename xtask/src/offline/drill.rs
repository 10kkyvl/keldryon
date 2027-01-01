//! Real signed installations in private temporary directories.
use super::process::{openssl, probe};
use super::{
    check_directory, control as owner, directory, identity, locked, private, random_hex, read,
    release, write,
};
use crate::game;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::env;
use std::fs::{self, Permissions};
use std::io::{Seek, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

const OLD: &str = "1.0.0";
const NEW: &str = "1.1.0";

pub(super) fn scratch() -> Result<tempfile::TempDir> {
    let dir = tempfile::Builder::new()
        .prefix("offline test ")
        .permissions(Permissions::from_mode(0o700))
        .tempdir()?;
    check_directory(dir.path())?;
    Ok(dir)
}

pub(super) fn signed(root: &Path, binary: &Path, version: &str) -> Result<PathBuf> {
    release::number(version)?;
    check_directory(root)?;
    let key = root.join("private.pem");
    if !key.try_exists()? {
        write(&key, &openssl(&["genrsa", "2048"], &[], b"")?, 0o400)?;
        write(
            &root.join("public.pem"),
            &openssl(&["rsa", "-pubout", "-in"], &[&key], b"")?,
            0o400,
        )?;
    }
    let folder = root.join(version);
    directory(&folder)?;
    write(&folder.join("keldryon"), &fs::read(binary)?, 0o600)?;
    release::prepare(&folder, version)?;
    let info = fs::read(folder.join("manifest"))?;
    let signature = openssl(&["dgst", "-sha256", "-sign"], &[&key], &info)?;
    write(&folder.join("manifest.sig"), &signature, 0o600)?;
    Ok(folder)
}

fn permissions(path: &Path, mode: u32) -> Result<()> {
    fs::set_permissions(path, Permissions::from_mode(mode))?;
    Ok(())
}

fn rejected<T>(pointer: &Path, attempt: impl FnOnce() -> Result<T>) -> Result<()> {
    let before = fs::read_link(pointer)?;
    ensure!(attempt().is_err(), "operation unexpectedly succeeded");
    ensure!(
        fs::read_link(pointer)? == before,
        "installation changed on error"
    );
    Ok(())
}

pub(super) fn releases(root: &Path) -> Result<()> {
    use release::{init, install, rollback, status};
    super::user()?;
    let temp = scratch()?;
    let root_dir = temp.path();
    let node = &root_dir.join("node");
    let public = &root_dir.join("public.pem");
    let binary = std::path::absolute(game::binary(root))?;
    let first = &signed(root_dir, &binary, OLD)?;
    let second = &signed(root_dir, &binary, NEW)?;
    init(node, public)?;
    ensure!(status(node)? == json!({"current":null,"previous":null}));
    let initial = json!({"current":OLD,"previous":null});
    // Verify the real installer does not pass inherited game configuration to probes.
    let run = crate::process::output(
        Command::new(env::current_exe()?)
            .args(["releases", "install"])
            .arg(node)
            .arg(first)
            .arg(OLD)
            .env_clear()
            .env("KELDRYON_DATABASE_URL", "synthetic")
            .env("KELDRYON_ADMIN_TOKEN", "synthetic"),
        60,
    )?;
    ensure!(
        run.status.success()
            && run.stderr.is_empty()
            && serde_json::from_slice::<Value>(&run.stdout)? == initial,
        "isolated installation failed"
    );
    let pointer = &node.join("current");
    let slot = node.join(fs::read_link(pointer)?);
    private(&pointer.join("keldryon").metadata()?, 0o500)?;
    rejected(pointer, || init(node, public))?;
    rejected(pointer, || rollback(node, OLD))?;
    rejected(pointer, || install(node, first, OLD))?;
    rejected(pointer, || install(node, second, "1.2.0"))?;
    rejected(pointer, || install(node, second, "../1.1.0"))?;
    let try_update = || rejected(pointer, || install(node, second, NEW));
    {
        let _lock = locked(node)?;
        try_update()?;
    }
    for identity_case in [(0, 0, 1, 1), (1, 0, 1, 1), (1, 1, 1, 2)] {
        let (a, b, c, d) = identity_case;
        rejected(pointer, || identity(a, b, c, d))?;
    }
    for (path, mode) in [(node, 0o700), (&node.join("public.pem"), 0o400)] {
        permissions(path, mode | 0o020)?;
        try_update()?;
        permissions(path, mode)?;
    }
    let extra = second.join("extra");
    write(&extra, b"", 0o600)?;
    try_update()?;
    fs::remove_file(&extra)?;
    let artifact = second.join("keldryon");
    fs::remove_file(&artifact)?;
    symlink(&binary, &artifact)?;
    try_update()?;
    fs::remove_file(&artifact)?;
    fs::write(&artifact, b"altered")?;
    try_update()?;
    fs::copy(&binary, &artifact)?;
    let signature = second.join("manifest.sig");
    let valid = fs::read(&signature)?;
    let original = fs::read(first.join("manifest.sig"))?;
    fs::write(&signature, &original)?;
    try_update()?;
    fs::write(&signature, [valid.as_slice(), b"x"].concat())?;
    try_update()?;
    fs::write(&signature, &valid)?;
    let foreign = root_dir.join("foreign");
    directory(&foreign)?;
    let wrong = signed(&foreign, &binary, NEW)?;
    rejected(pointer, || install(node, &wrong, NEW))?;
    let broken = signed(root_dir, public, "1.2.0")?;
    rejected(pointer, || install(node, &broken, "1.2.0"))?;
    let mut attempted = false;
    rejected(pointer, || {
        release::activate(node, Some(second), NEW, |_, _| {
            attempted = true;
            Err(std::io::Error::other("interrupted"))
        })
    })?;
    ensure!(attempted, "failed pointer replacement was not reached");
    for entry in fs::read_dir(node)? {
        let path = entry?.path();
        ensure!(
            path == slot || path == *pointer || path == node.join("public.pem"),
            "failed installation left artifacts"
        );
    }
    ensure!(install(node, second, NEW)? == json!({"current":NEW,"previous":OLD}));
    rejected(pointer, || rollback(node, "0.9.0"))?;
    let saved = slot.join("manifest.sig");
    permissions(&saved, 0o600)?;
    fs::write(&saved, &valid)?;
    permissions(&saved, 0o400)?;
    rejected(pointer, || rollback(node, OLD))?;
    permissions(&saved, 0o600)?;
    fs::write(&saved, &original)?;
    permissions(&saved, 0o400)?;
    ensure!(rollback(node, OLD)? == initial);
    try_update()?;
    ensure!(status(node)? == initial);
    ensure!(fs::read_to_string(pointer.join("receipt"))?.contains(" rollback 1.0.0 slot-1.1.0-"));
    probe(&pointer.join("keldryon"))?;
    temp.close()?;
    println!("Offline signatures, permissions, probes, interrupted update and rollback OK");
    Ok(())
}

fn cli(
    op: &str,
    workspace: &Path,
    args: &[&str],
    input: &[u8],
    fail: Option<&str>,
) -> Result<Value> {
    let mut stdin = tempfile::tempfile()?;
    stdin.write_all(input)?;
    stdin.rewind()?;
    let child = crate::process::output(
        Command::new(env::current_exe()?)
            .args(["byos", op])
            .arg(workspace)
            .args(args)
            .env_clear()
            .stdin(stdin),
        60,
    )?;
    if let Some(reason) = fail {
        ensure!(
            child.status.code() == Some(1) && child.stdout.is_empty() && !child.stderr.is_empty(),
            "command must fail without response"
        );
        if !reason.is_empty() {
            ensure!(
                child.stderr == format!("{reason}\n").as_bytes(),
                "unexpected refusal"
            );
        }
        return Ok(Value::Null);
    }
    ensure!(
        child.status.success() && child.stderr.is_empty(),
        "control invocation failed"
    );
    Ok(serde_json::from_slice(&child.stdout)?)
}

pub(super) fn request(token: &[u8], op: &str, id: &str, version: Option<&str>) -> Vec<u8> {
    let mut payload = json!({"op":op,"request_id":id});
    if let Some(label) = version {
        payload["version"] = json!(label);
    }
    [token, payload.to_string().as_bytes()].concat()
}

fn outcomes(workspace: &Path) -> Result<Vec<String>> {
    owner::with_control(workspace, false, |db| {
        let revoked: bool = db.query_row("SELECT digest IS NULL FROM access", [], |r| r.get(0))?;
        ensure!(revoked);
        let mut query = db.prepare("SELECT outcome FROM audit ORDER BY rowid")?;
        Ok(query
            .query_map([], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    })
}

pub(super) fn control(root: &Path) -> Result<()> {
    super::user()?;
    let temp = scratch()?;
    let work = temp.path();
    let workspace = &work.join("studio");
    let binary = game::binary(root);
    let first = signed(work, &binary, OLD)?;
    let second = signed(work, &binary, NEW)?;
    let key = work.join("public.pem");
    let key = key.to_str().context("expected test path")?;
    let token_file = workspace.join("access.token");
    ensure!(cli("enroll", workspace, &[key], b"", None)? == json!({"enrolled":true}));
    let token = &read(&token_file, 65, Some(0o400))?;
    cli("enroll", workspace, &[key], b"", Some(""))?;
    ensure!(
        fs::read(&token_file)? == *token,
        "re-enrollment overwrote handoff"
    );
    let status = request(token, "status", "inspection", None);
    let wrong = random_hex::<32>()?;
    let call = |raw: &[u8], fail| cli("request", workspace, &[], raw, fail);
    call(
        &[wrong.as_bytes(), &status[64..]].concat(),
        Some("access denied"),
    )?;
    for bad in [
        &br#"{"op":"shell","request_id":"x","command":"synthetic"}"#[..],
        br#"{"op":"status","request_id":"x","path":"outside"}"#,
        br#"{"op":"status","op":"install","version":"1.0.0","request_id":"x"}"#,
        br#"{"op":"status","request_id":[]}"#,
        br#"{"op":"revoke","request_id":"x"}"#,
        br#"{"op":"install","request_id":"x"}"#,
        br#"{"op":"install","request_id":"x","version":"../1.0.0"}"#,
        br#"{"op":"status","request_id":"x","version":null}"#,
        b"{}{}",
        b"\xff",
        &[b'['; 2000],
        token.as_slice(),
    ] {
        call(&[token.as_slice(), bad].concat(), Some("invalid request"))?;
    }
    let mut limit = status.clone();
    limit.resize(owner::MAX_INPUT + 1, b' ');
    call(&limit, Some("invalid request"))?;
    ensure!(identity(1, 0, 1, 1).is_err());
    {
        let _guard = locked(workspace)?;
        call(&status, Some("installation busy"))?;
    }
    let database = workspace.join("control.sqlite3");
    for (path, mode) in [(workspace, 0o700), (&database, 0o600)] {
        permissions(path, mode | 0o020)?;
        call(&status, Some("unsafe ownership or permissions"))?;
        permissions(path, mode)?;
    }
    limit.pop();
    ensure!(call(&limit, None)? == json!({"current":null,"previous":null}));
    let replay = Some("request already consumed");
    call(&status, replay)?;
    call(&request(token, "install", "inspection", Some(OLD)), replay)?;
    let bundles = workspace.join("bundles");
    symlink(&first, bundles.join(OLD))?;
    call(&request(token, "install", "link", Some(OLD)), Some(""))?;
    fs::remove_file(bundles.join(OLD))?;
    fs::rename(first, bundles.join(OLD))?;
    fs::rename(second, bundles.join(NEW))?;
    let initial = json!({"current":OLD,"previous":null});
    let install = request(token, "install", "first", Some(OLD));
    ensure!(call(&install, None)? == initial);
    call(&install, replay)?;
    let artifact = bundles.join(NEW).join("keldryon");
    fs::write(&artifact, b"altered")?;
    let attempt = request(token, "install", "tamper", Some(NEW));
    call(&attempt, Some("artifact, version or digest mismatch"))?;
    fs::write(&artifact, fs::read(binary)?)?;
    call(&attempt, replay)?;
    ensure!(call(&request(token, "status", "checked", None), None)? == initial);
    let upgrade = request(token, "install", "upgrade", Some(NEW));
    // Stop at the real commit boundary without appending a completion row.
    owner::with_control(workspace, false, |db| {
        let command = owner::authorize(db, &upgrade)?;
        owner::execute(workspace, &command)?;
        Ok(())
    })?;
    call(&upgrade, replay)?;
    ensure!(
        call(&request(token, "status", "recover", None), None)?
            == json!({"current":NEW,"previous":OLD})
    );
    let rollback = request(token, "rollback", "back", Some(OLD));
    ensure!(call(&rollback, None)? == initial);
    call(&rollback, replay)?;
    ensure!(
        cli("revoke", workspace, &[], b"", None)? == json!({"revoked":true})
            && !token_file.try_exists()?
    );
    cli("enroll", workspace, &[key], b"", Some(""))?;
    call(
        &request(token, "status", "exit", None),
        Some("access denied"),
    )?;
    let audit = outcomes(workspace)?;
    let mut report = Vec::new();
    super::control::history(workspace, &mut report)?;
    let recorded = String::from_utf8(report)?;
    ensure!(recorded.lines().count() == audit.len());
    for (line, outcome) in recorded.lines().zip(&audit) {
        let entry: serde_json::Value = serde_json::from_str(line)?;
        ensure!(entry[1] == *outcome);
    }
    ensure!(audit == outcomes(workspace)?);
    let count = |value| audit.iter().filter(|s| s.as_str() == value).count();
    ensure!(
        audit.starts_with(&["enrolled".into(), "unauthorized".into()])
            && audit.ends_with(&["revoked".into(), "unauthorized".into()])
    );
    ensure!(
        count("failed") == 2
            && count("replay") == 6
            && count("accepted") == count("completed") + 3
            && count("invalid") == 13
    );
    let bytes = fs::read(database)?;
    for private in [&token[..64], wrong.as_bytes(), b"synthetic", b"inspection"] {
        ensure!(
            !bytes.windows(private.len()).any(|s| s == private),
            "raw input leaked to audit"
        );
    }
    probe(&workspace.join("node/current/keldryon"))?;
    temp.close()?;
    println!(
        "Offline access, denial audit, replay, interrupted switch, rollback and self-hosting OK"
    );
    Ok(())
}

pub(super) fn outage(root: &Path) -> Result<()> {
    use crate::database::{dump, game_env, new_cluster, recovery, restore};
    use crate::game::{Game, migrate};
    super::user()?;
    let cluster = new_cluster()?;
    let work = cluster.path();
    let workspace = &work.join("studio");
    let node = &workspace.join("node");
    let binary = &node.join("current/keldryon");
    let build = game::binary(root);
    let first = signed(work, &build, OLD)?;
    let second = signed(work, &build, NEW)?;
    fs::remove_file(work.join("private.pem"))?;
    owner::enroll(workspace, &work.join("public.pem"))?;
    fs::rename(first, workspace.join("bundles").join(OLD))?;
    let token = &read(&workspace.join("access.token"), 65, Some(0o400))?;
    let install = request(token, "install", "initial", Some(OLD));
    ensure!(
        cli("request", workspace, &[], &install, None)? == json!({"current":OLD,"previous":null})
    );
    cli(
        "compare",
        workspace,
        &[OLD],
        b"",
        Some("revoke control access first"),
    )?;
    ensure!(cli("revoke", workspace, &[], b"", None)? == json!({"revoked":true}));

    cluster.sql("postgres", "CREATE DATABASE original OWNER keldryon")?;
    let original = game_env(&cluster, "original");
    migrate(binary, &original)?;
    let game = Game::start(binary, &original)?;
    let snapshot = recovery::seed(&game)?;
    game.stop()?;
    let updated = json!({"current":NEW,"previous":OLD});
    ensure!(release::install(node, &second, NEW)? == updated);
    let archive = work.join("game.dump");
    let game = Game::start(binary, &original)?;
    let [first, second] = &snapshot.players;
    recovery::check_snapshot(
        &game,
        recovery::token(first)?,
        recovery::token(second)?,
        &snapshot,
    )?;
    dump(&cluster, &archive, "original")?;
    game.stop()?;
    restore(&cluster, &archive, "restored")?;
    ensure!(cluster.sql("restored", "SELECT count(*) FROM keldryon.sessions")? == "0");
    let game = Game::start(binary, &game_env(&cluster, "restored"))?;
    recovery::verify(&game, &snapshot)?;
    ensure!(
        cli("compare", workspace, &[OLD], b"", None)?
            == json!({"differences":["current","previous"]})
    );
    ensure!(
        cli("compare", workspace, &[NEW, "--previous", OLD], b"", None)?
            == json!({"differences":[]})
    );
    let stale = request(token, "rollback", "queued", Some(OLD));
    cli("request", workspace, &[], &stale, Some("access denied"))?;
    ensure!(release::status(node)? == updated);
    ensure!(
        outcomes(workspace)?
            == [
                "enrolled",
                "accepted",
                "completed",
                "revoked",
                "unauthorized"
            ]
    );
    let rewards = "SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger";
    ensure!(cluster.sql("original", rewards)? == "1|10|1");
    ensure!(cluster.sql("restored", rewards)? == "2|20|2");
    game.stop()?;
    cluster.close()?;
    println!(
        "Offline operation OK: two restarts, owner update, restore, two rewards, differences only, stale rollback refused"
    );
    Ok(())
}
