//! Compare the flattened filesystem against the exact local base without
//! starting either image or contacting a registry.
use super::*;

pub(super) const PREFIX: &str = "usr/local/share/keldryon/";
pub(super) const BIN: &str = "usr/local/bin/keldryon";
pub(super) type Files = BTreeMap<String, (u32, u64, u64, String)>;

#[derive(Serialize, PartialEq)]
struct Package {
    name: String,
    version: String,
    notice: String,
}

fn packages(status: &str) -> Result<Vec<Package>> {
    let mut packages = Vec::new();
    for stanza in status.split("\n\n") {
        let field = |prefix: &str| stanza.lines().find_map(|line| line.strip_prefix(prefix));
        if field("Status: ") == Some("install ok installed") {
            packages.push(Package {
                name: field("Package: ")
                    .context("Missing Debian package name")?
                    .into(),
                version: field("Version: ")
                    .context("Missing Debian package version")?
                    .into(),
                notice: String::new(),
            });
        }
    }
    ensure!(!packages.is_empty(), "Missing base package metadata");
    Ok(packages)
}

fn extract(root: &Path, id: &str) -> Result<(Files, Vec<Package>)> {
    let mut stream = tempfile::tempfile()?;
    let status = process::status(
        Command::new("docker")
            .current_dir(root)
            .args(["export", id])
            .stdout(stream.try_clone()?)
            .stdin(Stdio::null())
            .stderr(Stdio::null()),
        90,
    )?;
    ensure!(status.success(), "Docker export failed");
    stream.rewind()?;
    let mut archive = Archive::new(stream);
    let mut files = Files::new();
    let mut installed = None;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let kind = entry.header().entry_type();
        if kind.is_dir() {
            continue;
        }
        let name = std::str::from_utf8(&entry.path_bytes())?.to_owned();
        let value = if kind.is_file() {
            if name == "var/lib/dpkg/status" {
                let mut status = String::new();
                entry.read_to_string(&mut status)?;
                installed = Some(packages(&status)?);
                sha(status.as_bytes())
            } else {
                let mut digest = Sha256::new();
                std::io::copy(&mut entry, &mut digest)?;
                format!("{:x}", digest.finalize())
            }
        } else {
            let target = entry.link_name_bytes().unwrap_or_default();
            format!("{:02x}:{}", kind.as_byte(), std::str::from_utf8(&target)?)
        };
        let h = entry.header();
        ensure!(
            files
                .insert(name, (h.mode()?, h.uid()?, h.gid()?, value))
                .is_none(),
            "Duplicate container entry"
        );
    }
    Ok((files, installed.context("Missing base package metadata")?))
}

fn filesystem(root: &Path, image: &str) -> Result<(Files, Vec<Package>)> {
    ensure!(
        Regex::new("^sha256:[a-f0-9]{64}$")?.is_match(image),
        "Invalid Docker image ID"
    );
    let id = text(
        root,
        "docker",
        &["create", "--network", "none", "--pull=never", image],
    )?;
    ensure!(
        Regex::new("^[a-f0-9]{64}$")?.is_match(&id),
        "Invalid temporary container ID"
    );
    let result = extract(root, &id);
    run(root, "docker", &["rm", "-v", &id])?;
    result
}

pub(super) fn notices(root: &Path, pins: &Pins, files: &Files) -> Result<BTreeSet<String>> {
    let (mode, _, _, digest) = files.get(BIN).context("Missing server file")?;
    ensure!(
        mode & 1 != 0 && Regex::new("^[a-f0-9]{64}$")?.is_match(digest) && *digest != sha(b""),
        "Expected a non-empty executable server file"
    );
    let mut allowed = BTreeSet::from([BIN.to_owned()]);
    for (name, digest) in [
        ("LICENSE", &pins.apache),
        (NOTICES, &sha(&fs::read(root.join(NOTICES))?)),
        ("COPYRIGHT-library.html", &pins.rust_library),
    ] {
        let key = format!("{PREFIX}{name}");
        ensure!(
            files
                .get(&key)
                .is_some_and(|entry| &entry.3 == digest && entry.0 & 4 != 0),
            "Review missing, unreadable or changed image notice {name}"
        );
        allowed.insert(key);
    }
    Ok(allowed)
}

