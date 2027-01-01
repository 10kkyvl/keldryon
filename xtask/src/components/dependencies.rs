use super::*;

#[derive(Deserialize, PartialEq, Eq, PartialOrd, Ord)]
struct Key {
    name: String,
    version: String,
    source: Option<String>,
}
#[derive(Deserialize)]
struct LockEntry {
    #[serde(flatten)]
    key: Key,
    checksum: Option<String>,
}
#[derive(Deserialize)]
struct Lock {
    package: Vec<LockEntry>,
}
#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}
#[derive(Deserialize)]
struct Package {
    #[serde(flatten)]
    key: Key,
    manifest_path: PathBuf,
    license: String,
}

pub(super) fn cargo_pin(pins: &Pins, scope: &str, packages: &[Value]) -> Result<()> {
    let mut inputs = Vec::new();
    for package in packages {
        if package["checksum"].is_null() {
            continue;
        }
        let field = |k: &str| package[k].as_str().context("Missing Cargo license input");
        inputs.push((
            field("name")?,
            field("version")?,
            field("checksum")?,
            field("license")?,
        ));
    }
    inputs.sort();
    pins.verify(scope, inputs)
}

fn rust(folder: &Path, scope: &str, pins: &Pins, write: bool) -> Result<Value> {
    let bytes = fs::read(folder.join("Cargo.lock"))?;
    let lock: Lock = toml::from_str(std::str::from_utf8(&bytes)?)?;
    let metadata: Metadata = serde_json::from_slice(&run(
        folder,
        "cargo",
        &["metadata", "--locked", "--format-version", "1"],
    )?)?;
    let mut entries = BTreeMap::new();
    for package in lock.package {
        ensure!(
            entries.insert(package.key, package.checksum).is_none(),
            "Duplicate locked package"
        );
    }
    let mut crates = Vec::new();
    let mut resolved = Vec::new();
    for Package {
        key,
        manifest_path,
        license,
    } in metadata.packages
    {
        let checksum = entries
            .remove(&key)
            .context("Cargo metadata disagrees with lock")?;
        let Key {
            name,
            version,
            source,
        } = key;
        ensure!(!license.is_empty(), "Missing Cargo license");
        if let Some(source) = source {
            ensure!(
                source == "registry+https://github.com/rust-lang/crates.io-index",
                "Review Cargo registry"
            );
            crates.push(notices::Crate {
                name: name.clone(),
                version: version.clone(),
                license: license.clone(),
                checksum: checksum.clone().context("Missing Cargo checksum")?,
                manifest_path,
            });
        } else {
            ensure!(
                manifest_path == folder.join("Cargo.toml") && license == "Apache-2.0",
                "Unexpected local crate or license"
            );
        }
        resolved.push(json!({"name":name,"version":version,"license":license,"checksum":checksum}));
    }
    ensure!(entries.is_empty(), "Incomplete Cargo metadata");
    cargo_pin(pins, scope, &resolved)?;
    if scope == "server" {
        notices::check(folder, crates, write)?;
    }
    Ok(json!({"lock_sha256":sha(&bytes),"resolved_packages":resolved}))
}

pub(super) fn go(root: &Path, pins: &Pins) -> Result<Value> {
    let path = root.join("sdk/go");
    let entries = text(
        &path,
        "go",
        &[
            "list",
            "-mod=readonly",
            "-m",
            "-f",
            "{{if not .Main}}{{.Path}} {{.Version}} {{.Dir}}{{end}}",
            "all",
        ],
    )?;
    run(&path, "go", &["mod", "verify"])?;
    let sums = fs::read_to_string(path.join("go.sum"))?;
    let mut result = Vec::new();
    for line in entries.lines().filter(|s| !s.trim().is_empty()) {
        let (name, rest) = line.split_once(' ').context("Missing Go dependency name")?;
        let (version, folder) = rest
            .split_once(' ')
            .context("Missing Go dependency version")?;
        let prefix = format!("{name} {version} ");
        let mut matches = sums.lines().filter_map(|s| s.strip_prefix(&prefix));
        let checksum = matches.next().context("Missing Go checksum")?;
        ensure!(
            !folder.is_empty() && matches.next().is_none(),
            "Go dependency missing from cache or go.sum"
        );
        let license =
            fs::read(Path::new(folder).join("LICENSE.txt")).context("Review Go license")?;
        ensure!(!license.is_empty(), "Missing Go license");
        result.push(json!({"name":name,"version":version,"checksum":checksum,"license_file":"LICENSE.txt","license_sha256":sha(&license)}));
    }
    ensure!(!result.is_empty(), "Missing Go dependencies");
    pins.verify("Go SDK", &result)?;
    Ok(Value::Array(result))
}

