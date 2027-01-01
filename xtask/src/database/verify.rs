//! Select a verified snapshot only after proving the data on a fresh cluster.
use super::*;
use crate::{game::Game, offline};
use serde_json::{Value, json};
use std::io::{IsTerminal, Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

#[path = "verify_test.rs"]
mod drill;

const GENERIC: &str =
    "Backup verification incomplete. Inspect latest.json and storage before retrying.";
const USAGE: &str =
    "Usage: cargo xtask verify-backup ARCHIVE STORE --keep-days N < PRIVATE_PROBE | --test";

fn inspect_copy(root: &Path, archive: &Path, probe: &Value) -> Result<(u64, u128, i64)> {
    let cluster = new_cluster()?;
    let started = Instant::now();
    restore(&cluster, archive, "check_copy")?;
    let duration = started.elapsed().as_millis();
    let clients = Clients::Local(&cluster);
    let sql = |query| clients.sql("check_copy", query);
    ensure!(
        sql("SELECT count(*) FROM keldryon.sessions")? == "0",
        "archive contains sessions"
    );
    let schema = sql("SELECT max(version) FROM keldryon.schema_migrations")?.parse()?;
    let latest =
        sql("SELECT floor(extract(epoch FROM max(created_at))) FROM keldryon.wallet_ledger")?
            .parse()?;

    let g = Game::start(&game::binary(root), &game_env(&cluster, "check_copy"))?;
    let user = g.call(
        "auth.login",
        json!({"name":probe["name"],"secret":probe["secret"]}),
        None,
        200,
    )?;
    let token = Some(recovery::token(&user)?);
    let profile = g.call("profile.get", json!({"owner_id":user["id"]}), token, 200)?;
    ensure!(profile == probe["profile"], "unexpected profile");
    let history = g.call("wallet.history", json!({}), token, 200)?;
    let items = history["items"].as_array().context("unexpected reward")?;
    ensure!(
        items.len() == 1
            && items[0]["match_id"] == probe["match_id"]
            && items[0]["coins"] == 10
            && items[0]["points"] == 1
            && g.call("wallet.get", json!({}), token, 200)? == json!({"coins":10}),
        "unexpected reward"
    );
    g.stop()?;
    cluster.close()?;
    Ok((schema, duration, latest))
}

fn verify(
    root: &Path,
    archive: &Path,
    store: &Path,
    days: i64,
    probe: &Value,
    publish: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> Result<Value> {
    ensure!(days > 0, "choose a positive retention period");
    let archive = external(root, archive)?;
    ensure!(!store.is_symlink(), "expected a dedicated private store");
    let store = store.canonicalize()?;
    ensure!(
        !store.starts_with(root.canonicalize()?) && !archive.starts_with(&store),
        "keep the input and dedicated store separate and outside the checkout"
    );
    let mut source = private_input(&archive)?;
    let directory = offline::locked(&store)?;
    let scratch = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir_in(&store)?;
    let pending = scratch.path().join("candidate");
    let mut copy = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&pending)?;
    copy.set_permissions(fs::Permissions::from_mode(0o600))?;
    io::copy(&mut source, &mut copy)?;
    copy.sync_all()?;
    drop(copy);
    let digest = sha256(File::open(&pending)?)?;
    let (schema, restore_ms, latest) = inspect_copy(root, &pending, probe)?;
    let now = i64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs())?;
    ensure!(now >= latest, "check the clock before retrying");
    let age = now.checked_sub(latest).context("invalid ledger time")?;
    let report = json!({"sha256":digest,"schema":schema,"checked_at":now,"restore_ms":restore_ms,"ledger_age_seconds":age});
    let marker = store.join("latest.json");
    if marker.try_exists()? || marker.is_symlink() {
        let last: Value = serde_json::from_slice(&offline::read(&marker, 512, Some(0o600))?)?;
        let prev = last["checked_at"]
            .as_i64()
            .context("invalid report")?
            .checked_sub(
                last["ledger_age_seconds"]
                    .as_i64()
                    .context("invalid report")?,
            )
            .context("invalid report")?;
        ensure!(
            latest >= prev,
            "older reward journal, previous selection retained"
        );
    }
    let destination = store.join(format!("verified-{digest}.dump"));
    let manifest = scratch.path().join("report");
    offline::write(&manifest, format!("{report}\n").as_bytes(), 0o600)?;
    // Persist the selected bytes before publishing the report. A failed switch
    // can leave a spare dump, never a reference to a partially written file.
    fs::rename(&pending, &destination)?;
    directory.sync_all()?;
    publish(&manifest, &marker)?;
    directory.sync_all()?;
    let cutoff = now.saturating_sub(days.saturating_mul(86400));
    let managed = regex::Regex::new(r"^verified-[0-9a-f]{64}\.dump$")?;
    for entry in fs::read_dir(&store)? {
        let entry = entry?;
        if entry.path() != destination
            && entry
                .file_name()
                .to_str()
                .is_some_and(|s| managed.is_match(s))
        {
            let info = entry.path().symlink_metadata()?;
            if info.is_file() && info.mtime() < cutoff {
                fs::remove_file(entry.path())?;
            }
        }
    }
    Ok(report)
}

fn run(root: &Path, archive: &str, store: &str, days: &str) -> Result<()> {
    let days = days
        .parse::<i64>()
        .context("choose a positive retention period")?;
    let input = io::stdin().lock();
    ensure!(!input.is_terminal(), "use private redirected input");
    let mut raw = Vec::new();
    input.take(65537).read_to_end(&mut raw)?;
    ensure!(raw.len() <= 65536, "control input too large");
    let probe: Value = serde_json::from_slice(&raw)?;
    let report = verify(
        root,
        Path::new(archive),
        Path::new(store),
        days,
        &probe,
        |src, dst| fs::rename(src, dst),
    )?;
    writeln!(io::stdout().lock(), "{report}")?;
    Ok(())
}

pub fn verify_backup(root: &Path, args: &[String]) -> Result<()> {
    let words: Vec<_> = args.iter().map(String::as_str).collect();
    let result = match words.as_slice() {
        ["--test"] => return drill::test(root),
        ["-h" | "--help"] => {
            println!("{USAGE}");
            return Ok(());
        }
        [archive, store, "--keep-days", days] | ["--keep-days", days, archive, store] => {
            run(root, archive, store, days)
        }
        [archive, store, flag] if flag.starts_with("--keep-days=") => {
            run(root, archive, store, &flag[12..])
        }
        _ => bail!(USAGE),
    };
    result.map_err(|error| {
        // Never echo archive contents, credentials, paths or subprocess output.
        match error.to_string().as_str() {
            "archive contains sessions"
            | "unexpected profile"
            | "unexpected reward"
            | "check the clock before retrying"
            | "older reward journal, previous selection retained"
            | "choose a positive retention period"
            | "use private redirected input"
            | "control input too large"
            | "keep the input and dedicated store separate and outside the checkout"
            | "unsafe ownership or permissions"
            | "use an unprivileged account"
            | "installation busy" => error,
            _ => anyhow!(GENERIC),
        }
    })
}
