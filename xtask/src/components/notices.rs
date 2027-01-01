//! Assemble notices from the exact .crate bytes verified against Cargo.lock.
//! The mutable source directory is used only to locate the registry cache.
use super::*;
use std::os::unix::fs::PermissionsExt;

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Crate {
    pub name: String,
    pub version: String,
    pub license: String,
    pub checksum: String,
    pub manifest_path: PathBuf,
}

fn terms(krate: &Crate) -> Result<(&'static str, BTreeSet<&'static str>)> {
    let mut paths = BTreeSet::new();
    // The accompanying LICENSE supplies Apache-2.0 for dual-licensed code.
    let chosen = match krate.license.as_str() {
        "MIT" | "Unlicense OR MIT" | "BSD-3-Clause" => {
            paths.insert(
                if krate.name == "zmij" || krate.license == "Unlicense OR MIT" {
                    "LICENSE-MIT"
                } else {
                    "LICENSE"
                },
            );
            if krate.license == "BSD-3-Clause" {
                "BSD-3-Clause"
            } else {
                "MIT"
            }
        }
        "(MIT OR Apache-2.0) AND Unicode-3.0" => {
            paths.insert("LICENSE-UNICODE");
            "Apache-2.0 AND Unicode-3.0"
        }
        "MIT OR Apache-2.0"
        | "MIT/Apache-2.0"
        | "Apache-2.0 OR MIT"
        | "Apache-2.0 OR BSL-1.0 OR MIT"
        | "Zlib OR Apache-2.0 OR MIT"
        | "MIT OR Apache-2.0 OR LGPL-2.1-or-later"
        | "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT" => "Apache-2.0",
        _ => bail!("Review server license for {}-{}", krate.name, krate.version),
    };
    if krate.name == "futures-channel" {
        paths.insert("src/mpsc/queue.rs");
    }
    Ok((chosen, paths))
}

fn read_notices(
    krate: &Crate,
    package: &str,
    mut required: BTreeSet<&str>,
) -> Result<BTreeMap<String, String>> {
    let root = krate
        .manifest_path
        .parent()
        .and_then(Path::parent)
        .context("Missing Cargo registry source")?;
    let registry = root
        .parent()
        .and_then(Path::parent)
        .context("Missing Cargo registry")?;
    let cache = registry
        .join("cache")
        .join(root.file_name().context("Missing registry name")?);
    let bytes =
        fs::read(cache.join(format!("{package}.crate"))).context("Missing cached Cargo archive")?;
    ensure!(
        sha(&bytes) == krate.checksum,
        "Cargo cache differs from lock for {package}"
    );
    let mut archive = Archive::new(GzDecoder::new(bytes.as_slice()));
    let mut found = BTreeMap::new();
    let prefix = format!("{package}/");
    for file in archive.entries()? {
        let mut file = file?;
        if !file.header().entry_type().is_file() {
            continue;
        }
        let name = file.path_bytes();
        let path = std::str::from_utf8(&name)?
            .strip_prefix(&prefix)
            .context("Unexpected Cargo archive prefix")?;
        // Keep additional attributions even when the package offers a choice.
        let upper = path.to_ascii_uppercase();
        if !required.remove(path)
            && !["NOTICE", "COPYRIGHT", "LICENSE-THIRD-PARTY"]
                .iter()
                .any(|p| upper.starts_with(p))
            && !path.ends_with("/LICENSE")
        {
            continue;
        }
        let path = path.to_owned();
        let mut text = String::new();
        file.read_to_string(&mut text)?;
        let mut text = text.trim().replace("\r\n", "\n");
        if path.ends_with(".rs") {
            ensure!(
                text.starts_with("/* Copyright"),
                "Review futures-channel queue notice"
            );
            text.truncate(
                text.find("*/")
                    .context("Incomplete futures-channel notice")?
                    + 2,
            );
        }
        ensure!(
            !text.is_empty() && found.insert(path, text).is_none(),
            "Empty or duplicate license"
        );
    }
    ensure!(
        required.is_empty(),
        "Missing required license for {package}"
    );
    Ok(found)
}

fn render(root: &Path, mut crates: Vec<Crate>) -> Result<Vec<u8>> {
    crates.sort();
    let mut rows = Vec::new();
    // Group identical notices in order of first appearance.
    let mut groups: Vec<(String, Vec<String>)> = Vec::new();
    for krate in crates {
        let package = format!("{}-{}", krate.name, krate.version);
        let (chosen, paths) = terms(&krate)?;
        rows.push(format!("{package}  {chosen}"));
        for (name, text) in read_notices(&krate, &package, paths)? {
            let label = format!("{package}/{name}");
            if let Some((_, labels)) = groups.iter_mut().find(|(t, _)| *t == text) {
                labels.push(label);
            } else {
                groups.push((text, vec![label]));
            }
        }
    }
    let mut parts=vec!["Keldryon server dependency licenses".into(),
        "This list covers Cargo.lock, including build and platform dependencies.\nThe selected terms for each package appear below. See the accompanying\nLICENSE for Apache-2.0. Additional notices follow the package list.".into(),
        rows.join("\n")];
    for (text, labels) in groups {
        parts.push(labels.join("\n"));
        parts.push(text);
    }
    let data = format!("{}\n", parts.join("\n\n")).into_bytes();
    privacy::check(root, NOTICES, &data)?;
    Ok(data)
}

pub(super) fn verify(expected: &[u8], actual: &[u8]) -> Result<()> {
    ensure!(expected == actual, "Refresh and review {NOTICES}");
    Ok(())
}

pub(super) fn check(root: &Path, crates: Vec<Crate>, write: bool) -> Result<()> {
    let data = render(root, crates)?;
    let path = root.join(NOTICES);
    ensure!(!path.is_symlink(), "Unsafe notice file");
    if write {
        let mut temp = tempfile::NamedTempFile::new_in(root)?;
        temp.write_all(&data)?;
        temp.as_file()
            .set_permissions(fs::Permissions::from_mode(0o644))?;
        temp.persist(path).map_err(|e| e.error)?;
    } else {
        ensure!(path.is_file(), "Missing {NOTICES}");
        verify(&data, &fs::read(path)?)?;
    }
    Ok(())
}
