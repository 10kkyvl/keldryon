//! Exercise the same executable used by CI in a checkout with no build tools.
use std::{
    fs,
    path::Path,
    process::{Command, Output},
};
use tempfile::TempDir;

fn invoke(root: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_xtask"))
        .current_dir(root)
        .env_clear()
        .env("PATH", "")
        .args(args)
        .output()
        .unwrap()
}

fn fixture() -> TempDir {
    let tmp = tempfile::Builder::new()
        .prefix("Keldryon SDK ")
        .tempdir()
        .unwrap();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    for path in [
        "LICENSE",
        "sdk/guest.gd",
        "sdk/client.gd",
        "sdk/rotation.gd",
        "sdk/arena.gd",
        "fixtures/v1/room.json",
    ] {
        let dest = tmp.path().join(path);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::copy(root.join(path), dest).unwrap();
    }
    for dir in ["api", "fixtures/compat/v1"] {
        let dest = tmp.path().join(dir);
        fs::create_dir_all(&dest).unwrap();
        for entry in root.join(dir).read_dir().unwrap() {
            let file = entry.unwrap();
            fs::copy(file.path(), dest.join(file.file_name())).unwrap();
        }
    }
    tmp
}

fn reject(root: &Path, why: &str) {
    let before = fs::read(root.join("sdk/operations.ts")).unwrap();
    for args in [&["generate"][..], &["generate", "--check"]] {
        let output = invoke(root, args);
        assert_eq!(output.status.code(), Some(1));
        let reason = String::from_utf8(output.stderr).unwrap();
        assert!(reason.contains(why), "{reason}");
        assert_eq!(fs::read(root.join("sdk/operations.ts")).unwrap(), before);
    }
}

#[test]
fn clean_generation_matches_every_checked_in_byte() {
    let dir = fixture();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let missing = invoke(dir.path(), &["generate", "--check"]);
    assert_eq!(missing.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&missing.stderr).contains("SDK drift"));
    assert!(!dir.path().join("sdk/operations.ts").exists());
    assert!(!dir.path().join("addons").exists());
    for args in [
        &["generate"][..],
        &["generate", "--check"],
        &["compat", "--test"],
    ] {
        let output = invoke(dir.path(), args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    for path in [
        "sdk/operations.ts",
        "sdk/operations.gd",
        "sdk/go/operations.go",
        "sdk/lua/keldryon/operations.lua",
        "sdk/rust/src/operations.rs",
        "sdk/unity/Runtime/Operations.cs",
        "addons/keldryon/client.gd",
        "addons/keldryon/rotation.gd",
        "addons/keldryon/guest.gd",
        "addons/keldryon/arena.gd",
        "addons/keldryon/operations.gd",
        "addons/keldryon/LICENSE",
    ] {
        assert!(
            fs::read(root.join(path)).unwrap() == fs::read(dir.path().join(path)).unwrap(),
            "{path}"
        );
    }
}

#[test]
fn malformed_schemas_never_partially_refresh_clients() {
    let dir = fixture();
    let root = dir.path();
    assert!(invoke(root, &["generate"]).status.success());
    fs::write(root.join("sdk/operations.ts"), "stale").unwrap();
    for (fields, reason) in [
        (r#"{"a":[{"n":"number","n":"boolean"}]}"#, "duplicate key"),
        (
            r#"{"a":"number","a?":"string"}"#,
            "invalid or repeated field",
        ),
        (r#"{"a":[]}"#, "invalid type"),
        (r#"{"a":"number??"}"#, "invalid type"),
        (r#"{"a?":"number?"}"#, "Unsupported omission semantics"),
        (r#"{"a_b":"number","a__b":"number"}"#, "duplicate Go field"),
    ] {
        let schema = format!(r#"{{"extra.get":{{"input":{fields},"output":{{}}}}}}"#);
        fs::write(root.join("api/extra.json"), schema).unwrap();
        reject(root, reason);
    }
    fs::remove_file(root.join("api/extra.json")).unwrap();
    fs::write(root.join("addons/keldryon/private"), "unexpected").unwrap();
    reject(root, "Unexpected files");
}

#[cfg(unix)]
#[test]
fn linked_output_is_rejected_before_any_write() {
    let dir = fixture();
    let root = dir.path();
    assert!(invoke(root, &["generate"]).status.success());
    fs::write(root.join("sdk/operations.ts"), "stale").unwrap();
    let linked = root.join("sdk/unity/Runtime/Operations.cs");
    fs::remove_file(&linked).unwrap();
    let sentinel = root.join("outside");
    fs::write(&sentinel, "preserve").unwrap();
    std::os::unix::fs::symlink(&sentinel, linked).unwrap();
    reject(root, "Unsafe SDK path");
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "preserve");
}
