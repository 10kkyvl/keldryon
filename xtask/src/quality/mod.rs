mod docs;
mod probe;
use crate::{checks, generate, privacy, process};
use anyhow::{Context, Result, ensure};
pub use docs::docs;
pub use probe::probe;
use std::{
    collections::BTreeSet,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn files(pattern: &str) -> Result<BTreeSet<String>> {
    let mut set = BTreeSet::new();
    for path in glob::glob(pattern)? {
        let path = path?;
        if path.is_file() {
            set.insert(
                path.into_os_string()
                    .into_string()
                    .ok()
                    .context("Invalid filename")?,
            );
        }
    }
    Ok(set)
}

fn package() -> Result<toml::Value> {
    let data: toml::Value = toml::from_str(&fs::read_to_string("Cargo.toml")?)?;
    data.get("package").cloned().context("Missing package")
}

fn inputs() -> Result<BTreeSet<String>> {
    let mut paths = BTreeSet::new();
    for item in package()?["include"]
        .as_array()
        .context("Missing package inputs")?
    {
        let pattern = item.as_str().context("Expected package glob")?;
        let pattern = pattern.strip_prefix('/').unwrap_or(pattern);
        ensure!(
            Path::new(pattern)
                .components()
                .all(|p| matches!(p, std::path::Component::Normal(_))),
            "Unsafe package pattern"
        );
        paths.extend(files(pattern)?);
    }
    Ok(paths)
}

fn archive(root: &Path) -> Result<()> {
    let target = env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let pkg = package()?;
    let base = format!(
        "{}-{}",
        pkg["name"].as_str().context("Missing name")?,
        pkg["version"].as_str().context("Missing version")?
    );
    let path = target.join("package").join(format!("{base}.crate"));
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(&path)?));
    let mut expected = inputs()?;
    expected.insert("Cargo.toml.orig".into());
    let mut seen = BTreeSet::new();
    for entry in tar.entries()? {
        let entry = entry?;
        let path = entry.path()?;
        let name = path
            .strip_prefix(&base)?
            .to_str()
            .context("Invalid archive filename")?;
        ensure!(
            entry.header().entry_type().is_file() && seen.insert(name.to_owned()),
            "Review duplicate or unsafe package input"
        );
    }
    seen.remove(".cargo_vcs_info.json");
    ensure!(
        seen == expected,
        "Review package manifest: {:?}",
        expected.symmetric_difference(&seen).collect::<Vec<_>>()
    );
    privacy::run(
        root,
        &[
            "--package".into(),
            path.to_str().context("Invalid package path")?.into(),
        ],
    )
}

fn run(program: &str, args: &[&str]) -> Result<()> {
    println!("+ {program} {}", args.join(" "));
    ensure!(
        process::status(Command::new(program).args(args), 420)?.success(),
        "Check failed: {program} {}",
        args.join(" ")
    );
    Ok(())
}

pub fn check(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask check");
    privacy::run(root, &["--test".into()])?;
    crate::provenance::provenance(root, &[])?;
    docs(root, &[])?;
    generate::compat(root, &["--test".into()])?;
    generate::run(root, &["--check".into()])?;
    probe(root, &[])?;
    let manifest = "xtask/Cargo.toml";
    run(
        "cargo",
        &["fmt", "--manifest-path", manifest, "--", "--check"],
    )?;
    run(
        "cargo",
        &[
            "clippy",
            "--manifest-path",
            manifest,
            "--all-targets",
            "--locked",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    run("cargo", &["test", "--manifest-path", manifest, "--locked"])?;
    run("cargo", &["fmt", "--all", "--", "--check"])?;
    run(
        "cargo",
        &[
            "clippy",
            "--workspace",
            "--all-targets",
            "--locked",
            "--",
            "-D",
            "warnings",
        ],
    )?;
    run("cargo", &["test", "--workspace", "--locked"])?;
    run("cargo", &["build", "--workspace", "--locked"])?;
    run("cargo", &["doc", "--workspace", "--no-deps", "--locked"])?;
    checks::startup(root)?;
    run("cargo", &["run", "--locked", "--", "demo"])?;
    run(
        "cargo",
        &[
            "package",
            "--locked",
            "--allow-dirty",
            "--no-verify",
            "--offline",
        ],
    )?;
    archive(root)?;
    println!("Checks passed");
    Ok(())
}
