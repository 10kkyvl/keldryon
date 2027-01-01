//! One command per invocation, with durable ID consumption before dispatch.
use super::{check_directory, directory, locked, now, private, random_hex, release, user, write};
use anyhow::{Result, bail, ensure};
use rusqlite::{Connection, OpenFlags, params};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use subtle::ConstantTimeEq;

pub(super) const MAX_INPUT: usize = 4096;

pub(super) fn with_control<T>(
    workspace: &Path,
    create: bool,
    action: impl FnOnce(&mut Connection) -> Result<T>,
) -> Result<T> {
    with_mode(workspace, create, false, action)
}

fn with_mode<T>(
    workspace: &Path,
    create: bool,
    readonly: bool,
    action: impl FnOnce(&mut Connection) -> Result<T>,
) -> Result<T> {
    // The outer directory lock spans the SQLite commit, switch, and result audit.
    let guard = locked(workspace)?;
    let path = workspace.join("control.sqlite3");
    if create {
        write(&path, b"", 0o600)?;
    }
    for suffix in ["", "-journal", "-wal", "-shm"] {
        let check = path.with_file_name(format!("control.sqlite3{suffix}"));
        let info = match check.symlink_metadata() {
            Err(e) if !suffix.is_empty() && e.kind() == ErrorKind::NotFound => continue,
            other => other?,
        };
        ensure!(info.is_file() && info.nlink() == 1, "unsafe state");
        private(&info, 0o600)?;
    }
    let mut db = Connection::open_with_flags(
        path,
        (if readonly {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        }) | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.execute_batch("PRAGMA synchronous=EXTRA; PRAGMA trusted_schema=OFF;")?;
    let result = action(&mut db)?;
    db.close().map_err(|(_, e)| e)?;
    if create {
        guard.sync_all()?;
    }
    Ok(result)
}

pub(super) fn history(workspace: &Path, mut out: impl std::io::Write) -> Result<()> {
    with_mode(workspace, false, true, |db| {
        let mut statement =
            db.prepare("SELECT ts, outcome, op, version, hex(request) FROM audit ORDER BY rowid")?;
        let mut rows = statement.query([])?;
        while let Some(row) = rows.next()? {
            let fields = json!([
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
                row.get::<_, String>(4)?
            ]);
            writeln!(out, "{fields}")?;
        }
        Ok(())
    })
}

fn audit(db: &Connection, outcome: &str, command: Option<&Command>) -> Result<()> {
    let (op, version, request) = match command {
        Some(cmd) => (
            Some(cmd.operation),
            cmd.version.as_deref(),
            Some(&cmd.request[..]),
        ),
        None => (None, None, None),
    };
    db.execute(
        "INSERT INTO audit VALUES (?, ?, ?, ?, ?)",
        params![now()?, outcome, op, version, request],
    )?;
    Ok(())
}

pub(super) fn enroll(workspace: &Path, public_key: &Path) -> Result<Value> {
    user()?;
    directory(workspace)?;
    with_control(workspace, true, |db| {
        release::init(&workspace.join("node"), public_key)?;
        directory(&workspace.join("bundles"))?;
        let token = random_hex::<32>()?;
        let tx = db.transaction()?;
        tx.execute_batch(
            "CREATE TABLE access (id INTEGER PRIMARY KEY CHECK (id=1), digest BLOB);
                CREATE TABLE audit (ts INTEGER, outcome TEXT, op TEXT, version TEXT, request BLOB);
                CREATE UNIQUE INDEX consumed ON audit(request) WHERE outcome='accepted';",
        )?;
        tx.execute(
            "INSERT INTO access VALUES (1, ?)",
            [&Sha256::digest(token.as_bytes())[..]],
        )?;
        audit(&tx, "enrolled", None)?;
        tx.commit()?;
        write(
            &workspace.join("access.token"),
            format!("{token}\n").as_bytes(),
            0o400,
        )?;
        Ok(json!({"enrolled":true}))
    })
}

pub(super) fn revoke(workspace: &Path) -> Result<Value> {
    with_control(workspace, false, |db| {
        let tx = db.transaction()?;
        ensure!(
            tx.execute("UPDATE access SET digest=NULL WHERE id=1", [])? == 1,
            "unsafe state"
        );
        audit(&tx, "revoked", None)?;
        tx.commit()?;
        // Copies are already invalid if local token removal fails.
        if let Err(e) = fs::remove_file(workspace.join("access.token"))
            && e.kind() != ErrorKind::NotFound
        {
            return Err(e.into());
        }
        Ok(json!({"revoked":true}))
    })
}

pub(super) fn compare(workspace: &Path, current: &str, previous: Option<&str>) -> Result<Value> {
    release::number(current)?;
    if let Some(prev) = previous {
        release::number(prev)?;
    }
    with_control(workspace, false, |db| {
        let revoked: bool =
            db.query_row("SELECT digest IS NULL FROM access WHERE id=1", [], |row| {
                row.get(0)
            })?;
        ensure!(revoked, "revoke control access first");
        let actual = release::status(&workspace.join("node"))?;
        let mut differences = Vec::new();
        for (field, expected) in [("current", Some(current)), ("previous", previous)] {
            if actual[field].as_str() != expected {
                differences.push(field);
            }
        }
        Ok(json!({"differences":differences}))
    })
}

#[derive(Deserialize)]
#[serde(tag = "op", deny_unknown_fields, rename_all = "lowercase")]
enum Input {
    Status { request_id: String },
    Install { request_id: String, version: String },
    Rollback { request_id: String, version: String },
}

pub(super) struct Command {
    operation: &'static str,
    version: Option<String>,
    request: [u8; 32],
}

fn parse(body: &[u8]) -> Option<Command> {
    let (operation, key, version) = match serde_json::from_slice(body).ok()? {
        Input::Status { request_id } => ("status", request_id, None),
        Input::Install {
            request_id,
            version,
        } => ("install", request_id, Some(version)),
        Input::Rollback {
            request_id,
            version,
        } => ("rollback", request_id, Some(version)),
    };
    if let Some(version) = &version {
        release::number(version).ok()?;
    }
    if !(1..=64).contains(&key.len())
        || !key
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
    {
        return None;
    }
    Some(Command {
        operation,
        version,
        request: Sha256::digest(key.as_bytes()).into(),
    })
}

pub(super) fn authorize(db: &Connection, raw: &[u8]) -> Result<Command> {
    let digest: Option<Vec<u8>> =
        db.query_row("SELECT digest FROM access WHERE id=1", [], |row| row.get(0))?;
    let valid = raw.get(64) == Some(&b'\n')
        && raw[..64]
            .iter()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
        && digest.is_some_and(|hash| bool::from(hash.ct_eq(&Sha256::digest(&raw[..64]))));
    if !valid {
        audit(db, "unauthorized", None)?;
        bail!("access denied");
    }
    let Some(command) = parse(&raw[65..]).filter(|_| raw.len() <= MAX_INPUT) else {
        audit(db, "invalid", None)?;
        bail!("invalid request");
    };
    // Each audit insertion autocommits. A process crash can leave accepted without completed.
    if let Err(error) = audit(db, "accepted", Some(&command)) {
        if let Some(rusqlite::Error::SqliteFailure(e, _)) = error.downcast_ref::<rusqlite::Error>()
            && e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE
        {
            audit(db, "replay", Some(&command))?;
            bail!("request already consumed");
        }
        return Err(error);
    }
    Ok(command)
}

pub(super) fn execute(workspace: &Path, command: &Command) -> Result<Value> {
    let node = workspace.join("node");
    match (command.operation, command.version.as_deref()) {
        ("status", None) => release::status(&node),
        ("rollback", Some(version)) => release::rollback(&node, version),
        ("install", Some(version)) => {
            let bundles = workspace.join("bundles");
            let bundle = bundles.join(version);
            check_directory(&bundles)?;
            check_directory(&bundle)?;
            release::install(&node, &bundle, version)
        }
        _ => bail!("invalid operation"),
    }
}

pub(super) fn request(workspace: &Path, raw: &[u8]) -> Result<Value> {
    with_control(workspace, false, |db| {
        let command = authorize(db, raw)?;
        let result = execute(workspace, &command);
        audit(
            db,
            if result.is_ok() {
                "completed"
            } else {
                "failed"
            },
            Some(&command),
        )?;
        result
    })
}
