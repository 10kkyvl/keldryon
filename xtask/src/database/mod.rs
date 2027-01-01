//! Database operator commands and isolated recovery drills.
//! Keep the Compose entry point separate from the disposable cluster.
use crate::{
    game::{self, Env},
    pg::Cluster,
    process::{output, status},
};
use anyhow::{Context, Result, anyhow, bail, ensure};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Seek};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use tempfile::NamedTempFile;

pub(crate) mod arena_rejoin;
pub use arena_rejoin::arena_rejoin;
mod backup_test;
mod two_hosts;
pub use two_hosts::two_hosts;
mod match_recovery;
pub use match_recovery::match_recovery;
mod failover;
pub use failover::failover;
mod competition;
pub(crate) mod load;
pub(crate) mod pg_link;
pub use load::{arena_load, load, metrics, multiload, soak};
pub(crate) mod matchmaking;
pub use matchmaking::matchmaking;
mod rules;
pub use rules::rules;
mod incidents;
mod seasons;
pub use incidents::incidents;
mod spectators;
pub use spectators::spectators;
mod tournaments;
pub use seasons::seasons;
pub use tournaments::tournament_smoke;
pub use tournaments::tournaments;
mod player;
pub(crate) mod projects;
pub(crate) mod recovery;
mod verify;

pub use player::player_data;
pub use projects::projects;
pub use recovery::recovery;
pub use verify::verify_backup;

const ROLE: &str = "keldryon";
const UNVERIFIED: &str = "Could not verify restored migrations. Keep the current database.";
const CREATE_FAILED: &str = "Unable to create database. Choose a fresh name and check access.";
const IMPORT_FAILED: &str =
    "Restore failed. Check the archive and inspect the target before retrying.";
const EMPTY: &str = "SELECT to_regnamespace('keldryon') IS NULL";

fn database(name: &str) -> Result<&str> {
    ensure!(
        (1..=63).contains(&name.len())
            && name.as_bytes()[0].is_ascii_lowercase()
            && name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_'),
        "Invalid database name"
    );
    Ok(name)
}

fn app_db() -> Result<String> {
    let name = match env::var("APP_DB") {
        Err(env::VarError::NotPresent) => ROLE.to_owned(),
        Ok(s) if s.is_empty() => ROLE.to_owned(),
        other => other.context("Invalid database name")?,
    };
    database(&name)?;
    Ok(name)
}

fn sha256(mut file: File) -> Result<String> {
    use sha2::{Digest, Sha256};
    let mut hash = Sha256::new();
    io::copy(&mut file, &mut hash)?;
    Ok(format!("{:x}", hash.finalize()))
}

fn private_input(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .context("expected a private regular file")?;
    let info = file.metadata()?;
    ensure!(info.is_file(), "expected a private regular file");
    crate::offline::private(&info, 0o600)?;
    Ok(file)
}

fn external(root: &Path, path: &Path) -> Result<PathBuf> {
    let parent = path.parent().context("missing parent")?;
    let parent = if parent.as_os_str().is_empty() {
        Path::new(".")
    } else {
        parent
    };
    let absolute = parent
        .canonicalize()?
        .join(path.file_name().context("missing file name")?);
    ensure!(!absolute.is_symlink(), "Choose a regular archive path");
    ensure!(
        !absolute.starts_with(root.canonicalize()?),
        "Keep archives outside the project"
    );
    Ok(absolute)
}

