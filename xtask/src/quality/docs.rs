//! Check both guide trees, the API contract and the Docker build context.
use super::*;
use regex::Regex;
use serde_json::Value;

fn json(path: &str) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}
fn content(path: &str) -> Result<String> {
    fs::read_to_string(path).with_context(|| format!("Missing {path}"))
}
fn overview(readme: &str, last: &str) -> Result<()> {
    let package = package()?;
    let version = package["version"].as_str().context("Missing version")?;
    let versions: BTreeSet<_> = Regex::new(r"\bVersion (\S+)")?
        .captures_iter(readme)
        .map(|c| c[1].to_string())
        .collect();
    ensure!(
        versions == BTreeSet::from([version.to_string()]),
        "README version drift"
    );
    let repo = package["repository"].as_str().context("No repository")?;
    ensure!(
        readme.contains(&format!("git clone {repo}.git")),
        "Clone URL drift"
    );
    ensure!(
        package["license"].as_str() == Some("Apache-2.0")
            && json("sdk/package.json")?["license"] == "Apache-2.0"
            && content("LICENSE")?.contains("Apache License"),
        "Distribution license drift"
    );
    for file in ["docs/install.md", "docs/install-ru.md"] {
        let guide = content(file)?;
        for cmd in ["cargo run --locked -- demo", "cargo xtask arena"] {
            ensure!(guide.contains(cmd), "Installation guide drift")
        }
        ensure!(
            guide.contains("remaining_tasks=0 remaining_rooms=0"),
            "Demo result drift"
        );
    }
    let mut count = 0;
    for path in files("api/*.json")? {
        count += json(&path)?
            .as_object()
            .context("Invalid operation schema")?
            .len();
    }
    ensure!(
        readme.contains(&format!("includes {count} operations")),
        "README operation count drift"
    );
    ensure!(
        readme.contains(&format!("migrations through {last}.")),
        "README migration drift"
    );
    ensure!(
        readme.contains("](docs/README.md)"),
        "Missing guide index link"
    );
    let index = content("docs/README.md")?;
    let links: BTreeSet<_> = Regex::new(r"\]\(([^/#)]+\.md)[#)]")?
        .captures_iter(&index)
        .map(|c| c[1].to_string())
        .collect();
    let russian = content("docs/ru/README.md")?;
    for path in files("docs/*.md")? {
        let file = &path["docs/".len()..];
        if matches!(file, "README.md" | "install-ru.md") {
            continue;
        }
        ensure!(links.contains(file), "Unindexed guides: {file}");
        let link = if file == "install.md" {
            "../install-ru.md"
        } else {
            file
        };
        ensure!(
            Path::new("docs/ru").join(link).is_file() && russian.contains(&format!("]({link}")),
            "Missing Russian guide {file}"
        );
    }
    ensure!(
        content("docs/godot.md")?.contains("Godot 4.8"),
        "Godot guide drift"
    );
    let unity = json("sdk/unity/package.json")?;
    ensure!(unity["version"] == version, "Unity SDK version drift");
    ensure!(unity["unity"] == "2022.3", "Review the Unity SDK minimum");
    for path in ["docs/unity.md", "docs/ru/unity.md"] {
        let guide = content(path)?;
        for item in [
            "keldryon-unity.tgz",
            unity["name"]
                .as_str()
                .context("Missing Unity package name")?,
            "Unity 6.7 LTS",
            "Unity 2022.3 LTS",
            r#"cargo xtask unity --compile "$UNITY_APP" --compat "$UNITY_COMPAT_APP" --newtonsoft "$UNITY_JSON""#,
            r#"cargo xtask unity --scene --engine "$GODOT_BIN""#,
        ] {
            ensure!(guide.contains(item), "Unity SDK guide drift in {path}");
        }
    }
    Ok(())
}

fn guides(root: &Path) -> Result<()> {
    let links = Regex::new(r"\]\(([^)# ]+)")?;
    let public = Regex::new("^keldryon-[a-z-]+$")?;
    let private = Regex::new(r"^---\nname: (keldryon-[a-z-]+)\ndescription: ([^:\n]+)\n---\n")?;
    let mut names = BTreeSet::new();
    for pattern in [
        "*.md",
        "docs/**/*.md",
        "sdk/**/*.md",
        "skills/**/*.md",
        ".agents/**/*.md",
        ".github/**/*.md",
    ] {
        for file in files(pattern)? {
            let path = Path::new(&file);
            let filename = path.file_name().unwrap().to_str().unwrap();
            if filename == "Keldryon-Codex.md" {
                continue;
            }
            let parent = path.parent().unwrap();
            let body = content(&file)?;
            for link in links.captures_iter(&body) {
                let href = &link[1];
                if href.starts_with("https://") {
                    continue;
                }
                ensure!(
                    parent
                        .join(href)
                        .canonicalize()
                        .is_ok_and(|p| p.starts_with(root) && p.is_file()),
                    "Broken relative link in {file}: {href}"
                );
            }
            if !matches!(filename, "SKILL.md" | "SKILL.ru.md") {
                continue;
            }
            let name = parent
                .file_name()
                .context("Skill has no directory")?
                .to_string_lossy();
            if path.starts_with("skills") {
                let (listing, base, sibling) = if filename == "SKILL.ru.md" {
                    ("docs/ru/skills.md", "../..", "SKILL.md")
                } else {
                    ("docs/skills.md", "..", "SKILL.ru.md")
                };
                ensure!(
                    public.is_match(&name)
                        && body.starts_with(&format!("---\nname: {name}\ndescription: "))
                        && body.contains("\nlicense: Apache-2.0\n---\n")
                        && parent.join(sibling).is_file()
                        && content(listing)?
                            .contains(&format!("]({base}/skills/{name}/{filename})")),
                    "Invalid or unlisted public skill {name}"
                );
            } else if filename == "SKILL.md" {
                let header = private.captures(&body).context("Missing skill header")?;
                ensure!(
                    header[1] == name && names.insert(name.into_owned()),
                    "Bad skill header"
                );
                ensure!(
                    ["Input", "Stop", "Return"].iter().all(|x| body.contains(x)),
                    "Incomplete skill"
                );
            }
        }
    }
    if root.join(".agents/skills").exists() {
        for role in ["verify", "rust", "docs", "trello", "perf", "privacy"] {
            ensure!(
                names.contains(&format!("keldryon-{role}")),
                "Missing core skills"
            );
        }
    }
    Ok(())
}

