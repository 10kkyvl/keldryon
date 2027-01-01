//! Disposable PostgreSQL instance. Nothing here may inherit a user's PG service or database.
use crate::process::{output, signal, status, wait};
use anyhow::{Context, Result, bail, ensure};
use std::{
    env, fs,
    os::unix::{fs::PermissionsExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

fn binaries() -> Result<PathBuf> {
    let hint = "Set KELDRYON_PG_BIN to a complete PostgreSQL bin directory";
    let dir = match env::var_os("KELDRYON_PG_BIN") {
        Some(dir) => PathBuf::from(dir),
        None => env::split_paths(&env::var_os("PATH").unwrap_or_default())
            .find(|p| p.join("initdb").is_file())
            .context(hint)?,
    }
    .canonicalize()
    .context(hint)?;
    for name in ["initdb", "postgres", "pg_ctl", "psql"] {
        let meta = fs::metadata(dir.join(name)).context(hint)?;
        ensure!(
            meta.is_file() && meta.permissions().mode() & 0o111 != 0,
            "{hint}"
        );
    }
    Ok(dir)
}

pub struct Cluster {
    folder: PathBuf,
    // Ownership covers the entire postmaster lifetime, including startup errors.
    work: TempDir,
    server: Option<Child>,
}

impl Cluster {
    pub fn new() -> Result<Self> {
        crate::process::handle_interrupts()?;
        // SAFETY: geteuid takes no pointers.
        ensure!(
            unsafe { libc::geteuid() } != 0,
            "Run disposable PostgreSQL as a non-root user"
        );
        let work = tempfile::Builder::new()
            .prefix("keldryon-pg-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(Path::new("/tmp").canonicalize()?)?;
        let mut cluster = Self {
            folder: binaries()?,
            work,
            server: None,
        };
        let init = status(
            cluster
                .command("initdb")
                .args([
                    "-D",
                    "data",
                    "-U",
                    "bootstrap",
                    "--no-locale",
                    "--encoding=UTF8",
                    "--auth-local=trust",
                    "--auth-host=reject",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
            45,
        )?;
        ensure!(init.success(), "PostgreSQL initdb failed");
        let mut postmaster = cluster.command("postgres");
        postmaster
            .args(["-D", "data", "-k"])
            .arg(cluster.path())
            .args([
                "-p",
                "5432",
                "-c",
                "listen_addresses=",
                "-c",
                "unix_socket_permissions=0700",
                "-c",
                "statement_timeout=10000",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0);
        cluster.server = Some(postmaster.spawn()?);
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            ensure!(
                cluster
                    .server
                    .as_mut()
                    .context("Missing postmaster")?
                    .try_wait()?
                    .is_none(),
                "PostgreSQL startup failed"
            );
            let result = cluster.query("postgres","bootstrap",&[
                "SELECT current_setting('data_directory') WHERE current_setting('listen_addresses') = '' AND inet_server_addr() IS NULL"
            ],false)?;
            if result.status.success() {
                let data = String::from_utf8(result.stdout)?;
                ensure!(
                    Path::new(data.trim()) == cluster.path().join("data"),
                    "Unexpected PostgreSQL cluster"
                );
                return Ok(cluster);
            }
            ensure!(Instant::now() < end, "PostgreSQL startup timed out");
            thread::sleep(Duration::from_millis(50));
        }
    }

    pub fn path(&self) -> &Path {
        self.work.path()
    }

    pub fn url(&self, database: &str, role: &str) -> String {
        format!(
            "host={} port=5432 dbname={database} user={role}",
            self.path().display()
        )
    }

    pub fn command(&self, tool: &str) -> Command {
        let mut cmd = Command::new(self.folder.join(tool));
        cmd.current_dir(self.path())
            .env_clear()
            .env("HOME", self.path())
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("PGPASSFILE", self.path().join("unused"))
            .env("PGCONNECT_TIMEOUT", "3")
            .env("PGHOST", self.path())
            .env("PGUSER", "bootstrap")
            .env("PGPORT", "5432")
            .stdin(Stdio::null());
        cmd
    }

    fn query(&self, db: &str, user: &str, sql: &[&str], transaction: bool) -> Result<Output> {
        crate::process::check_interrupt()?;
        ensure!(
            db.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') && !db.is_empty(),
            "Expected an isolated database name"
        );
        let mut cmd = self.command("psql");
        cmd.args([
            "-XqAtw",
            "-d",
            db,
            "-U",
            user,
            "-v",
            "ON_ERROR_STOP=1",
            "-v",
            "VERBOSITY=sqlstate",
        ]);
        if transaction {
            cmd.arg("--single-transaction");
        }
        for query in sql {
            cmd.arg("-c").arg(format!("/* SQL */\n{query}"));
        }
        output(&mut cmd, 15)
    }

    pub fn sql_as(&self, db: &str, user: &str, query: &str) -> Result<String> {
        let r = self.query(db, user, &[query], false)?;
        ensure!(r.status.success(), "Disposable SQL statement failed");
        Ok(String::from_utf8(r.stdout)?.trim().to_owned())
    }

    pub fn sql(&self, db: &str, query: &str) -> Result<String> {
        self.sql_as(db, "bootstrap", query)
    }

    fn shutdown(&mut self) -> Result<()> {
        let Some(mut server) = self.server.take() else {
            return Ok(());
        };
        if server.try_wait()?.is_some() {
            bail!("PostgreSQL exited unexpectedly")
        }
        let stop = status(
            self.command("pg_ctl")
                .args(["-D", "data", "-mfast", "-w", "-t10", "stop"])
                .stdout(Stdio::null())
                .stderr(Stdio::null()),
            15,
        );
        if !matches!(stop, Ok(code) if code.success()) {
            let _ = signal(&mut server, libc::SIGQUIT);
            wait(&mut server, 5)?;
            bail!("PostgreSQL fast shutdown failed");
        }
        ensure!(
            wait(&mut server, 5)?.success(),
            "PostgreSQL exited unexpectedly"
        );
        Ok(())
    }

    pub fn close(mut self) -> Result<()> {
        self.shutdown()?;
        crate::process::check_interrupt()?;
        let path = self.path().to_owned();
        drop(self);
        ensure!(!path.try_exists()?, "Temporary cluster was not removed");
        Ok(())
    }
}

impl Drop for Cluster {
    fn drop(&mut self) {
        if let Err(err) = self.shutdown() {
            eprintln!("Temporary database cleanup: {err}");
        }
    }
}

pub fn test(root: &Path) -> Result<()> {
    let cluster = Cluster::new()?;
    let migration = fs::read_to_string(root.join("migrations/0001_schema.sql"))?;
    let stamp = "SELECT version, tableoid, applied_at FROM keldryon.schema_migrations";
    let empty = "SELECT to_regnamespace('keldryon') IS NULL";
    cluster.sql("postgres", "CREATE ROLE migrator LOGIN")?;
    for db in ["clean", "interrupted"] {
        cluster.sql(
            "postgres",
            &format!("CREATE DATABASE {db} OWNER migrator TEMPLATE template0"),
        )?;
        let run = |query: &str| -> Result<String> {
            let r = cluster.query(db, "migrator", &[query], true)?;
            ensure!(r.status.success(), "Migration SQL failed");
            Ok(String::from_utf8(r.stdout)?.trim().to_owned())
        };
        ensure!(run(empty)? == "t", "Expected empty database");
        if db == "interrupted" {
            let result = cluster.query(
                db,
                "migrator",
                &[
                    &migration,
                    stamp,
                    "SELECT pg_terminate_backend(pg_backend_pid())",
                ],
                true,
            )?;
            ensure!(
                !result.status.success()
                    && String::from_utf8_lossy(&result.stderr).contains("57P01")
                    && result.stdout.starts_with(b"1|"),
                "Expected interrupted transaction after DDL"
            );
            ensure!(run(empty)? == "t", "Interrupted migration persisted");
        }
        run(&migration)?;
        let before = run(stamp)?;
        ensure!(
            before.starts_with("1|") && !before.contains('\n'),
            "Invalid version"
        );
        run(&migration)?;
        ensure!(run(stamp)? == before, "Replay changed schema history");
    }
    cluster.close()?;
    println!("PostgreSQL OK: 2 clean databases, interruption, rollback, replay and cleanup");
    Ok(())
}

/// Hold a fixture lock until PostgreSQL confirms the requested service is waiting on us.
pub fn while_blocked(
    sql: impl Fn(&str) -> Result<String> + Sync,
    service: u8,
    lock: &str,
    advance: &str,
    request: impl FnOnce() -> Result<serde_json::Value>,
) -> Result<serde_json::Value> {
    // Advance only after the same backend both holds the service lock
    // and waits for this fixture's row lock.
    let hold = format!(
        r#"
            SET LOCAL statement_timeout='6s';
            DO $$
            DECLARE deadline timestamptz := clock_timestamp() + interval '5 seconds';
            BEGIN
                {lock}
                PERFORM pg_advisory_xact_lock(384271, 0);
                WHILE NOT EXISTS (
                    SELECT FROM pg_locks
                    WHERE locktype = 'advisory' AND granted
                      AND classid = 384271 AND objid = {service} AND objsubid = 2
                      AND pg_backend_pid() = ANY(pg_blocking_pids(pid))
                ) LOOP
                    IF clock_timestamp() > deadline THEN
                        RAISE EXCEPTION 'No blocked game request';
                    END IF;
                    PERFORM pg_sleep(0.01);
                END LOOP;
                {advance}
            END;
            $$;
        "#
    );
    thread::scope(|scope| {
        let held = scope.spawn(|| sql(&hold));
        let deadline = Instant::now() + Duration::from_secs(5);
        while sql("SELECT pg_try_advisory_xact_lock(384271, 0)")? == "t" {
            ensure!(
                !held.is_finished() && Instant::now() < deadline,
                "fixture not waiting"
            );
            thread::sleep(Duration::from_millis(10));
        }
        let result = request();
        held.join()
            .map_err(|_| anyhow::anyhow!("fixture aborted"))??;
        result
    })
}
