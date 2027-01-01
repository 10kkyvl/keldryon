use super::archive::{Files, install_files, tarball, verify_tar};
use super::*;
use serde_json::{Value, json};

fn inventory(base: &Path, folder: &Path, files: &mut BTreeSet<String>) -> Result<()> {
    ensure!(
        folder.symlink_metadata()?.is_dir(),
        "Unexpected Unity directory"
    );
    for child in folder.read_dir()? {
        let child = child?;
        let kind = child.file_type()?;
        if kind.is_dir() {
            inventory(base, &child.path(), files)?;
        } else {
            ensure!(kind.is_file(), "Unexpected Unity input");
            files.insert(
                child
                    .path()
                    .strip_prefix(base)?
                    .to_str()
                    .context("Invalid Unity filename")?
                    .to_owned(),
            );
        }
    }
    Ok(())
}

fn members(root: &Path, version: &str) -> Result<Files> {
    let base = root.join("sdk/unity");
    let mut names = BTreeSet::new();
    for name in ["Client.cs", "Keldryon.asmdef", "Operations.cs", "Wire.cs"] {
        names.insert(format!("Runtime/{name}"));
        names.insert(format!("Runtime/{name}.meta"));
    }
    names.insert("Samples~/Sparks/Sparks.cs".into());
    names.insert("Samples~/Sparks/SparksScene.cs".into());
    let mut found = BTreeSet::new();
    for dir in ["Runtime", "Samples~"] {
        inventory(&base, &base.join(dir), &mut found)?;
    }
    ensure!(
        names == found,
        "Unexpected or missing Unity runtime or sample"
    );
    for name in [
        "Runtime.meta",
        "package.json",
        "package.json.meta",
        "LICENSE.md",
        "LICENSE.md.meta",
    ] {
        names.insert(name.into());
    }
    let mut files = Files::new();
    for name in names {
        let mut data = read(root, &format!("sdk/unity/{name}"))?;
        if name == "package.json" {
            let mut manifest: Value = serde_json::from_slice(&data)?;
            ensure!(
                manifest["name"] == "dev.keldryon.client"
                    && manifest["license"] == "Apache-2.0"
                    && manifest["unity"] == "2022.3"
                    && manifest["dependencies"]
                        == json!({"com.unity.nuget.newtonsoft-json":"3.2.1"})
                    && manifest["samples"]
                        .as_array()
                        .is_some_and(|a| a.len() == 1 && a[0]["path"] == "Samples~/Sparks"),
                "Unexpected Unity package identity or dependencies"
            );
            manifest["version"] = version.into();
            data = serde_json::to_vec_pretty(&manifest)?;
            data.push(b'\n');
            privacy::check(root, &name, &data)?;
        }
        if name == "LICENSE.md" {
            ensure!(data == read(root, "LICENSE")?, "Unity license mismatch");
        }
        files.insert(format!("package/{name}"), data);
    }
    Ok(files)
}

pub(super) fn build(root: &Path, out: &Path, version: &str) -> Result<()> {
    write_new(&out.join(UNITY), &tarball(&members(root, version)?)?)
}

fn install(root: &Path, archive: &Path, version: &str, work: &Path) -> Result<PathBuf> {
    let files = verify_tar(archive, &members(root, version)?)?;
    install_files(work, files)?;
    Ok(work.join("package"))
}

pub(super) fn test(root: &Path, out: &Path, version: &str, engine: &str) -> Result<()> {
    let work = tempfile::Builder::new().prefix("Unity SDK ").tempdir()?;
    let package = install(root, &out.join(UNITY), version, work.path())?;
    crate::clients::unity(
        root,
        &[
            "--package".into(),
            package
                .to_str()
                .context("Invalid Unity install location")?
                .into(),
            "--engine".into(),
            engine.into(),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unity_release_contents() -> Result<()> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
        let tmp = tempfile::tempdir()?;
        let version = "1.2.3-rc.1";
        for output in ["a", "b"] {
            let dir = tmp.path().join(output);
            fs::create_dir(&dir)?;
            build(root, &dir, version)?;
        }
        let path = tmp.path().join("a").join(UNITY);
        assert!(fs::read(&path)? == fs::read(tmp.path().join("b").join(UNITY))?);
        let package = install(root, &path, version, &tmp.path().join("project"))?;
        let manifest: Value = serde_json::from_slice(&fs::read(package.join("package.json"))?)?;
        assert_eq!(manifest["version"], version);
        assert_eq!(manifest["name"], "dev.keldryon.client");
        assert!(package.join("Runtime/Operations.cs").is_file());
        assert!(package.join("Samples~/Sparks/SparksScene.cs").is_file());
        assert!(!package.join("Tests~").exists());
        let mut names = BTreeSet::new();
        inventory(&package, &package, &mut names)?;
        assert!(names.iter().all(|n| !n.ends_with(".dll")));
        let rejected = tmp.path().join("other");
        assert!(install(root, &path, "1.2.3", &rejected).is_err());
        let mut altered = members(root, version)?;
        altered.insert("package/extra".into(), vec![]);
        fs::write(&path, tarball(&altered)?)?;
        assert!(install(root, &path, version, &rejected).is_err());
        assert!(!rejected.exists());
        Ok(())
    }
}
