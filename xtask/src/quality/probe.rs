//! Inject one known defect at a time into a private, disposable source tree.
use super::*;

const RELAY: &str = "rooms::tests::session_expiry_blocks_sender_before_timer_cleanup";
const RULES: &str =
    "All 72 games, 469 legal moves, 454 illegal takes, 72 replays and awards after restart OK";

fn snapshot(root: &Path, work: &Path) -> Result<()> {
    let mut paths = inputs()?;
    for pattern in [
        "sdk/rust/src/operations.rs",
        "sdk/unity/Runtime/Operations.cs",
        "sdk/unity/package.json",
        "xtask/src/**/*.rs",
        "xtask/src/components/pins.json",
        "xtask/tests/*.rs",
        "xtask/Cargo.toml",
        "xtask/Cargo.lock",
        ".cargo/config.toml",
    ] {
        paths.extend(files(pattern)?);
    }
    for name in paths {
        let src = root.join(&name);
        ensure!(
            src.canonicalize()? == src && src.is_file(),
            "Unsafe package input"
        );
        let dest = work.join(name);
        fs::create_dir_all(dest.parent().context("Invalid destination")?)?;
        fs::copy(src, dest)?;
    }
    Ok(())
}

fn copy_cache(src: &Path, dst: &Path) -> Result<()> {
    fs::create_dir_all(dst)?;
    for item in fs::read_dir(src)? {
        let item = item?;
        let to = dst.join(item.file_name());
        let kind = item.file_type()?;
        if kind.is_dir() {
            copy_cache(&item.path(), &to)?;
        } else if kind.is_file() {
            fs::copy(item.path(), to)?;
        }
    }
    Ok(())
}
fn cache(work: &Path) -> Result<()> {
    let home = env::var_os("CARGO_HOME")
        .map(PathBuf::from)
        .unwrap_or(PathBuf::from(env::var("HOME")?).join(".cargo"));
    for kind in ["index", "cache"] {
        for item in fs::read_dir(home.join("registry").join(kind))? {
            let item = item?;
            if item.file_type()?.is_dir()
                && item
                    .file_name()
                    .to_string_lossy()
                    .starts_with("index.crates.io-")
            {
                copy_cache(
                    &item.path(),
                    &work
                        .join(".cargo/registry")
                        .join(kind)
                        .join(item.file_name()),
                )?;
            }
        }
    }
    Ok(())
}
struct Fault<'a> {
    name: &'a str,
    file: &'a str,
    before: &'a str,
    after: &'a str,
    command: &'a [&'a str],
    reason: &'a str,
    live: Option<&'a str>,
}

impl Fault<'_> {
    fn test(&self, work: &Path) -> Result<()> {
        let Self {
            name,
            file,
            before,
            after,
            command,
            reason,
            live,
        } = *self;
        let relay = command[0] == "cargo";
        let path = work.join(file);
        let original = fs::read_to_string(&path)?;
        ensure!(
            original.matches(before).count() == 1,
            "{name} — missing or ambiguous mutation target"
        );
        let invoke = |args: &[&str]| -> Result<_> {
            let mut cmd = if args[0] == "cargo" {
                Command::new(args[0])
            } else {
                Command::new(env::current_exe()?)
            };
            cmd.args(if args[0] == "cargo" { &args[1..] } else { args })
                .current_dir(work)
                .env_clear()
                .env("PATH", env::var_os("PATH").context("Missing PATH")?)
                .env("HOME", env::var_os("HOME").context("Missing HOME")?)
                .env("TMPDIR", work)
                .env("CARGO_HOME", work.join(".cargo"))
                .env("CARGO_TARGET_DIR", work.join("target"));
            if live.is_some()
                && let Some(pg) = env::var_os("KELDRYON_PG_BIN")
            {
                cmd.env("KELDRYON_PG_BIN", PathBuf::from(pg).canonicalize()?);
            }
            process::output(&mut cmd, 240)
        };
        let run = |stage: &str| -> Result<_> {
            if live.is_some() {
                ensure!(
                    invoke(&["cargo", "build", "--locked", "--offline", "--jobs", "2"])?
                        .status
                        .success(),
                    "{name} — {stage} build failed, detection unproven"
                );
            }
            invoke(command)
        };
        let control = |stage: &str| -> Result<()> {
            let result = run(stage)?;
            let stdout = String::from_utf8_lossy(&result.stdout);
            ensure!(
                result.status.success()
                    && (!relay || stdout.contains(&format!("test {RELAY} ... ok")))
                    && live.is_none_or(|line| stdout.lines().any(|s| s == line)),
                "{name} — {stage} failed or test absent"
            );
            Ok(())
        };
        control("baseline")?;
        fs::write(&path, original.replace(before, after))?;
        let result = run("mutation");
        fs::write(&path, original)?;
        let result = result?;
        control("restoration")?;
        ensure!(!result.status.success(), "{name} — mutation survived");
        let stdout = String::from_utf8_lossy(&result.stdout);
        let stderr = String::from_utf8_lossy(&result.stderr);
        let detected = if relay {
            result.status.code() == Some(101)
                && stdout.contains(&format!("test {RELAY} ... FAILED"))
                && stdout.lines().any(|s| s == reason)
        } else {
            result.status.code() == Some(1) && stderr.trim() == reason
        };
        ensure!(detected, "{name} — unrelated failure, detection unproven");
        println!("{name} — baseline OK, caught [{reason}], restored OK");
        Ok(())
    }
}

