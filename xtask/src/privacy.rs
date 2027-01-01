//! Inspect only release inputs. Report a rule and line number, never matched contents.
use crate::process::status;
use anyhow::{Context, Result, ensure};
use percent_encoding::percent_decode_str;
use regex::Regex;
use std::{
    collections::BTreeSet,
    env, fs,
    io::{BufRead, BufReader, Read, Seek, Write},
    path::Path,
    process::{Command, Stdio},
    sync::LazyLock,
};

static RULES: LazyLock<Vec<(&str, Regex)>> = LazyLock::new(|| {
    [
    ("home-path",r"(?i)/(?:users|home)/[^/\s]+|/mnt/[a-z]/user[s]/|[a-z]:/user[s]/|/roo[t]/[^/\s]"),
    ("file-uri",r"(?i)fil[e]:/{1,}[^/\s]"),
    ("private-key",r"-----BEGIN (?:\w+ )*PRIVATE KEY-----"),
    ("credential",r"(?:gh[pousr]_|github_pat_|sk-(?:proj-)?|AKIA)[A-Za-z0-9_-]{16,}|://[^/\s:@]+:[^/\s@]+@"),
    ("board-link",r"(?i)trello\.com/[bc]/|ari:cloud:trell[o]:")
].into_iter().map(|(name,re)|(name,Regex::new(re).expect("static privacy pattern"))).collect()
});

static UNC: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?:^|[^:/\w])//[\w.-]+/+[\w.$-]+").unwrap());
static SLASH: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\\u00(?:2[fF]|5[cC])|\\+/").unwrap());
static REPEATED: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"/{2,}").unwrap());

fn classify(line: &str, roots: &[String]) -> Option<&'static str> {
    let decoded = percent_decode_str(line).decode_utf8_lossy();
    let slashes = SLASH.replace_all(&decoded, "/").replace('\\', "/");
    if UNC.is_match(&slashes) {
        return Some("unc");
    }
    let normalized = REPEATED.replace_all(&slashes, "/");
    let lower = normalized.to_lowercase();
    if roots.iter().any(|s| s.len() > 2 && lower.contains(s)) {
        return Some("local-path");
    }
    RULES
        .iter()
        .find_map(|(name, re)| re.is_match(&normalized).then_some(*name))
}

fn restricted(path: &Path) -> bool {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    path.components().any(|part| {
        matches!(
            part.as_os_str().to_str(),
            Some(
                ".keldryon-local" | "Keldryon-Codex.md" | ".agents" | ".codex" | "AGENTS.md" | ".."
            )
        )
    }) || path.is_absolute()
        || matches!(
            path.extension().and_then(|s| s.to_str()),
            Some("key" | "pem" | "pfx" | "p12")
        )
        || name.starts_with("id_rsa")
        || name.starts_with("id_ed25519")
        || ((name == ".env" || name.starts_with(".env.")) && name != ".env.example")
}
fn roots(root: &Path) -> Vec<String> {
    [
        Some(root.to_owned()),
        env::home_dir(),
        root.canonicalize().ok(),
    ]
    .into_iter()
    .flatten()
    .map(|p| p.to_string_lossy().to_lowercase())
    .collect()
}

