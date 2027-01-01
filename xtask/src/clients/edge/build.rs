//! Build the separate Linux client before starting either the leases or the tickets.
use super::*;

pub(super) const IMAGE: &str = "rust:1.99-slim-bookworm";

pub(super) fn probe(root: &Path, work: &Path) -> Result<PathBuf> {
    let build = work.join("probe");
    fs::create_dir_all(build.join("src"))?;
    fs::create_dir(build.join(".cargo"))?;
    let xtask = root.join("xtask");
    let manifest: toml::Table = fs::read_to_string(xtask.join("Cargo.toml"))?.parse()?;
    let mut deps = toml::Table::new();
    for key in ["anyhow", "serde_json", "rustls", "tungstenite", "httparse"] {
        deps.insert(key.into(), manifest["dependencies"][key].clone());
    }
    fs::write(
        build.join("Cargo.toml"),
        format!(
            "[package]\nname='edge-player'\nversion='0.0.0'\nedition='2024'\n{}\n[profile.dev]\ndebug=0\nincremental=false\n",
            toml::to_string(&toml::Table::from_iter([(
                "dependencies".into(),
                toml::Value::Table(deps)
            )]))?
        ),
    )?;
    fs::copy(xtask.join("Cargo.lock"), build.join("Cargo.lock"))?;
    fs::write(build.join("src/main.rs"), include_str!("probe.rs"))?;
    fs::write(build.join("src/wire.rs"), include_str!("wire.rs"))?;
    // Only send checksummed crates from the project lock. No host credentials or cache mounts.
    success(
        Command::new("cargo")
            .current_dir(&xtask)
            .args(["vendor", "--locked", "--quiet"])
            .arg(build.join("vendor")),
        180,
    )?;
    fs::write(
        build.join(".cargo/config.toml"),
        "[source.crates-io]\nreplace-with='vendored'\n[source.vendored]\ndirectory='vendor'\n",
    )?;
    let out = work.join("bin");
    fs::create_dir(&out)?;
    let mut cmd = Command::new("docker");
    cmd.args(["run","--rm","--network=none","--memory=1g","-v"])
        .arg(format!("{}:/build:ro",build.display()))
        .arg("-v").arg(format!("{}:/out",out.display()))
        .args(["-w","/build",IMAGE,"sh","-ec",
        "mkdir /tmp/probe && cp -R src Cargo.toml Cargo.lock .cargo /tmp/probe/ && ln -s /build/vendor /tmp/probe/vendor && cd /tmp/probe && cargo build --offline --jobs 2 && cp target/debug/edge-player /out/edge-player"]);
    success(&mut cmd, 360).context("Isolated Linux player build failed")?;
    Ok(out.join("edge-player"))
}