pub fn probe(root: &Path, args: &[String]) -> Result<()> {
    ensure!(
        args.iter()
            .all(|s| matches!(s.as_str(), "--relay" | "--game")),
        "Usage: cargo xtask probe [--relay] [--game]"
    );
    let temp = tempfile::Builder::new().prefix("kel-probe-").tempdir()?;
    let work = &temp.path().canonicalize()?;
    snapshot(root, work)?;
    for fault in [
        Fault {
            name: "match.move.take type",
            file: "api/game.json",
            before: r#""take": "number""#,
            after: r#""take": "string""#,
            command: &["generate", "--check"],
            reason: "v1 incompatible: match.move.input.take",
            live: None,
        },
        Fault {
            name: "README missing /readyz",
            file: "README.md",
            before: "/readyz",
            after: "/missing",
            command: &["docs"],
            reason: "Endpoint drift",
            live: None,
        },
        Fault {
            name: "README stale operation count",
            file: "README.md",
            before: "API includes ",
            after: "API includes 0",
            command: &["docs"],
            reason: "README operation count drift",
            live: None,
        },
        Fault {
            name: "guide missing from index",
            file: "docs/README.md",
            before: "](protocol.md)",
            after: "](api.md)",
            command: &["docs"],
            reason: "Unindexed guides: protocol.md",
            live: None,
        },
    ] {
        fault.test(work)?;
    }
    if !args.is_empty() {
        cache(work)?;
    }
    if args.iter().any(|s| s == "--relay") {
        Fault {
            name: "expired sender allowed at deadline",
            file: "src/rooms.rs",
            before: "if deadline > now {",
            after: "if deadline >= now {",
            command: &[
                "cargo",
                "test",
                "--locked",
                "--offline",
                "--jobs",
                "2",
                RELAY,
                "--",
                "--exact",
            ],
            reason: "assertion failed: second.rx.is_empty()",
            live: None,
        }
        .test(work)?;
    } else {
        println!("Relay not run (opt in with --relay)");
    }
    if args.iter().any(|s| s == "--game") {
        for fault in [
            Fault {
                name: "fixed opening clock",
                file: "src/api/game.rs",
                before: "+ turn_seconds * interval '1 second'\n                             ELSE deadline",
                after: "+ interval '60 seconds'\n                             ELSE deadline",
                command: &["rules"],
                reason: "Game 1 failed: Wrong deadline on match.ready (300 seconds)",
                live: Some(RULES),
            },
            Fault {
                name: "absent owner exempt from presence",
                file: "src/api/game.rs",
                before: "AND heartbeat_at > statement_timestamp() - interval '30 seconds'",
                after: "AND (account_id = $1 OR heartbeat_at > statement_timestamp() - interval '30 seconds')",
                command: &["alpha", "lobby"],
                reason: "Match started with an absent player",
                live: Some("lobby OK"),
            },
            Fault {
                name: "win committed without an award",
                file: "src/api/game.rs",
                before: "super::economy::award(tx, winner, match_id).await?;",
                after: "let _ = winner;",
                command: &["rules"],
                reason: "Wrong balance",
                live: Some(RULES),
            },
        ] {
            fault.test(work)?
        }
    } else {
        println!("Game not run (opt in with --game)");
    }
    Ok(())
}
