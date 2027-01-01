//! Account for the local server, container, six SDKs and their reviewed license inputs.
//! The pins are independent of lockfile updates. Change them only after reviewing
//! the new terms, subdirectory attributions and the actual distribution.
mod archives;
mod checks;
mod dependencies;
mod image;
mod notices;

use crate::{privacy, process, release};
use anyhow::{Context, Result, bail, ensure};
use flate2::read::GzDecoder;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    io::{Cursor, Read, Seek, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use tar::Archive;
use zip::ZipArchive;

const NOTICES: &str = "THIRD_PARTY_LICENSES.txt";

#[derive(Deserialize)]
struct Pins {
    reviewed: BTreeMap<String, String>,
    debian: BTreeMap<String, String>,
    apache: String,
    rust_library: String,
}

fn sha(data: &[u8]) -> String {
    format!("{:x}", Sha256::digest(data))
}

impl Pins {
    fn load() -> Result<Self> {
        Ok(serde_json::from_str(include_str!("pins.json"))?)
    }
    fn verify(&self, scope: &str, inputs: impl Serialize) -> Result<()> {
        let mut canonical = serde_json::to_value(inputs)?;
        canonical.sort_all_objects();
        let digest = sha(&serde_json::to_vec(&canonical)?);
        ensure!(
            self.reviewed.get(scope) == Some(&digest),
            "Review {scope} licensing before release (SHA256 {digest})"
        );
        Ok(())
    }
}

fn run(root: &Path, tool: &str, args: &[&str]) -> Result<Vec<u8>> {
    // Tool diagnostics may contain local paths, accounts or private URLs.
    let mut cmd = Command::new(tool);
    cmd.current_dir(root).args(args).stdin(Stdio::null());
    for (key, _) in env::vars_os() {
        if key.to_string_lossy().starts_with("KELDRYON_") {
            cmd.env_remove(key);
        }
    }
    let output = process::output(&mut cmd, 180)
        .with_context(|| format!("Inventory command unavailable: {tool}"))?;
    ensure!(
        output.status.success(),
        "Inventory command failed ({tool}, {})",
        output.status
    );
    Ok(output.stdout)
}

fn text(root: &Path, tool: &str, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8(run(root, tool, args)?)?.trim().into())
}

fn read_json(path: &Path) -> Result<Value> {
    Ok(serde_json::from_slice(&fs::read(path)?)?)
}

fn build(
    root: &Path,
    sdk: &Path,
    image: &str,
    pins: &Pins,
    mut deps: Value,
    test: bool,
) -> Result<Value> {
    let tag = release::project_tag(root)?;
    let server = archives::server_archive(root, &tag)?;
    let assets = archives::sdk_files(root, sdk, &tag, pins)?;
    if test {
        checks::changed_assets(root, sdk, &tag, pins)?;
    }
    let container = image::container(root, image, pins)?;
    deps["go_sdk"] = dependencies::go(root, pins)?;
    deps["unity_external"] =
        read_json(&root.join("sdk/unity/package.json"))?["dependencies"].clone();
    Ok(json!({
        "format":1,"version":tag,"license":"Apache-2.0",
        "server_archive":server,"assets":assets,"container":container,
        "dependencies":deps,
        "environment":{
            "tested_lua_dependencies":dependencies::lua(root,pins)?,
            "rust":text(root,"rustc",&["--version"])?,
            "dotnet":text(root,"dotnet",&["--version"])?,
            "go":text(root,"go",&["version"])?,
            "node":text(root,"node",&["--version"])?,
            "typescript":text(root,"tsc",&["--version"])?,
        }
    }))
}

pub fn components(root: &Path, args: &[String]) -> Result<()> {
    let (mut sdk, mut image, mut out) = (None, None, None);
    let (mut test, mut local, mut write) = (false, false, false);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--sdk" if sdk.is_none() => {
                sdk = Some(root.join(it.next().context("Missing --sdk path")?))
            }
            "--image" if image.is_none() => image = Some(it.next().context("Missing --image tag")?),
            "--out" if out.is_none() => {
                out = Some(root.join(it.next().context("Missing --out path")?))
            }
            "--licenses-only" if !write => local = true,
            "--write-notices" if !local => write = true,
            "--test" => test = true,
            _ => bail!("Unexpected components option"),
        }
    }
    let pins = Pins::load()?;
    let check = || -> Result<Value> {
        let deps = dependencies::check(root, &pins, write)?;
        if test {
            checks::negative(root, &pins, &deps["server"]["resolved_packages"])?;
        }
        Ok(deps)
    };
    match (sdk, image, out) {
        (None, None, None) if local || write => {
            check()?;
            println!("Reviewed dependency inputs and server notices verified");
        }
        (Some(sdk), Some(image), Some(out)) if !local && !write => {
            ensure!(
                !out.try_exists()? && !out.is_symlink(),
                "Use a fresh inventory path"
            );
            let mut report = build(root, &sdk, image, &pins, check()?, test)?;
            report.sort_all_objects();
            let mut bytes = serde_json::to_vec_pretty(&report)?;
            bytes.push(b'\n');
            let mut temp =
                tempfile::NamedTempFile::new_in(out.parent().context("Missing output directory")?)?;
            temp.write_all(&bytes)?;
            temp.persist_noclobber(out).map_err(|e| e.error)?;
            println!(
                "Server archive, base and container files, six SDKs and dependencies verified"
            );
        }
        _ => bail!(
            "Supply --sdk, --image and --out together or choose --licenses-only or --write-notices"
        ),
    }
    Ok(())
}
