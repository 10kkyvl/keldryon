//! Negative controls exercise the same checks used to approve candidate bytes.
use super::*;
use image::{BIN, PREFIX};
use zip::{ZipWriter, write::SimpleFileOptions};

pub(super) fn negative(root: &Path, pins: &Pins, server: &Value) -> Result<()> {
    let original = server
        .as_array()
        .context("Missing Cargo packages")?
        .iter()
        .filter(|p| p["checksum"].is_string())
        .cloned()
        .collect::<Vec<_>>();
    ensure!(!original.is_empty(), "No server dependencies to verify");
    dependencies::cargo_pin(pins, "server", &original)?;
    for (key, value) in [
        ("license", "MIT AND LicenseRef-Unknown".to_owned()),
        ("checksum", "0".repeat(64)),
        ("version", "0.0.0-test".to_owned()),
    ] {
        let mut packages = original.clone();
        packages[0][key] = value.into();
        ensure!(
            dependencies::cargo_pin(pins, "server", &packages).is_err(),
            "Cargo {key} drift accepted"
        );
    }
    let mut packages = original;
    let mut extra = packages[0].clone();
    extra["name"] = "new-dependency".into();
    packages.push(extra);
    ensure!(
        dependencies::cargo_pin(pins, "server", &packages).is_err(),
        "Unexpected dependency accepted"
    );
    ensure!(
        archives::asset(root, "sdk.zip", &BTreeMap::new(), "v0.0.0", pins).is_err(),
        "Missing license accepted"
    );
    let data = fs::read(root.join(NOTICES))?;
    let (_, short) = data.split_last().context("Empty server notices")?;
    ensure!(
        notices::verify(&data, short).is_err(),
        "Truncated notice accepted"
    );
    let mut files = image::Files::new();
    for (name, digest) in [
        ("LICENSE", pins.apache.clone()),
        (NOTICES, sha(&data)),
        ("COPYRIGHT-library.html", pins.rust_library.clone()),
    ] {
        files.insert(format!("{PREFIX}{name}"), (0o644, 0, 0, digest));
    }
    files.insert(BIN.into(), (0o755, 0, 0, sha(b"server")));
    image::notices(root, pins, &files)?;
    for (mode, digest) in [
        (0o755, sha(b"")),
        (0o644, sha(b"server")),
        (0o777, "32:link".to_owned()),
    ] {
        let mut changed = files.clone();
        changed.insert(BIN.into(), (mode, 0, 0, digest));
        ensure!(
            image::notices(root, pins, &changed).is_err(),
            "Invalid server binary accepted"
        );
    }
    for path in files.keys() {
        let mut changed = files.clone();
        changed.remove(path);
        ensure!(
            image::notices(root, pins, &changed).is_err(),
            "Incomplete image accepted"
        );
    }
    files.insert(format!("{PREFIX}{NOTICES}"), (0o644, 0, 0, sha(short)));
    ensure!(
        image::notices(root, pins, &files).is_err(),
        "Modified notice accepted"
    );
    Ok(())
}

pub(super) fn changed_assets(root: &Path, folder: &Path, tag: &str, pins: &Pins) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let out = temp.path();
    for name in release::names(tag) {
        fs::copy(folder.join(&name), out.join(&name))?;
    }
    let path = out.join("keldryon-go.zip");
    let mut zip = ZipWriter::new_append(fs::OpenOptions::new().read(true).write(true).open(path)?)?;
    zip.start_file("unexpected", SimpleFileOptions::default())?;
    zip.write_all(b"test")?;
    zip.finish()?;
    fs::write(out.join(release::CHECKSUMS), release::checksums(out, tag)?)?;
    let err = archives::sdk_files(root, out, tag, pins)
        .err()
        .context("Modified SDK accepted")?;
    ensure!(
        err.to_string() == "Release file differs from this checkout: keldryon-go.zip",
        "Unexpected failure in changed SDK control"
    );
    let wrong = if tag == "v0.0.0" { "v0.0.1" } else { "v0.0.0" };
    ensure!(
        archives::sdk_files(root, folder, wrong, pins).is_err(),
        "Wrong SDK version accepted"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_inputs_and_attributions() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let mut pins = Pins::load()?;
        pins.reviewed.insert(
            "fixture".into(),
            sha(br#"{"a":{"first":1,"second":true},"z":1}"#),
        );
        pins.verify("fixture", json!({"z":1,"a":{"second":true,"first":1}}))?;
        assert!(
            pins.verify("fixture", json!({"z":1,"a":{"second":false,"first":1}}))
                .is_err()
        );
        let data = fs::read(root.join("LICENSE"))?;
        let mut files = BTreeMap::from([("package/LICENSE".to_owned(), data.clone())]);
        archives::asset(root, "sdk.zip", &files, "v1.0.0", &pins)?;
        files.insert("other/LICENSE".to_owned(), data);
        assert!(archives::asset(root, "sdk.zip", &files, "v1.0.0", &pins).is_err());
        Ok(())
    }
}