pub(super) fn lua(root: &Path, pins: &Pins) -> Result<Value> {
    let mut packages = json!({});
    for (name, deb) in [
        ("luasocket", "lua-socket"),
        ("dkjson", "lua-dkjson"),
        ("luaossl", "lua-luaossl"),
        ("luasec", "lua-sec"),
    ] {
        let notice = Path::new("/usr/share/doc").join(deb).join("copyright");
        ensure!(
            notice.is_file(),
            "Use the Ubuntu 24.04 Lua test packages or --licenses-only"
        );
        packages[name] = json!({"package":deb,"version":text(root,"dpkg-query",&["-W","-f=${Version}",deb])?,
            "license_sha256":sha(&fs::read(notice)?)});
    }
    pins.verify("Lua test packages", &packages)?;
    Ok(packages)
}

fn oidc_example(root: &Path) -> Result<Value> {
    let folder = root.join("examples/oidc");
    let manifest = read_json(&folder.join("package.json"))?;
    let deps = &manifest["dependencies"];
    let bytes = fs::read(folder.join("package-lock.json"))?;
    let lock: Value = serde_json::from_slice(&bytes)?;
    ensure!(
        deps.is_object() && lock["packages"][""]["dependencies"] == *deps,
        "OIDC example lock differs from package.json"
    );
    let mut resolved = json!({});
    for (path, pkg) in lock["packages"]
        .as_object()
        .context("Missing OIDC packages")?
    {
        if path.is_empty() {
            continue;
        }
        ensure!(
            path.starts_with("node_modules/")
                && ["license", "version"]
                    .iter()
                    .all(|k| pkg[*k].as_str().is_some_and(|s| !s.is_empty()))
                && pkg["integrity"]
                    .as_str()
                    .is_some_and(|i| i.starts_with("sha512-")),
            "Missing OIDC dependency metadata"
        );
        resolved[path] =
            json!({"version":pkg["version"],"license":pkg["license"],"integrity":pkg["integrity"]});
    }
    for (name, version) in deps.as_object().context("Missing OIDC dependencies")? {
        ensure!(
            resolved[format!("node_modules/{name}")]["version"] == *version,
            "OIDC example needs matching pinned dependencies"
        );
    }
    Ok(json!({"lock_sha256":sha(&bytes),"resolved_packages":resolved}))
}

pub(super) fn check(root: &Path, pins: &Pins, write: bool) -> Result<Value> {
    let oidc = oidc_example(root)?;
    for path in ["LICENSE", "sdk/unity/LICENSE.md", "addons/keldryon/LICENSE"] {
        ensure!(
            sha(&fs::read(root.join(path))?) == pins.apache,
            "Missing or changed Apache-2.0 license"
        );
    }
    // Unity resolves its companion package externally.
    let unity = read_json(&root.join("sdk/unity/package.json"))?;
    ensure!(
        unity["license"] == "Apache-2.0"
            && unity["dependencies"] == json!({"com.unity.nuget.newtonsoft-json":"3.2.1"}),
        "Review Unity package licenses"
    );
    pins.verify(
        "Go declarations",
        [
            fs::read_to_string(root.join("sdk/go/go.mod"))?,
            fs::read_to_string(root.join("sdk/go/go.sum"))?,
        ],
    )?;
    pins.verify("OIDC example", &oidc)?;
    pins.verify(
        "custom rules",
        fs::read_to_string(root.join("examples/custom-rules/Cargo.toml.in"))?,
    )?;
    Ok(json!({
        "rust_sdk":rust(&root.join("sdk/rust"),"Rust SDK",pins,false)?,
        "http_example":rust(&root.join("examples/http/rust"),"HTTP example",pins,false)?,
        "server":rust(root,"server",pins,write)?,
        "oidc_example":oidc,
    }))
}