type Findings = BTreeSet<(String, usize, &'static str)>;
fn display_name(name: &str) -> String {
    name.chars()
        .take(180)
        .map(|c| {
            if c.is_ascii_alphanumeric() || "_./-".contains(c) {
                c
            } else {
                '_'
            }
        })
        .collect()
}
fn scan(prefixes: &[String], name: &str, data: &[u8], result: &mut Findings) {
    let safe = if restricted(Path::new(name)) || classify(name, prefixes).is_some() {
        result.insert(("<redacted>".into(), 1, "restricted-name"));
        "<redacted>".to_owned()
    } else {
        display_name(name)
    };
    for (i, line) in data.split(|b| *b == b'\n').enumerate() {
        if let Some(rule) = classify(&String::from_utf8_lossy(line).replace('\0', ""), prefixes) {
            result.insert((safe.clone(), i + 1, rule));
        }
    }
}
pub fn check(root: &Path, name: &str, data: &[u8]) -> Result<()> {
    let mut result = Findings::new();
    scan(&roots(root), name, data, &mut result);
    ensure!(result.is_empty(), "Restricted data in package input");
    Ok(())
}

pub(crate) fn safe_name(root: &Path, name: &str) -> String {
    if restricted(Path::new(name)) || classify(name, &roots(root)).is_some() {
        return "<redacted>".into();
    }
    display_name(name)
}

fn git(root: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let result = Command::new("git")
        .args(args)
        .current_dir(root)
        .stdin(Stdio::null())
        .output()?;
    ensure!(result.status.success(), "Failed to inspect Git inputs");
    Ok(result.stdout)
}

// A single batch process reads the index independently of the working files.
fn indexed(root: &Path, visit: &mut impl FnMut(&str, &[u8]) -> Result<()>) -> Result<()> {
    let mut list = tempfile::tempfile()?;
    let files = git(root, &["ls-files", "--stage", "-z"])?;
    let mut names = Vec::new();
    for entry in std::str::from_utf8(&files)?.split_terminator('\0') {
        let (meta, name) = entry.split_once('\t').context("Unexpected Git entry")?;
        let mut parts = meta.split_whitespace();
        ensure!(
            parts.next() != Some("160000"),
            "Review submodule separately"
        );
        let id = parts.next().context("No blob ID")?;
        writeln!(list, "{id}")?;
        names.push((name, id));
    }
    list.rewind()?;
    let mut data = tempfile::tempfile()?;
    ensure!(
        status(
            Command::new("git")
                .args(["cat-file", "--batch"])
                .current_dir(root)
                .stdin(list)
                .stdout(data.try_clone()?)
                .stderr(Stdio::null()),
            45
        )?
        .success(),
        "Git batch read failed"
    );
    data.rewind()?;
    let mut reader = BufReader::new(data);
    for (name, id) in names {
        let mut header = String::new();
        reader.read_line(&mut header)?;
        let size: usize = header
            .trim_end()
            .strip_prefix(&format!("{id} blob "))
            .context("Missing indexed blob")?
            .parse()?;
        ensure!(size <= 64 * 1024 * 1024, "Review large blob separately");
        let mut bytes = vec![0; size + 1];
        reader.read_exact(&mut bytes)?;
        ensure!(bytes.pop() == Some(b'\n'), "Incomplete indexed blob");
        visit(name, &bytes)?;
    }
    Ok(())
}

fn walk(dir: &Path, file: &mut impl FnMut(&Path) -> Result<()>) -> Result<()> {
    for e in fs::read_dir(dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            if !matches!(
                e.file_name().to_str(),
                Some(
                    ".git"
                        | "target"
                        | "__pycache__"
                        | ".keldryon-local"
                        | "node_modules"
                        | ".svelte-kit"
                )
            ) {
                walk(&e.path(), file)?;
            }
        } else {
            file(&e.path())?;
        }
    }
    Ok(())
}
// Visit indexed blobs first, then working files and new non-ignored inputs.
pub(crate) fn for_sources(
    root: &Path,
    mut visit: impl FnMut(&str, &[u8]) -> Result<()>,
) -> Result<()> {
    let from_git = root.join(".git").exists();
    if from_git {
        indexed(root, &mut visit)?;
    }
    let mut read = |path: &Path| -> Result<()> {
        let relative = path.strip_prefix(root)?;
        if !from_git && (restricted(relative) || relative.ends_with(".DS_Store")) {
            return Ok(());
        }
        let data = if path.is_symlink() {
            fs::read_link(path)?.into_os_string().into_encoded_bytes()
        } else if path.is_file() && path.canonicalize()?.starts_with(root) {
            fs::read(path)?
        } else {
            return Ok(());
        };
        visit(relative.to_str().context("Non-UTF8 name")?, &data)
    };
    if from_git {
        let entries = git(
            root,
            &[
                "ls-files",
                "-z",
                "--cached",
                "--others",
                "--exclude-standard",
            ],
        )?;
        for name in std::str::from_utf8(&entries)?.split_terminator('\0') {
            read(&root.join(name))?;
        }
    } else {
        walk(root, &mut read)?;
    }
    Ok(())
}
fn sources(root: &Path) -> Result<Findings> {
    let mut result = Findings::new();
    let prefixes = roots(root);
    for_sources(root, |name, data| {
        scan(&prefixes, name, data, &mut result);
        Ok(())
    })?;
    Ok(result)
}