fn docker() -> Result<()> {
    let ignore = content(".dockerignore")?;
    let mut lines = ignore.lines();
    let mut expected: BTreeSet<String> = [
        "LICENSE",
        "THIRD_PARTY_LICENSES.txt",
        "Cargo.toml",
        "Cargo.lock",
    ]
    .map(|p| format!("!{p}"))
    .into();
    for dir in ["src", "console", "migrations"] {
        for ext in ["rs", "html", "css", "js", "sql"] {
            for name in files(&format!("{dir}/**/*.{ext}"))? {
                expected.insert(format!("!{name}"));
            }
        }
    }
    for test in [
        "src/demo/fixtures.rs",
        "src/demo/resume.rs",
        "src/rooms/limits.rs",
        "src/rooms/restore_tests.rs",
    ] {
        expected.remove(&format!("!{test}"));
    }
    ensure!(
        lines.next() == Some("**") && lines.map(String::from).collect::<BTreeSet<_>>() == expected,
        "Review Docker build allowlist"
    );
    Ok(())
}
pub fn docs(root: &Path, args: &[String]) -> Result<()> {
    ensure!(args.is_empty(), "Usage: cargo xtask docs");
    guides(root)?;
    let readme = content("README.md")?;
    let src = content("src/lib.rs")? + &content("src/api/cluster.rs")?;
    let re = Regex::new("KELDRYON_[A-Z_]+")?;
    let keys = |s: &str| {
        re.find_iter(s)
            .map(|m| m.as_str().to_owned())
            .collect::<BTreeSet<_>>()
    };
    ensure!(
        !keys(&src).is_empty() && keys(&src) == keys(&readme),
        "Configuration drift"
    );
    for cmd in ["cargo run --locked -- demo", "cargo xtask check"] {
        ensure!(readme.contains(cmd), "Quickstart drift")
    }
    ensure!(
        readme.contains("7350") && src.contains("\"7350\""),
        "Port default drift"
    );
    let server = content("src/server.rs")?;
    let public = format!("{readme}{}", content("docs/protocol.md")?);
    for url in [
        "/healthz",
        "/readyz",
        "/console/",
        "/v1/guest",
        "/v1/ws",
        "/v2/ws",
        "/lobby",
        "/arena",
        "/metrics",
    ] {
        ensure!(
            server.contains(url) && public.contains(url),
            "Endpoint drift"
        );
    }
    let disk = files("migrations/*.sql")?;
    let embedded: Vec<_> = Regex::new(r#"include_str!\("[.][.]/[.][.]/migrations/([^"]+)"\)"#)?
        .captures_iter(&content("src/api/mod.rs")?)
        .map(|c| format!("migrations/{}", &c[1]))
        .collect();
    ensure!(
        !embedded.is_empty() && disk.into_iter().eq(embedded.iter().cloned()),
        "Embedded migration drift"
    );
    overview(
        &readme,
        embedded.last().unwrap()["migrations/".len()..]
            .split('_')
            .next()
            .unwrap(),
    )?;
    // Keep copyable commands in both guide trees and the workflows in sync.
    let retired = Regex::new(r"(?:tools|sdk|site)/[\w./-]+\.py\b")?;
    let native = Regex::new(r"\b(?:cargo xtask|xtask/target/debug/xtask) ([\w-]+)")?;
    let dispatch = include_str!("../main.rs");
    for pattern in [
        ".github/workflows/*.yml",
        "README.md",
        "CONTRIBUTING.md",
        "skills/**/*.md",
        "docs/**/*.md",
    ] {
        for file in files(pattern)? {
            let text = content(&file)?;
            ensure!(!retired.is_match(&text), "Retired command in {file}");
            for cmd in native.captures_iter(&text) {
                ensure!(
                    dispatch.contains(&format!("\"{}\"", &cmd[1])),
                    "Unknown Rust command in {file}: {}",
                    &cmd[1]
                );
            }
        }
    }
    for file in [
        "docs/godot.md",
        "docs/ru/godot.md",
        "docs/packages.md",
        "docs/ru/packages.md",
    ] {
        ensure!(
            content(file)?.contains(r#"preload("res://addons/keldryon/operations.gd")"#),
            "Godot example needs the installed add-on path in {file}"
        );
    }
    docker()?;
    println!("README, guide index, links, settings, migrations and Docker inputs OK");
    Ok(())
}
