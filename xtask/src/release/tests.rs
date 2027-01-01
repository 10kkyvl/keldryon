use super::*;
use std::os::unix::fs::symlink;

#[test]
fn prerelease_identity_is_shared_by_go_rust_and_lua() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::create_dir_all(root.join("sdk/go"))?;
    fs::create_dir_all(root.join("sdk/rust"))?;
    let go = root.join("sdk/go/go.mod");
    let rust = root.join("sdk/rust/Cargo.toml");
    fs::write(&go, format!("module {GO_MODULE}\n"))?;
    let manifest = |name: &str, version: &str| {
        format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n")
    };
    for version in ["1.2.3-rc.1", "0.0.0-alpha", "0.10.1-beta.2", "0.4.0"] {
        fs::write(root.join("Cargo.toml"), manifest("keldryon", version))?;
        fs::write(&rust, manifest("keldryon-sdk", version))?;
        assert_eq!(project_tag(root)?, format!("v{version}"));
    }
    assert!(names("v1.2.3-rc.1").contains(&"keldryon-1.2.3.rc.1-1.src.rock".to_string()));
    fs::write(&rust, manifest("keldryon-sdk", "0.4.1"))?;
    assert!(project_tag(root).is_err());
    fs::write(&rust, manifest("other", "0.4.0"))?;
    assert!(project_tag(root).is_err());
    fs::write(&rust, manifest("keldryon-sdk", "0.4.0"))?;
    fs::write(go, format!("module {GO_MODULE}/v2\n"))?;
    assert!(project_tag(root).is_err());
    for version in [
        "2.0.0",
        "01.0.0",
        "1.00.0",
        "1.0.1-rc.01",
        "1.0.1+meta",
        "1.0.1-dev",
        "1.0.0/extra",
    ] {
        assert!(validate_version(version).is_err());
    }
    Ok(())
}

#[test]
fn checksums_reject_missing_empty_linked_or_oversized_assets() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let dir = tmp.path();
    let tag = "v0.4.0";
    for name in names(tag) {
        fs::write(dir.join(name), b"abc")?;
    }
    let sums = String::from_utf8(checksums(dir, tag)?)?;
    assert_eq!(sums.lines().count(), 10);
    assert!(sums.starts_with(
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad  docs-en.md\n"
    ));
    exact_files(dir, tag)?;
    fs::write(dir.join("unexpected"), b"extra")?;
    assert!(exact_files(dir, tag).is_err());
    let unity = dir.join(UNITY);
    fs::remove_file(&unity)?;
    assert!(checksums(dir, tag).is_err());
    symlink(dir.join(TYPESCRIPT), &unity)?;
    assert!(checksums(dir, tag).is_err());
    fs::remove_file(&unity)?;
    let file = fs::File::create_new(&unity)?;
    assert!(checksums(dir, tag).is_err());
    file.set_len(10_000_001)?;
    assert!(checksums(dir, tag).is_err());
    Ok(())
}

#[test]
fn sdk_release_never_replaces_a_directory_or_a_dangling_link() -> Result<()> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let tmp = tempfile::tempdir()?;
    let out = tmp.path().join("assets");
    let args = ["--out".to_owned(), install::text(&out)?];
    fs::create_dir(&out)?;
    assert!(sdk_release(root, &args).is_err());
    assert!(out.read_dir()?.next().is_none());
    fs::remove_dir(&out)?;
    symlink(tmp.path().join("missing"), &out)?;
    assert!(sdk_release(root, &args).is_err());
    assert!(out.is_symlink());
    fs::remove_file(&out)?;
    let args = [
        args[0].clone(),
        args[1].clone(),
        "--tag".to_owned(),
        "v2.0.0".to_owned(),
    ];
    assert!(sdk_release(root, &args).is_err());
    assert!(!out.exists());
    Ok(())
}