fn controls() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path().canonicalize()?;
    let prefixes = roots(&root);
    let paths = [
        ["/Use", "rs/person/src"].concat(),
        ["/ho", "me/person/doc"].concat(),
        [r"C:\Use", r"rs\person\x"].concat(),
    ];
    for input in paths.iter().cloned().chain([
        [r"D:\\Use", r"rs\\person\\x"].concat(),
        ["/mnt/c/", "Users/person/a"].concat(),
        [r"\\machine", r"\share\file"].concat(),
        ["file:", "///", "sample/path"].concat(),
        [r"\/Use", r"rs\/person\/src"].concat(),
        format!("{}/example", prefixes[0]),
        "ghp_".to_owned() + &"a".repeat(20),
    ]) {
        ensure!(
            classify(&input, &prefixes).is_some(),
            "Missed private path or credential control"
        );
    }
    ensure!(
        classify("docs/protocol.md", &prefixes).is_none(),
        "Unexpected privacy false positive"
    );
    for name in ["AGENTS.md", ".agents/notes.md", ".codex/config.toml"] {
        let mut found = Findings::new();
        scan(&prefixes, &format!("candidate/{name}"), b"", &mut found);
        ensure!(
            found == Findings::from([("<redacted>".into(), 1, "restricted-name")]),
            "Private filename accepted"
        );
    }
    git(&root, &["init", "-q"])?;
    fs::write(root.join("staged"), &paths[0])?;
    fs::write(root.join("changed"), "safe")?;
    git(&root, &["add", "staged", "changed"])?;
    fs::write(root.join("staged"), "docs/protocol.md")?;
    fs::write(root.join("new"), &paths[1])?;
    fs::write(root.join("changed"), &paths[2])?;
    let got = sources(&root)?.into_iter().map(|x| x.0).collect::<Vec<_>>();
    ensure!(
        got == ["changed", "new", "staged"],
        "Index or working file missed"
    );
    Ok(())
}

pub fn run(root: &Path, args: &[String]) -> Result<()> {
    let mut args = args.iter();
    let mut package = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--test" => controls()?,
            "--package" if package.is_none() => {
                package = Some(args.next().context("Missing package path")?)
            }
            _ => anyhow::bail!("Usage: cargo xtask privacy [--test] [--package FILE]"),
        }
    }
    let mut findings = sources(root)?;
    let prefixes = roots(root);
    let docs = env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
        .join("doc");
    for p in [docs.join("keldryon"), docs.join("src/keldryon")] {
        if p.is_dir() {
            walk(&p, &mut |p| {
                if p.extension().is_some_and(|s| s == "html") && p.is_file() && !p.is_symlink() {
                    scan(
                        &prefixes,
                        p.strip_prefix(&docs)?
                            .to_str()
                            .context("Invalid doc path")?,
                        &fs::read(p)?,
                        &mut findings,
                    );
                }
                Ok(())
            })?;
        }
    }
    if let Some(package) = package {
        let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(fs::File::open(package)?));
        for entry in tar.entries()? {
            let mut entry = entry?;
            ensure!(
                entry.header().entry_type().is_file(),
                "Unexpected archive entry"
            );
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            scan(
                &prefixes,
                entry.path()?.to_str().context("Invalid archive path")?,
                &data,
                &mut findings,
            );
        }
    }
    for (file, line, rule) in &findings {
        println!("{file}:{line}:{rule}");
    }
    ensure!(findings.is_empty(), "Restricted material found");
    Ok(())
}

pub fn portable(root: &Path) -> Result<()> {
    ensure!(
        ["RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS"]
            .iter()
            .all(|s| env::var_os(s).is_none_or(|s| s.is_empty())),
        "Review existing compiler flags before building a portable binary"
    );
    let home = env::home_dir().context("Missing home directory")?;
    let cargo = env::var_os("CARGO_HOME")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| home.join(".cargo"))
        .canonicalize()?;
    let target = root.join("target");
    let flags = [
        (&home, "home"),
        (&cargo, "cargo"),
        (&root.to_path_buf(), "project"),
    ]
    .map(|(p, alias)| format!("--remap-path-prefix={}={alias}", p.display()))
    .join("\x1f");
    ensure!(
        status(
            Command::new("cargo")
                .args(["build", "--jobs", "2", "--release", "--locked"])
                .env("CARGO_ENCODED_RUSTFLAGS", flags)
                .env("CARGO_TARGET_DIR", &target),
            600
        )?
        .success(),
        "Portable build failed"
    );
    let binary = target.join("release/keldryon");
    check(root, "release/keldryon", &fs::read(&binary)?)?;
    ensure!(
        status(Command::new(binary).arg("demo"), 10)?.success(),
        "Portable demo failed"
    );
    println!("Release path scan OK");
    Ok(())
}
