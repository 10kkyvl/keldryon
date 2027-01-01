use super::*;

type Files = BTreeMap<String, Vec<u8>>;

fn insert(root: &Path, files: &mut Files, name: String, data: Vec<u8>) -> Result<()> {
    privacy::check(root, &name, &data)?;
    ensure!(files.insert(name, data).is_none(), "Duplicate package file");
    Ok(())
}

fn zip(root: &Path, bytes: &[u8], prefix: &str, files: &mut Files) -> Result<()> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    for index in 0..archive.len() {
        let mut item = archive.by_index(index)?;
        ensure!(
            item.is_file() && !item.is_symlink() && item.enclosed_name().is_some(),
            "Unexpected zip entry"
        );
        let name = format!("{prefix}{}", item.name());
        let mut data = Vec::new();
        item.read_to_end(&mut data)?;
        insert(root, files, name, data)?;
    }
    Ok(())
}

fn inventory(root: &Path, name: &str, data: &[u8]) -> Result<(Value, Files)> {
    let mut files = Files::new();
    if name.ends_with(".tgz") || name.ends_with(".crate") {
        let mut archive = Archive::new(GzDecoder::new(data));
        for entry in archive.entries()? {
            let mut entry = entry?;
            ensure!(
                entry.header().entry_type().is_file(),
                "Unexpected tar entry"
            );
            let name = std::str::from_utf8(&entry.path_bytes())?.to_owned();
            let mut data = Vec::new();
            entry.read_to_end(&mut data)?;
            insert(root, &mut files, name, data)?;
        }
    } else if name.ends_with(".zip") || name.ends_with(".rock") {
        zip(root, data, "", &mut files)?;
        if name.ends_with(".rock") {
            let mut nested = files.iter().filter(|(k, _)| k.ends_with(".zip"));
            let (key, bytes) = nested.next().context("Missing Lua source archive")?;
            ensure!(nested.next().is_none(), "Multiple Lua source archives");
            let mut source = Files::new();
            zip(root, bytes, &format!("{key}/"), &mut source)?;
            for (key, data) in source {
                ensure!(files.insert(key, data).is_none(), "Duplicate Lua member");
            }
        }
    } else {
        insert(root, &mut files, name.to_owned(), data.to_vec())?;
    }
    let digests = files
        .iter()
        .map(|(k, v)| (k, sha(v)))
        .collect::<BTreeMap<_, _>>();
    Ok((json!({"sha256":sha(data),"files":digests}), files))
}

pub(super) fn asset(root: &Path, name: &str, files: &Files, tag: &str, pins: &Pins) -> Result<()> {
    if ![".zip", ".tgz", ".rock"].iter().any(|s| name.ends_with(s)) {
        return Ok(());
    }
    let unity = name == "keldryon-unity.tgz";
    let title = if unity { "LICENSE.md" } else { "LICENSE" };
    let mut licenses = files
        .iter()
        .filter(|(k, _)| k.rsplit('/').next() == Some(title));
    let (_, data) = licenses
        .next()
        .context("Release archive needs its Apache-2.0 license")?;
    ensure!(
        sha(data) == pins.apache && licenses.next().is_none(),
        "Invalid release license"
    );
    let version = tag.strip_prefix('v').context("Invalid release tag")?;
    if name.ends_with(".tgz") {
        let mut manifest: Value = serde_json::from_slice(
            files
                .get("package/package.json")
                .context("Missing package manifest")?,
        )?;
        if unity {
            let mut expected = read_json(&root.join("sdk/unity/package.json"))?;
            expected["version"] = version.into();
            ensure!(manifest == expected, "Unity package manifest mismatch");
        } else {
            ensure!(
                manifest
                    .as_object_mut()
                    .context("Invalid TypeScript manifest")?
                    .remove("version")
                    == Some(version.into()),
                "TypeScript package version mismatch"
            );
            pins.verify("TypeScript package", manifest)?;
        }
    } else if name.ends_with(".rock") {
        let mut specs = files.iter().filter(|(k, _)| k.ends_with(".rockspec"));
        let (_, spec) = specs.next().context("Missing Lua rockspec")?;
        ensure!(specs.next().is_none(), "Multiple Lua rockspecs");
        let rev = format!("{}-1", version.replace('-', "."));
        let source = std::str::from_utf8(spec)?.replacen(&rev, "ROCK_VERSION", 1);
        pins.verify("Lua package", source.replace(version, "VERSION"))?;
    }
    Ok(())
}

