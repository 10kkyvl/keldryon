//! Prepare GitHub release assets locally. Only a complete installation rehearsal
//! produces a directory with a checksum marker. No GitHub access is required.
mod archive;
mod godot;
mod install;
mod lua;
mod modules;
mod node;
#[cfg(test)]
mod tests;
mod unity;

use crate::{
    generate,
    packages::{self, read},
    privacy,
    process::output,
};
use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use zip::ZipArchive;

const GO_MODULE: &str = "github.com/10kkyvl/keldryon/sdk/go";
const REPO: &str = "https://github.com/10kkyvl/keldryon";
pub const CHECKSUMS: &str = "SHA256SUMS";
const TYPESCRIPT: &str = "keldryon-sdk.tgz";
const UNITY: &str = "keldryon-unity.tgz";
const GODOT: &str = "keldryon-godot.zip";

fn validate_version(version: &str) -> Result<()> {
    ensure!(Regex::new(r"^[01]\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)(?:-(?:alpha|beta|rc)(?:\.(?:0|[1-9][0-9]*))?)?$")?.is_match(version),
        "Expected 0.x.y or 1.x.y with optional alpha, beta or rc suffix. Go v2 requires a new module path.");
    Ok(())
}

pub fn project_tag(root: &Path) -> Result<String> {
    let manifest = |name| -> Result<toml::Value> {
        Ok(toml::from_str(&fs::read_to_string(root.join(name))?)?)
    };
    let server = manifest("Cargo.toml")?;
    let rust = manifest("sdk/rust/Cargo.toml")?;
    let field = |m: &toml::Value, k: &str| {
        m.get("package")
            .and_then(|p| p.get(k))
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    let version = field(&server, "version").context("Missing server version")?;
    validate_version(&version)?;
    ensure!(
        field(&rust, "name").as_deref() == Some("keldryon-sdk")
            && field(&rust, "version").as_ref() == Some(&version),
        "Rust SDK and server versions differ"
    );
    ensure!(
        fs::read_to_string(root.join("sdk/go/go.mod"))?
            .lines()
            .next()
            == Some(&format!("module {GO_MODULE}")),
        "Go module path differs from its release tag prefix"
    );
    Ok(format!("v{version}"))
}

// This order is also the order of uploads before the Go module tag and marker.
pub fn names(tag: &str) -> Vec<String> {
    vec![
        TYPESCRIPT.into(),
        lua::filename(tag.trim_start_matches('v')),
        GODOT.into(),
        "keldryon-go.zip".into(),
        "keldryon-rust.zip".into(),
        UNITY.into(),
        "docs-en.md".into(),
        "docs-ru.md".into(),
        "skills-en.zip".into(),
        "skills-ru.zip".into(),
    ]
}

pub fn checksums(out: &Path, tag: &str) -> Result<Vec<u8>> {
    validate_version(tag.strip_prefix('v').context("Invalid SDK tag")?)?;
    let mut names = names(tag);
    names.sort();
    let mut lines = Vec::new();
    for name in names {
        let path = out.join(&name);
        let meta =
            fs::symlink_metadata(&path).with_context(|| format!("Missing release asset {name}"))?;
        ensure!(
            meta.is_file() && (1..=10_000_000).contains(&meta.len()),
            "Unsafe release asset {name}"
        );
        writeln!(lines, "{:x}  {name}", Sha256::digest(fs::read(path)?))?;
    }
    Ok(lines)
}

fn write_new(file: &Path, data: &[u8]) -> Result<()> {
    fs::File::create_new(file)?.write_all(data)?;
    Ok(())
}

fn command(program: impl AsRef<std::ffi::OsStr>, cwd: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd).stdin(Stdio::null()).env_clear();
    for var in [
        "PATH",
        "HOME",
        "TMPDIR",
        "LUA_PATH",
        "LUA_CPATH",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "GOPATH",
        "GOCACHE",
        "CC",
        "CXX",
        "SDKROOT",
        "DEVELOPER_DIR",
    ] {
        if let Some(value) = env::var_os(var) {
            cmd.env(var, value);
        }
    }
    cmd
}

fn run(cmd: &mut Command, seconds: u64, step: &str) -> Result<Vec<u8>> {
    let result = output(cmd, seconds).with_context(|| format!("Could not run {step}"))?;
    ensure!(result.status.success(), "{step} failed");
    Ok(result.stdout)
}