fn debian(pins: &Pins, packages: &mut [Package], files: &Files) -> Result<()> {
    let valid = Regex::new("^[a-z0-9][a-z0-9.+-]*$")?;
    let digest = Regex::new("^[a-f0-9]{64}$")?;
    let mut seen = BTreeSet::new();
    for pkg in packages {
        ensure!(
            valid.is_match(&pkg.name) && seen.insert(pkg.name.clone()),
            "Invalid or duplicate Debian package"
        );
        let mut dir = format!("usr/share/doc/{}", pkg.name);
        // Debian shares GCC runtime notices via sibling directory symlinks.
        if let Some(link) = files.get(&dir) {
            let target = link
                .3
                .strip_prefix("32:")
                .filter(|s| valid.is_match(s))
                .context("Unexpected Debian notice link")?;
            dir = format!("usr/share/doc/{target}");
        }
        pkg.notice = format!("{dir}/copyright");
        let hash = &files
            .get(&pkg.notice)
            .context("Missing Debian copyright information")?
            .3;
        ensure!(digest.is_match(hash), "Invalid Debian notice");
        ensure!(
            pins.debian.get(&pkg.name) == Some(hash),
            "Review Debian copyright for {} ({hash})",
            pkg.name
        );
    }
    for key in pins.debian.keys() {
        ensure!(
            seen.contains(key),
            "Review Debian copyright for {key} (removed)"
        );
    }
    let common = files
        .iter()
        .filter(|(k, _)| k.starts_with("usr/share/common-licenses/"))
        .map(|(k, v)| (k, &v.3))
        .collect::<BTreeMap<_, _>>();
    pins.verify("Debian common licenses", common)
}

pub(super) fn container(root: &Path, image: &str, pins: &Pins) -> Result<Value> {
    let endpoint = text(
        root,
        "docker",
        &[
            "context",
            "inspect",
            "--format",
            "{{.Endpoints.docker.Host}}",
        ],
    )?;
    ensure!(
        endpoint.starts_with("unix://")
            && env::var_os("DOCKER_HOST")
                .is_none_or(|v| v.as_encoded_bytes().starts_with(b"unix://")),
        "Use a local Docker Unix socket"
    );
    ensure!(
        Regex::new("^[a-z0-9][a-z0-9./:_-]*$")?.is_match(image),
        "Use a local image tag"
    );
    let [base, built]: [Value; 2] = serde_json::from_slice(&run(
        root,
        "docker",
        &["image", "inspect", "debian:bookworm-slim", image],
    )?)?;
    let layers = built["RootFS"]["Layers"]
        .as_array()
        .context("Missing image layers")?;
    let original = base["RootFS"]["Layers"]
        .as_array()
        .context("Missing base layers")?;
    ensure!(
        layers.len() == original.len() + 3
            && layers.starts_with(original)
            && built["Config"]["User"] == "65532:65532"
            && built["Config"]["Entrypoint"] == json!(["keldryon"]),
        "Unexpected image base or launcher"
    );
    let (source, mut packages) = filesystem(root, base["Id"].as_str().context("Missing base ID")?)?;
    let (files, installed) = filesystem(root, built["Id"].as_str().context("Missing image ID")?)?;
    let extra = notices(root, pins, &files)?;
    ensure!(
        installed == packages
            && source.iter().all(|(k, v)| files.get(k) == Some(v))
            && files
                .keys()
                .filter(|k| !source.contains_key(*k))
                .cloned()
                .collect::<BTreeSet<_>>()
                == extra,
        "Container filesystem drift"
    );
    debian(pins, &mut packages, &files)?;
    Ok(json!({"id":built["Id"],"base":base["Id"],"packages":packages,"files":files}))
}