pub(super) fn sdk_files(root: &Path, out: &Path, tag: &str, pins: &Pins) -> Result<Value> {
    let names = release::names(tag);
    let expected = names
        .iter()
        .map(std::ffi::OsString::from)
        .chain([release::CHECKSUMS.into()])
        .collect::<BTreeSet<_>>();
    let found = out
        .read_dir()?
        .map(|f| f.map(|e| e.file_name()))
        .collect::<std::io::Result<BTreeSet<_>>>()?;
    ensure!(found == expected, "Unexpected or missing release file");
    let checks = out.join(release::CHECKSUMS);
    ensure!(
        checks.symlink_metadata()?.is_file() && fs::read(checks)? == release::checksums(out, tag)?,
        "Checksum mismatch"
    );

    // A replacement archive with a matching replacement digest must fail.
    let temp = tempfile::tempdir()?;
    release::rebuild(root, temp.path(), tag)?;
    let mut assets = json!({});
    for name in names {
        let bytes = fs::read(out.join(&name))?;
        ensure!(
            bytes == fs::read(temp.path().join(&name))?,
            "Release file differs from this checkout: {name}"
        );
        let (report, files) = inventory(root, &name, &bytes)?;
        asset(root, &name, &files, tag, pins)?;
        assets[name] = report;
    }
    Ok(assets)
}

pub(super) fn server_archive(root: &Path, tag: &str) -> Result<Value> {
    let manifest: toml::Value = toml::from_str(&fs::read_to_string(root.join("Cargo.toml"))?)?;
    run(
        root,
        "cargo",
        &[
            "package",
            "--locked",
            "--offline",
            "--allow-dirty",
            "--no-verify",
        ],
    )?;
    let prefix = format!("keldryon-{}", tag.strip_prefix('v').context("Invalid tag")?);
    let target = root.join(env::var_os("CARGO_TARGET_DIR").unwrap_or_else(|| "target".into()));
    let name = format!("{prefix}.crate");
    let bytes = fs::read(target.join("package").join(&name))?;
    let (report, files) = inventory(root, &name, &bytes)?;
    let mut expected = BTreeSet::new();
    let base = glob::Pattern::escape(root.to_str().context("Invalid checkout path")?);
    for entry in manifest["package"]["include"]
        .as_array()
        .context("Missing server package include list")?
    {
        let pattern = entry
            .as_str()
            .context("Invalid package glob")?
            .trim_start_matches('/');
        let options = glob::MatchOptions {
            require_literal_separator: true,
            ..Default::default()
        };
        for path in glob::glob_with(&format!("{base}/{pattern}"), options)? {
            let path = path?;
            if path.is_file() {
                expected.insert(
                    path.strip_prefix(root)?
                        .to_str()
                        .context("Invalid package filename")?
                        .to_owned(),
                );
            }
        }
    }
    let mut actual = BTreeMap::new();
    for (name, data) in files {
        let key = name
            .strip_prefix(&format!("{prefix}/"))
            .context("Unexpected server package prefix")?
            .to_owned();
        actual.insert(key, data);
    }
    ensure!(
        actual.contains_key("LICENSE") && actual.contains_key(NOTICES),
        "Server notices missing"
    );
    let keys = actual
        .keys()
        .filter(|k| !matches!(k.as_str(), ".cargo_vcs_info.json" | "Cargo.toml.orig"))
        .cloned()
        .collect::<BTreeSet<_>>();
    ensure!(keys == expected, "Server archive drift");
    for name in expected {
        let key = if name == "Cargo.toml" {
            "Cargo.toml.orig"
        } else {
            &name
        };
        ensure!(
            actual.get(key) == Some(&fs::read(root.join(name))?),
            "Server file differs from source"
        );
    }
    Ok(report)
}