#[derive(Clone, Copy)]
enum Clients<'a> {
    Compose(&'a Path),
    Local(&'a Cluster),
    Secured(&'a Cluster, &'a Path),
}

impl<'a> Clients<'a> {
    fn compose(root: &'a Path) -> Result<Self> {
        let result = output(
            Command::new("docker")
                .current_dir(root)
                .stdin(Stdio::null())
                .args([
                    "context",
                    "inspect",
                    "--format",
                    "{{.Endpoints.docker.Host}}",
                ]),
            10,
        )
        .context("Docker context unavailable")?;
        ensure!(
            result.status.success()
                && result.stdout.starts_with(b"unix://")
                && env::var_os("DOCKER_HOST")
                    .is_none_or(|host| host.as_encoded_bytes().starts_with(b"unix://")),
            "Use a local Docker Unix socket"
        );
        Ok(Self::Compose(root))
    }

    fn cmd(self, tool: &str) -> Command {
        match self {
            Self::Compose(root) => {
                let mut cmd = Command::new("docker");
                cmd.current_dir(root).args([
                    "compose",
                    "-f",
                    "compose.yaml",
                    "exec",
                    "-T",
                    "--user",
                    "postgres",
                    "db",
                    tool,
                ]);
                cmd
            }
            Self::Local(cluster) => cluster.command(tool),
            Self::Secured(cluster, passwords) => {
                let mut cmd = cluster.command(tool);
                cmd.env("PGPASSFILE", passwords);
                cmd
            }
        }
    }

    fn stream(self, cmd: &mut Command, failed: &'static str) -> Result<()> {
        let timeout = match self {
            Self::Compose(_) => 600,
            Self::Local(_) | Self::Secured(..) => 20,
        };
        ensure!(
            status(cmd.stderr(Stdio::null()), timeout)
                .context(failed)?
                .success(),
            failed
        );
        Ok(())
    }

    fn run(self, cmd: &mut Command, failed: &'static str) -> Result<Vec<u8>> {
        let timeout = match self {
            Self::Compose(_) => 600,
            Self::Local(_) | Self::Secured(..) => 20,
        };
        let r = output(cmd.stdin(Stdio::null()), timeout).context(failed)?;
        ensure!(r.status.success(), failed);
        Ok(r.stdout)
    }

    fn sql(self, name: &str, query: &str) -> Result<String> {
        let raw = self.run(
            self.cmd("psql").args([
                "-XqAtw",
                "-U",
                ROLE,
                "-d",
                database(name)?,
                "-v",
                "ON_ERROR_STOP=1",
                "-c",
                query,
            ]),
            "Database command failed",
        )?;
        Ok(String::from_utf8(raw)?.trim().to_owned())
    }

    fn dump(self, archive: &Path, source: &str) -> Result<()> {
        let temp = NamedTempFile::new_in(archive.parent().context("missing parent")?)?;
        let mut cmd = self.cmd("pg_dump");
        cmd.args([
            "-w",
            "-U",
            ROLE,
            "-d",
            database(source)?,
            "--format=custom",
            "--schema=keldryon",
        ]);
        for table in [
            "sessions",
            "spectator_invites",
            "match_leases",
            "cluster_nodes",
            "secret_rotations",
            "studio_identity_proofs",
            "arena_dispatch",
            "request_windows",
            "staff",
            "parties",
            "team_queue",
            "party_members",
            "party_invites",
            "test_identity_proofs",
        ] {
            cmd.arg(format!("--exclude-table-data=keldryon.{table}"));
        }
        match self {
            // Linux pg_dump can reopen stdout in append mode, corrupting catalog offsets.
            Self::Local(_) | Self::Secured(..) => {
                cmd.stdout(Stdio::null())
                    .arg("--file")
                    .arg(temp.path().canonicalize()?);
            }
            Self::Compose(_) => {
                cmd.stdout(temp.as_file().try_clone()?);
            }
        }
        self.stream(
            cmd.stdin(Stdio::null()),
            "Database command failed. Check the Docker project, tools and permissions.",
        )?;
        temp.as_file().sync_all()?;
        fs::hard_link(temp.path(), archive).map_err(|e| match e.kind() {
            io::ErrorKind::AlreadyExists => anyhow!("Archive exists. Choose a new path."),
            _ => anyhow!("Backup publication failed"),
        })?;
        Ok(())
    }

    fn catalog(self, file: &File) -> Result<bool> {
        let result = output(
            self.cmd("pg_restore")
                .arg("--list")
                .stdin(file.try_clone()?),
            match self {
                Self::Compose(_) => 600,
                Self::Local(_) | Self::Secured(..) => 20,
            },
        )
        .context(IMPORT_FAILED)?;
        ensure!(
            !String::from_utf8_lossy(&result.stderr).contains("does not support compression"),
            "Use pg_restore with archive compression support. For Compose dumps choose PostgreSQL 16 with zlib in KELDRYON_PG_BIN."
        );
        match result.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => bail!(IMPORT_FAILED),
        }
    }

    fn restore(self, archive: &Path, target: &str) -> Result<()> {
        self.import(archive, target, |mut cmd| {
            self.stream(cmd.stdout(Stdio::null()), IMPORT_FAILED)
        })
    }

    // A separate connection checks the committed marker, including when the
    // restore command reported success without actually importing any data.
    fn import(
        self,
        archive: &Path,
        target: &str,
        load: impl FnOnce(Command) -> Result<()>,
    ) -> Result<()> {
        let target = database(target)?;
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(archive)
            .context("Choose an existing archive file")?;
        ensure!(
            file.metadata()?.is_file(),
            "Choose an existing archive file"
        );
        ensure!(self.catalog(&file)?, IMPORT_FAILED);
        file.rewind()?;
        let admin = match self {
            Self::Local(_) | Self::Secured(..) => "bootstrap",
            Self::Compose(_) => "postgres",
        };
        self.run(
            self.cmd("createdb").args([
                "-w",
                "-U",
                admin,
                "--owner",
                ROLE,
                "--template",
                "template0",
                target,
            ]),
            CREATE_FAILED,
        )?;
        let mut cmd = self.cmd("pg_restore");
        cmd.args([
            "-w",
            "-U",
            ROLE,
            "-d",
            target,
            "--single-transaction",
            "--exit-on-error",
            "--no-owner",
            "--no-privileges",
        ])
        .stdin(file);
        load(cmd)?;
        let marker = self
            .sql(
                target,
                "SELECT version FROM keldryon.schema_migrations WHERE version = 1",
            )
            .context(UNVERIFIED)?;
        ensure!(marker == "1", UNVERIFIED);
        Ok(())
    }
}

