use super::*;
use flate2::{Compression, write::GzEncoder};
use tar::{Builder, Header};

fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap()
}

fn sequence(prefix: &str, n: usize) -> Vec<String> {
    (0..n).map(|i| format!("{prefix}{i}")).collect()
}

#[test]
fn boundary_at_every_alignment() -> Result<()> {
    let code = sequence("part", 40);
    for pad in 0..20 {
        let mut index = Index::default();
        index.add("a", &format!("{}{}", "prefix ".repeat(pad), code.join(" ")))?;
        assert_eq!(
            index.matches(&format!("else {}", code.join("();\n").to_uppercase()), ""),
            [("a", pad, 1)]
        );
        assert!(index.matches(&code[1..].join(" "), "").is_empty());
    }
    let mut unicode = Index::default();
    unicode.add("b", &"Straße ".repeat(40))?;
    assert_eq!(unicode.matches(&"STRASSE ".repeat(40), ""), [("b", 0, 0)]);
    Ok(())
}

#[test]
fn licensed_text_and_binary() {
    for value in [
        concat!("// Copy", "right (c) ", "2025 Example"),
        concat!("SPDX-", "License-Identifier: MIT"),
        "\0",
    ] {
        let result = index::project(root(), [("main.rs".into(), value.as_bytes().to_vec())]);
        assert!(result.err().unwrap().to_string().starts_with("Review"));
    }
    assert!(
        index::project(root(), [])
            .err()
            .unwrap()
            .to_string()
            .contains("No source text")
    );
}

#[test]
fn additional_match_in_reviewed_pair() -> Result<()> {
    let platforms = "android-arm64 darwin-arm64 darwin-x64 freebsd-x64 linux-arm-gnueabihf linux-arm64-gnu linux-arm64-musl linux-x64-gnu linux-x64-musl win32-arm64-msvc win32-x64-msvc";
    let metadata = format!(
        "optionalDependencies {}",
        platforms
            .split_whitespace()
            .map(|name| format!("lightningcss-{name} 1.33.0"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let other = sequence("word", 40).join(" ");
    let mut index = Index::default();
    index.add(
        "site/package-lock.json",
        &format!("first {metadata} second {other}"),
    )?;
    let peer = "sveltejs/kit/pnpm-lock.yaml";
    assert!(index.matches(&metadata, peer).is_empty());
    assert!(!index.matches(&metadata, "other/pnpm-lock.yaml").is_empty());
    assert!(
        !index
            .matches(&format!("{metadata} else {other}"), peer)
            .is_empty()
    );
    assert!(!index.matches(&format!("first {metadata}"), peer).is_empty());
    Ok(())
}

#[test]
fn corrupt_or_empty_inputs_cannot_pass() -> Result<()> {
    assert!(!references::pins(root())?.is_empty());
    let data = sequence("step_", 50).join(" ").into_bytes();
    let (index, _) = index::project(root(), [("local.go".into(), data.clone())])?;
    let mut tar = Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut entry = Header::new_ustar();
    entry.set_size(data.len() as u64);
    tar.append_data(&mut entry, "upstream/main.go", &data[..])?;
    let bytes = tar.into_inner()?.finish()?;
    let digest = "30fe82998dbdb84e26b8c08f18023779c594d1737cf0442dbe13a12932c6d1f9";
    let (count, hits) = references::compare(root(), &index, "test/example", &bytes[..], digest)?;
    assert_eq!(count, 1);
    assert_eq!(hits, [("local.go".to_owned(), 0, "main.go".to_owned(), 0)]);
    assert!(
        references::compare(root(), &index, "test/example", &bytes[..], &"0".repeat(64))
            .unwrap_err()
            .to_string()
            .contains("digest")
    );
    assert!(
        references::compare(
            root(),
            &index,
            "test/example",
            &bytes[..bytes.len() - 4],
            digest
        )
        .is_err()
    );
    let tmp = tempfile::tempdir()?;
    assert!(references::all(root(), &index, Some(tmp.path())).is_err());
    Ok(())
}
