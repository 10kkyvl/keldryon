//! The pinned checkout supplies old SDKs and examples. Run only their native toolchains.
use super::{NEW, TARGET, check_build, drill};
use crate::process::output;
use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::{self, Seek, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const BASE: &str = "8acfe5ec51d78aba2a6c333a782016e9f169abe8";
const CLIENTS: [&str; 5] = ["ts", "go", "rust", "lua", "godot"];

fn digest(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    io::copy(&mut fs::File::open(path)?, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

pub(super) fn profiles(source: &Path, engine: &str, port: u16) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(450);
    let godot = tempfile::tempdir()?;
    let sdk = source.join("sdk");
    fs::write(godot.path().join("project.godot"), "config_version=5\n")?;
    for name in ["client.gd", "operations.gd", "guest.gd", "rotation.gd"] {
        fs::copy(sdk.join(name), godot.path().join(name))?;
    }
    fs::copy(
        sdk.join("examples/profile.gd"),
        godot.path().join("main.gd"),
    )?;
    let engine = if Path::new(engine).components().count() > 1 {
        fs::canonicalize(engine)?
    } else {
        engine.into()
    };
    let commands: [(&Path, &str, &[&str], u64); 5] = [
        (&sdk, "node", &["examples/profile.mts"], 240),
        (&sdk.join("go"), "go", &["run", "./examples/profile"], 240),
        (
            &sdk.join("rust"),
            "cargo",
            &["run", "--locked", "--quiet", "--example", "profile"],
            240,
        ),
        (&sdk.join("lua"), "lua", &["examples/profile.lua"], 240),
        (
            godot.path(),
            engine.to_str().context("invalid Godot path")?,
            &["--headless", "--path", ".", "--script", "res://main.gd"],
            40,
        ),
    ];
    for (name, (dir, program, arguments, timeout)) in CLIENTS.into_iter().zip(commands) {
        let mut cmd = Command::new(program);
        cmd.current_dir(dir)
            .args(arguments)
            .stdin(Stdio::null())
            .env_clear()
            .env("PORT", port.to_string());
        for key in [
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
            if let Some(value) = env::var_os(key) {
                cmd.env(key, value);
            }
        }
        let remaining = deadline.saturating_duration_since(Instant::now()).as_secs();
        ensure!(remaining > 0, "previous client checks timed out");
        let result = output(&mut cmd, timeout.min(remaining))?;
        let stdout = std::str::from_utf8(&result.stdout)?;
        let mut lines = stdout
            .trim()
            .lines()
            .filter(|l| name != "godot" || !l.is_empty() && !l.starts_with("Godot Engine "));
        ensure!(
            result.status.success() && lines.next() == Some("level=1") && lines.next().is_none(),
            "Unexpected result for previous {name} SDK"
        );
        println!("{name} level=1");
    }
    Ok(())
}

fn check(root: &Path, current: &Path, engine: &str) -> Result<Value> {
    check_build(current, NEW)?;
    let work = super::drill::scratch()?;
    let source = work.path();
    let archive = source.join("before.tar");

    // Require a regular-file tree at the immutable source commit before extraction.
    let git = || {
        let mut cmd = Command::new("git");
        cmd.current_dir(root)
            .arg("--no-replace-objects")
            .stdin(Stdio::null());
        cmd
    };
    let entries = output(git().args(["ls-tree", "-rz", BASE]), 30)?;
    ensure!(
        entries.status.success()
            && !entries.stdout.is_empty()
            && entries
                .stdout
                .split(|&c| c == 0)
                .filter(|e| !e.is_empty())
                .all(|e| e.starts_with(b"100644 blob ") || e.starts_with(b"100755 blob ")),
        "Expected a full checkout of the pinned source"
    );
    let saved = output(
        git()
            .args(["archive", "--format=tar", "--output"])
            .arg(&archive)
            .arg(BASE),
        30,
    )?;
    ensure!(saved.status.success(), "Cannot archive the pinned source");
    let extracted = output(
        Command::new("tar")
            .arg("-xf")
            .arg(&archive)
            .current_dir(source)
            .stdin(Stdio::null()),
        30,
    )?;
    ensure!(
        extracted.status.success(),
        "Cannot unpack the source archive"
    );
    let package = fs::read_to_string(source.join("Cargo.toml"))?.parse::<toml::Value>()?;
    ensure!(
        package
            .get("package")
            .and_then(|p| p.get("version"))
            .and_then(|v| v.as_str())
            == Some(NEW),
        "Check the pinned source version"
    );
    let mut build = Command::new("cargo");
    build
        .current_dir(source)
        .args(["build", "--locked"])
        .env("CARGO_TARGET_DIR", source.join("target"))
        .stdin(Stdio::null());
    for (key, _) in env::vars_os() {
        if key.as_encoded_bytes().starts_with(b"KELDRYON_") {
            build.env_remove(key);
        }
    }
    ensure!(
        output(&mut build, 360)?.status.success(),
        "Pinned build failed"
    );
    let previous = source.join("target/debug/keldryon");
    check_build(&previous, NEW)?;
    let prior_hash = digest(&previous)?;
    let current_hash = digest(current)?;
    ensure!(prior_hash != current_hash, "Identical builds");
    drill(&previous, NEW, current, Some((source, engine)))?;
    ensure!(
        prior_hash == digest(&previous)? && current_hash == digest(current)?,
        "A build changed during the rehearsal"
    );
    let report = json!({
        "status":"verified",
        "source_commit":BASE,
        "source_archive_sha256":digest(&archive)?,
        "previous":{"version":NEW,"schema":18,"sha256":prior_hash},
        "candidate":{"version":NEW,"schema":TARGET,"sha256":current_hash},
        "previous_clients":CLIENTS,
        "published_release":false,
        "rollback":"previous binary with its pre-migration backup, retain later writes separately",
    });
    work.close()?;
    Ok(report)
}

pub(super) fn candidate(root: &Path, current: &Path, engine: &str, report: &Path) -> Result<()> {
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(report)
        .context("Use a new report file")?;
    writeln!(
        file,
        "{}",
        json!({"status":"unverified","source_commit":BASE})
    )?;
    file.sync_all()?;
    let evidence = check(root, current, engine)?;
    file.rewind()?;
    serde_json::to_writer_pretty(&mut file, &evidence)?;
    let end = file.stream_position()?;
    file.set_len(end)?;
    file.sync_all()?;
    Ok(())
}