pub(crate) fn dump(cluster: &Cluster, archive: &Path, source: &str) -> Result<()> {
    Clients::Local(cluster).dump(archive, source)
}

pub(crate) fn restore(cluster: &Cluster, archive: &Path, target: &str) -> Result<()> {
    Clients::Local(cluster).restore(archive, target)
}

pub(crate) fn new_cluster() -> Result<Cluster> {
    let cluster = Cluster::new()?;
    ensure!(
        cluster
            .sql("postgres", "SHOW server_version_num")?
            .parse::<u32>()?
            / 10000
            == 16,
        "Use PostgreSQL 16 for this drill"
    );
    cluster.sql("postgres", "CREATE ROLE keldryon LOGIN")?;
    Ok(cluster)
}

pub(crate) fn game_env(cluster: &Cluster, name: &str) -> Env {
    Env::from([
        ("KELDRYON_HOST".into(), "127.0.0.1".into()),
        ("KELDRYON_PORT".into(), "0".into()),
        ("KELDRYON_DATABASE_URL".into(), cluster.url(name, ROLE)),
    ])
}

fn create_database(cluster: &Cluster, name: &str) -> Result<Env> {
    cluster.sql(
        "postgres",
        &format!(
            "CREATE DATABASE {} OWNER keldryon TEMPLATE template0",
            database(name)?
        ),
    )?;
    Ok(game_env(cluster, name))
}

fn create_game(root: &Path, cluster: &Cluster, name: &str) -> Result<Env> {
    let env = create_database(cluster, name)?;
    game::migrate(&game::binary(root), &env)?;
    Ok(env)
}

pub fn backup(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [s] if s == "--test" => backup_test::drill(root),
        [s, path] if s == "dump" => {
            let clients = Clients::compose(root)?;
            let archive =
                external(root, Path::new(path)).context("Choose an archive outside the project")?;
            clients.dump(&archive, &app_db()?)?;
            println!("Backup complete");
            Ok(())
        }
        [s, path, name] if s == "restore" => {
            let clients = Clients::compose(root)?;
            let archive =
                external(root, Path::new(path)).context("Choose an archive outside the project")?;
            clients.restore(&archive, name)?;
            println!("Restored into new database. Verify before switching APP_DB.");
            Ok(())
        }
        _ => {
            bail!("Usage: cargo xtask backup dump ARCHIVE | restore ARCHIVE NEW_DATABASE | --test")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn valid_db_names() {
        for name in [
            "", "A", "2db", "_db", "abc-x", "a b", "dbname=x", "not\nsql",
        ] {
            assert!(database(name).is_err());
        }
        assert!(database(&"a".repeat(64)).is_err());
        assert!(database(&"a".repeat(63)).is_ok());
        assert!(database("game_2").is_ok());
    }
}