fn guides(root: &Path, out: &Path, tag: &str) -> Result<()> {
    run(
        command("node", &root.join("site")).arg("prepare.mjs"),
        120,
        "Pages preparation",
    )?;
    for (locale, prefix, skill) in [("en", "", "SKILL.md"), ("ru", "ru/", "SKILL.ru.md")] {
        let generated = format!("site/generated/{prefix}");
        let doc = String::from_utf8(read(root, &format!("{generated}llms-full.txt"))?)?;
        ensure!(
            doc.starts_with(&format!("# Keldryon {tag}\n")) && !doc.contains("vX.Y.Z"),
            "Mismatched release guide {locale}"
        );
        for phrase in [
            tag,
            TYPESCRIPT,
            GODOT,
            &format!("sdk/go@{tag}"),
            &format!("--tag {tag}"),
            &lua::filename(&tag[1..]),
            UNITY,
            "dev.keldryon.client",
            CHECKSUMS,
        ] {
            ensure!(
                doc.contains(phrase),
                "Missing installation details for {locale}: {phrase}"
            );
        }
        let bytes = fs::read(root.join(format!("{generated}skills.zip")))?;
        let mut expected = BTreeMap::from([("LICENSE".to_owned(), read(root, "LICENSE")?)]);
        for entry in root.join("skills").read_dir()? {
            let entry = entry?;
            let id = entry
                .file_name()
                .into_string()
                .map_err(|_| anyhow::anyhow!("Invalid skill name"))?;
            let source = String::from_utf8(read(root, &format!("skills/{id}/{skill}"))?)?
                .replace("vX.Y.Z", tag);
            expected.insert(format!("{id}/SKILL.md"), source.into_bytes());
        }
        for id in ["keldryon-sdk", "keldryon-unity"] {
            let text = std::str::from_utf8(
                expected
                    .get(&format!("{id}/SKILL.md"))
                    .context("Missing SDK skill")?,
            )?;
            ensure!(
                [tag, UNITY, "dev.keldryon.client", CHECKSUMS]
                    .iter()
                    .all(|s| text.contains(s)),
                "Incomplete Unity instructions in {locale}/{id}"
            );
        }
        let mut zip = ZipArchive::new(Cursor::new(&bytes))?;
        ensure!(
            zip.len() == expected.len(),
            "Unexpected skill archive members"
        );
        for index in 0..zip.len() {
            let mut member = zip.by_index(index)?;
            let content = expected
                .remove(member.name())
                .context("Unexpected skill archive member")?;
            ensure!(
                member.is_file() && !member.is_symlink() && member.size() == content.len() as u64,
                "Invalid skill entry"
            );
            let mut data = Vec::new();
            member.read_to_end(&mut data)?;
            ensure!(content == data, "Skill mismatch in {locale}");
            privacy::check(root, member.name(), &data)?;
        }
        write_new(&out.join(format!("skills-{locale}.zip")), &bytes)?;
        write_new(&out.join(format!("docs-{locale}.md")), doc.as_bytes())?;
    }
    Ok(())
}

fn exact_files(out: &Path, tag: &str) -> Result<()> {
    let actual = out
        .read_dir()?
        .map(|f| f.map(|e| e.file_name()))
        .collect::<std::io::Result<BTreeSet<_>>>()?;
    ensure!(
        actual == names(tag).into_iter().map(Into::into).collect(),
        "Unexpected SDK assets"
    );
    Ok(())
}

// Rebuild from the checkout for a component comparison, without installing
// anything or trusting a previously supplied digest list.
pub fn rebuild(root: &Path, out: &Path, tag: &str) -> Result<()> {
    ensure!(
        tag == project_tag(root)?,
        "Release tag does not match the checkout"
    );
    generate::run(root, &["--check".into()])?;
    if !out.try_exists()? {
        fs::create_dir_all(out)?;
    }
    ensure!(
        out.symlink_metadata()?.is_dir() && out.read_dir()?.next().is_none(),
        "Expected empty release directory"
    );
    let version = &tag[1..];
    guides(root, out, tag)?;
    node::build(root, out, version)?;
    lua::build(root, out, version)?;
    for lang in ["godot", "go", "rust"] {
        packages::package(root, out, lang, version)?;
    }
    unity::build(root, out, version)?;
    exact_files(out, tag)
}

struct Options {
    out: PathBuf,
    tag: String,
    engine: String,
    edge: bool,
}

fn options(root: &Path, args: &[String], install: bool) -> Result<Options> {
    let mut it = args.iter();
    let mut out = None;
    let mut tag = project_tag(root)?;
    let mut engine = "godot".to_owned();
    let mut edge = false;
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--out" => out = Some(root.join(it.next().context("Missing --out value")?)),
            "--tag" => tag = it.next().context("Missing --tag value")?.clone(),
            "--engine" if install => engine = it.next().context("Missing --engine value")?.clone(),
            "--edge" if install => edge = true,
            _ => {
                bail!("Expected --out DIR [--tag TAG] and for sdk-release [--engine PATH] [--edge]")
            }
        }
    }
    let out = out.context("Missing --out DIR")?;
    ensure!(
        tag == project_tag(root)?,
        "Release tag must be {}",
        project_tag(root)?
    );
    Ok(Options {
        out,
        tag,
        engine,
        edge,
    })
}

pub fn rebuild_cli(root: &Path, args: &[String]) -> Result<()> {
    let opts = options(root, args, false)?;
    rebuild(root, &opts.out, &opts.tag)
}

pub fn sdk_release(root: &Path, args: &[String]) -> Result<()> {
    let Options {
        out,
        tag,
        engine,
        edge,
    } = options(root, args, true)?;
    ensure!(
        !out.try_exists()? && !out.is_symlink(),
        "Use a new release directory"
    );
    let parent = out.parent().context("Missing release directory parent")?;
    fs::create_dir_all(parent)?;
    let work = tempfile::Builder::new()
        .prefix(".sdk-")
        .tempdir_in(parent)?;
    let stage = work.path().join("release");
    rebuild(root, &stage, &tag)?;
    let expected = checksums(&stage, &tag)?;
    let assets = stage.canonicalize()?;
    unity::test(root, &assets, &tag[1..], &engine)?;
    node::test(root, &assets, edge)?;
    lua::test(root, &assets, &tag[1..], edge)?;
    godot::test(root, &assets, &engine, edge)?;
    modules::test(root, &assets, &tag, edge)?;
    exact_files(&stage, &tag)?;
    ensure!(
        checksums(&stage, &tag)? == expected,
        "An installation modified a release file"
    );
    write_new(&stage.join(CHECKSUMS), &expected)?;
    ensure!(
        !out.try_exists()? && !out.is_symlink(),
        "Release directory was occupied"
    );
    fs::rename(stage, out)?;
    println!("Ready locally: {tag}, six SDKs, EN/RU guides and skills, {CHECKSUMS}");
    Ok(())
}
