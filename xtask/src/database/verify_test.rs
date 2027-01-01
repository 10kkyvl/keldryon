use super::*;

fn expire(path: &Path) -> Result<()> {
    File::open(path)?.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(1))?;
    Ok(())
}

pub(super) fn test(root: &Path) -> Result<()> {
    let cluster = new_cluster()?;
    let env = create_game(root, &cluster, "original")?;
    let server = Game::start(&game::binary(root), &env)?;
    let first = cluster.path().join("first");
    let second = cluster.path().join("second");
    let store = cluster.path().join("private copies");
    fs::create_dir(&store)?;
    fs::set_permissions(&store, fs::Permissions::from_mode(0o700))?;
    let marker = store.join("latest.json");
    let (a, b) = (server.register()?, server.register()?);
    let (at, bt) = (recovery::token(&a)?, recovery::token(&b)?);
    let done = recovery::play(&server, at, bt)?;
    let profile = server.call(
        "profile.put",
        json!({"owner_id":b["id"],"version":0,"data":{"level":7}}),
        Some(bt),
        200,
    )?;
    let expected = json!({"name":b["name"],"secret":b["secret"],"profile":profile,"match_id":done["match_id"]});
    let sql = |query| cluster.sql_as("original", ROLE, query);
    sql("UPDATE keldryon.wallet_ledger SET created_at=now()-interval '1 hour'")?;
    dump(&cluster, &first, "original")?;

    let cli = |archive: &Path, probe: &Value, error: Option<&str>| -> Result<Value> {
        let mut input = tempfile::tempfile()?;
        serde_json::to_writer(&mut input, probe)?;
        input.rewind()?;
        let result = output(
            Command::new(env::current_exe()?)
                .arg("verify-backup")
                .arg(archive)
                .arg(&store)
                .args(["--keep-days", "7"])
                .stdin(input)
                .env("PGHOST", cluster.path())
                .env("PGDATABASE", "original"),
            60,
        )?;
        let stdout = String::from_utf8(result.stdout)?;
        let stderr = String::from_utf8(result.stderr)?;
        for sensitive in [
            b["secret"].as_str().context("missing secret")?,
            bt,
            b["name"].as_str().context("missing name")?,
            cluster.path().to_str().context("invalid path")?,
        ] {
            ensure!(
                !stdout.contains(sensitive) && !stderr.contains(sensitive),
                "private verification output"
            );
        }
        if let Some(prefix) = error {
            ensure!(
                result.status.code() == Some(1) && stdout.is_empty() && stderr.starts_with(prefix),
                "wrong refusal for {prefix}"
            );
            return Ok(Value::Null);
        }
        ensure!(
            result.status.success() && stderr.is_empty() && stdout.as_bytes() == fs::read(&marker)?,
            "unexpected report"
        );
        let report: Value = serde_json::from_str(&stdout)?;
        ensure!(
            report.as_object().is_some_and(|r| r.len() == 5
                && [
                    "sha256",
                    "schema",
                    "checked_at",
                    "restore_ms",
                    "ledger_age_seconds"
                ]
                .iter()
                .all(|k| r.contains_key(*k)))
                && report["restore_ms"].as_u64().is_some_and(|ms| ms > 0),
            "wrong report shape"
        );
        let digest = sha256(File::open(archive)?)?;
        ensure!(report["sha256"] == digest, "digest mismatch");
        let saved = store.join(format!("verified-{digest}.dump"));
        offline::private(&saved.metadata()?, 0o600)?;
        ensure!(
            fs::read(saved)? == fs::read(archive)?,
            "stored data mismatch"
        );
        Ok(report)
    };
    let stored = |report: &Value| -> Result<PathBuf> {
        Ok(store.join(format!(
            "verified-{}.dump",
            report["sha256"].as_str().context("missing digest")?
        )))
    };

    let report = cli(&first, &expected, None)?;
    let saved = stored(&report)?;
    ensure!(
        report["ledger_age_seconds"]
            .as_u64()
            .is_some_and(|t| t >= 3600),
        "journal too recent"
    );
    expire(&saved)?;
    let before = fs::read(&marker)?;
    sql("UPDATE keldryon.wallet_ledger SET created_at=now()")?;
    dump(&cluster, &second, "original")?;
    let damaged = cluster.path().join("damaged");
    let data = fs::read(&second)?;
    offline::write(
        &damaged,
        &data[..data.len().checked_sub(64).context("empty backup")?],
        0o600,
    )?;
    cli(&damaged, &expected, Some("Backup verification incomplete"))?;
    let mut wrong = expected.clone();
    wrong["match_id"] = json!(done["match_id"].as_u64().context("missing match")? + 1);
    cli(&second, &wrong, Some("unexpected reward"))?;
    let mut wrong = expected.clone();
    wrong["profile"]["version"] = json!(0);
    cli(&second, &wrong, Some("unexpected profile"))?;
    let unchanged = || -> Result<()> {
        ensure!(
            fs::read(&marker)? == before && fs::read(&saved)? == fs::read(&first)?,
            "failed check displaced good copy"
        );
        Ok(())
    };
    unchanged()?;
    for fault in [libc::EINTR, libc::ENOSPC] {
        let error = verify(root, &second, &store, 7, &expected, |_, _| {
            Err(io::Error::from_raw_os_error(fault))
        })
        .err()
        .context("missed switch fault")?;
        ensure!(
            error
                .downcast_ref::<io::Error>()
                .and_then(|e| e.raw_os_error())
                == Some(fault),
            "unexpected switch error"
        );
        unchanged()?;
    }
    let other = store.join("unmanaged.dump");
    File::create_new(&other)?;
    expire(&other)?;
    let report = cli(&second, &expected, None)?;
    let current = stored(&report)?;
    ensure!(
        report["ledger_age_seconds"]
            .as_i64()
            .is_some_and(|t| (0..3600).contains(&t))
            && current != saved
            && !saved.try_exists()?
            && other.is_file(),
        "incorrect retention"
    );
    cli(&first, &expected, Some("older reward journal"))?;
    ensure!(
        serde_json::from_slice::<Value>(&fs::read(marker)?)? == report
            && fs::read(current)? == data,
        "older dump selected"
    );
    ensure!(
        server.call("auth.me", json!({}), Some(bt), 200)?["id"] == b["id"]
            && sql("SELECT count(*) FROM keldryon.sessions")? == "2"
            && sql("SELECT count(*) FROM pg_database WHERE datname='check_copy'")? == "0",
        "source modified"
    );
    server.stop()?;
    cluster.close()?;
    println!(
        "Backup verification OK: two cycles, corruption, wrong reward, interruption, simulated ENOSPC, retention, older dump refused"
    );
    Ok(())
}
