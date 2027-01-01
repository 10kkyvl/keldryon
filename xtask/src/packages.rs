//! Build SDK archives from explicit inputs with stable order, timestamps and modes.
use crate::{
    checks,
    game::{self, Env, Game},
    pg::Cluster,
    privacy,
    process::output,
};
use anyhow::{Result, bail, ensure};
use std::{
    collections::BTreeMap,
    env, fs,
    io::{Cursor, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Instant,
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

pub(crate) const GO: &[&str] = &[
    "go.mod",
    "go.sum",
    "arena.go",
    "client.go",
    "guest.go",
    "https.go",
    "json.go",
    "operations.go",
    "recovery.go",
    "replay.go",
    "resume.go",
];
pub(crate) const RUST: &[&str] = &[
    "Cargo.toml",
    "Cargo.lock",
    "src/lib.rs",
    "src/arena.rs",
    "src/guest.rs",
    "src/https.rs",
    "src/operations.rs",
    "src/rotation.rs",
    "src/rpc.rs",
    "src/resume.rs",
];
pub(crate) const GODOT: &[&str] = &[
    "LICENSE",
    "arena.gd",
    "client.gd",
    "guest.gd",
    "operations.gd",
    "rotation.gd",
];

fn add(zip: &mut ZipWriter<Cursor<Vec<u8>>>, name: &str, data: &[u8]) -> Result<()> {
    zip.start_file(
        name,
        SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored)
            .last_modified_time(zip::DateTime::default())
            .unix_permissions(0o644),
    )?;
    zip.write_all(data)?;
    Ok(())
}

pub(crate) fn read(root: &Path, name: &str) -> Result<Vec<u8>> {
    let file = root.join(name);
    ensure!(
        file.is_file() && file.canonicalize()? == file,
        "Missing or unsafe package input"
    );
    let data = fs::read(file)?;
    privacy::check(root, name, &data)?;
    Ok(data)
}

pub fn bundle(root: &Path, args: &[String]) -> Result<()> {
    let [locale, files @ ..] = args else {
        bail!("Expected skills locale and files")
    };
    let prefix = match locale.as_str() {
        "ru" => "site/generated/ru",
        "en" => "site/generated",
        _ => bail!("Unknown language"),
    };
    let valid = regex::Regex::new(r"^skills/keldryon-[a-z-]+/SKILL\.md$")?;
    let mut files = files.to_vec();
    files.sort();
    ensure!(
        !files.is_empty()
            && files.iter().all(|name| valid.is_match(name))
            && !files.windows(2).any(|pair| pair[0] == pair[1]),
        "Unexpected public skill path"
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    add(&mut zip, "LICENSE", &read(root, "LICENSE")?)?;
    for file in files {
        add(
            &mut zip,
            &file["skills/".len()..],
            &read(root, &format!("{prefix}/{file}"))?,
        )?;
    }
    let mut temp = tempfile::NamedTempFile::new_in(root.join(prefix))?;
    temp.write_all(&zip.finish()?.into_inner())?;
    temp.persist(root.join(prefix).join("skills.zip"))?;
    Ok(())
}

pub(crate) fn package(root: &Path, out: &Path, lang: &str, version: &str) -> Result<PathBuf> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    if lang == "godot" {
        ensure!(
            regex::Regex::new(r"^[0-9A-Za-z.-]+$")?.is_match(version),
            "Invalid version"
        );
        crate::generate::run(root, &["--check".into()])?;
        zip.set_comment(format!("Keldryon Godot SDK v{version}"));
        for file in GODOT {
            let name = format!("addons/keldryon/{file}");
            add(&mut zip, &name, &read(root, &name)?)?;
        }
    } else {
        let files = match lang {
            "go" => GO,
            "rust" => RUST,
            _ => bail!("Unknown SDK"),
        };
        for file in files.iter().copied().chain(["LICENSE"]) {
            let path = if file == "LICENSE" {
                "LICENSE".into()
            } else {
                format!("sdk/{lang}/{file}")
            };
            add(
                &mut zip,
                &format!("keldryon-{lang}/{file}"),
                &read(root, &path)?,
            )?;
        }
    }
    let target = out.join(format!("keldryon-{lang}.zip"));
    let mut tmp = tempfile::NamedTempFile::new_in(out)?;
    tmp.write_all(&zip.finish()?.into_inner())?;
    tmp.persist_noclobber(&target)?;
    Ok(target)
}

pub fn pack(root: &Path, args: &[String]) -> Result<()> {
    match args {
        [lang, out] if matches!(lang.as_str(), "go" | "rust") => {
            package(root, Path::new(out), lang, "")?
        }
        [lang, out, ver] if lang == "godot" => package(root, Path::new(out), lang, ver)?,
        _ => bail!("Usage: cargo xtask pack go|rust DIR or pack godot DIR VERSION"),
    };
    Ok(())
}

type Report = BTreeMap<&'static str, f64>;
fn record(report: &mut Report, name: &'static str, start: Instant) {
    report.insert(
        name,
        (start.elapsed().as_secs_f64() * 100000.0).round() / 100.0,
    );
}

fn play(report: &mut Report, bin: &Path, client: &Path, env: &Env, guest: bool) -> Result<()> {
    let game = Game::start(bin, env)?;
    let child = output(
        Command::new(client)
            .env_clear()
            .env("PORT", game.port.to_string())
            .env("MEASURE_GUEST", "1")
            .stdin(Stdio::null()),
        30,
    )?;
    let lines = std::str::from_utf8(&child.stdout)?
        .lines()
        .collect::<Vec<_>>();
    ensure!(
        child.status.success()
            && child.stderr.is_empty()
            && lines.len() == 2
            && lines[1] == if guest { "guest=ok" } else { "first=ok" },
        "First-game client failed"
    );
    let key = if guest {
        "first_message_ms"
    } else {
        "first_move_ms"
    };
    report.insert(key, lines[0].parse::<u64>()? as f64 / 1000.0);
    game.stop()
}

pub fn first_game(root: &Path) -> Result<()> {
    let mut report = Report::new();
    let build = |cmd: &mut Command| -> Result<()> {
        for (key, _) in env::vars_os() {
            if key.to_string_lossy().starts_with("KELDRYON_") {
                cmd.env_remove(key);
            }
        }
        ensure!(
            output(cmd.stdin(Stdio::null()), 360)?.status.success(),
            "Build failed. Check cargo build --locked and Go 1.26 or newer."
        );
        Ok(())
    };
    let started = Instant::now();
    build(Command::new("cargo").args(["build", "--locked"]))?;
    record(&mut report, "server_build_ms", started);
    let bin = game::binary(root);
    let dir = tempfile::Builder::new().prefix("first game ").tempdir()?;
    let work = dir.path().canonicalize()?;
    let archive = package(root, &work, "go", "")?;
    ZipArchive::new(fs::File::open(archive)?)?.extract(&work)?;
    let module = work.join("keldryon-go");
    let started = Instant::now();
    build(
        Command::new("go")
            .current_dir(&module)
            .args(["mod", "download"]),
    )?;
    record(&mut report, "go_dependencies_ms", started);
    build(
        Command::new("go")
            .current_dir(&module)
            .args(["mod", "verify"]),
    )?;
    for (name, key) in [("guest", "guest_build_ms"), ("first", "first_build_ms")] {
        let main = work.join(format!("{name}.go"));
        fs::copy(root.join(format!("sdk/go/examples/{name}/main.go")), &main)?;
        let started = Instant::now();
        build(
            Command::new("go")
                .current_dir(&module)
                .args(["build", "-mod=readonly", "-o"])
                .arg(work.join(name))
                .arg(main),
        )?;
        record(&mut report, key, started);
    }
    let env = checks::local();
    checks::diagnose(&bin, &env, "guest")?;
    let started = Instant::now();
    play(&mut report, &bin, &work.join("guest"), &env, true)?;
    record(&mut report, "guest_session_ms", started);
    let started = Instant::now();
    let pg = Cluster::new()?;
    ensure!(
        pg.sql("postgres", "SHOW server_version_num")?
            .parse::<u32>()?
            / 10000
            == 16,
        "Use PostgreSQL 16"
    );
    pg.sql("postgres", "CREATE ROLE keldryon LOGIN")?;
    pg.sql("postgres", "CREATE DATABASE demo OWNER keldryon")?;
    let mut env = checks::local();
    env.insert("KELDRYON_DATABASE_URL".into(), pg.url("demo", "keldryon"));
    game::migrate(&bin, &env)?;
    checks::diagnose(&bin, &env, "accounts")?;
    play(&mut report, &bin, &work.join("first"), &env, false)?;
    ensure!(
        pg.sql_as(
            "demo",
            "keldryon",
            "SELECT count(*),sum(coins),sum(points) FROM keldryon.wallet_ledger"
        )? == "1|10|1",
        "Unexpected rewards"
    );
    pg.close()?;
    record(&mut report, "persistent_drill_ms", started);
    println!("{}", serde_json::to_string(&report)?);
    println!("First game OK, two guests, six moves, one reward");
    Ok(())
}
