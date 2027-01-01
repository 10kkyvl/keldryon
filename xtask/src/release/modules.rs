//! Resolve both module tags from a fresh local repository. Never tag the checkout.
use super::*;
use crate::clients::{installed_arena, installed_edge};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

fn fixture(root: &Path, out: &Path, source: &Path, tag: &str) -> Result<String> {
    for (lang, paths) in [("go", packages::GO), ("rust", packages::RUST)] {
        let file = out.join(format!("keldryon-{lang}.zip"));
        let mut zip = ZipArchive::new(fs::File::open(file)?)?;
        ensure!(zip.len() == paths.len() + 1, "Invalid module archive size");
        let mut files = archive::Files::new();
        for (index, name) in paths.iter().copied().chain(["LICENSE"]).enumerate() {
            let src = if name == "LICENSE" {
                "LICENSE".to_owned()
            } else {
                format!("sdk/{lang}/{name}")
            };
            let reference = read(root, &src)?;
            let mut item = zip.by_index(index)?;
            ensure!(
                item.name() == format!("keldryon-{lang}/{name}")
                    && item.is_file()
                    && !item.is_symlink()
                    && item.size() == reference.len() as u64,
                "Invalid module archive entry"
            );
            let mut bytes = Vec::new();
            item.read_to_end(&mut bytes)?;
            ensure!(bytes == reference, "Module differs from the checkout");
            files.insert(name.to_owned(), bytes);
        }
        archive::install_files(&source.join("sdk").join(lang), files)?;
    }
    for args in [
        &["init", "-q"][..],
        &["add", "sdk"],
        &[
            "-c",
            "user.name=SDK",
            "-c",
            "user.email=sdk@example.invalid",
            "commit",
            "-qm",
            "SDK",
        ],
        &["tag", tag],
        &["tag", &format!("sdk/go/{tag}")],
    ] {
        run(
            command("git", source)
                .args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_NOSYSTEM", "1"),
            15,
            "Temporary module repository",
        )?;
    }
    const ENCODE: &percent_encoding::AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'_')
        .remove(b'-')
        .remove(b'.')
        .remove(b'~');
    let scheme = "file";
    Ok(format!(
        "{scheme}://{}",
        utf8_percent_encode(&install::text(source)?, ENCODE)
    ))
}

fn build_go(root: &Path, go: &Path, cache: &Path, uri: &str, tag: &str) -> Result<()> {
    fs::create_dir(go)?;
    let examples = root.join("sdk/go/examples");
    fs::copy(examples.join("guest/main.go"), go.join("main.go"))?;
    for name in ["resume", "arena", "edge"] {
        fs::create_dir(go.join(name))?;
        fs::copy(
            examples.join(name).join("main.go"),
            go.join(name).join("main.go"),
        )?;
    }
    let execute = |args: &[&str], timeout| {
        run(
            command("go", go)
                .args(args)
                .env("GOWORK", "off")
                .env("GOMODCACHE", cache)
                .env("GOPRIVATE", "github.com/10kkyvl/keldryon")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", format!("url.{uri}.insteadOf"))
                .env("GIT_CONFIG_VALUE_0", REPO),
            timeout,
            "Go module consumer",
        )
    };
    let build = [
        &["mod", "init", "example.org/game"][..],
        &["get", &format!("{GO_MODULE}@{tag}")],
        &["build", "-o", "game", "."],
        &["build", "-o", "resume-game", "./resume"],
        &["build", "-o", "arena-game", "./arena"],
        &["build", "-o", "edge-game", "./edge"],
    ]
    .into_iter()
    .try_for_each(|args| execute(args, 120).map(drop));
    // Go stores modules read-only. Let it clean the isolated cache on failure too.
    let cleanup = execute(&["clean", "-modcache"], 30);
    build?;
    cleanup?;
    Ok(())
}

fn build_rust(root: &Path, rust: &Path, uri: &str, tag: &str) -> Result<()> {
    fs::create_dir_all(rust.join("src/bin"))?;
    let examples = root.join("sdk/rust/examples");
    fs::copy(examples.join("guest.rs"), rust.join("src/main.rs"))?;
    for name in ["resume.rs", "arena.rs", "edge.rs"] {
        fs::copy(examples.join(name), rust.join("src/bin").join(name))?;
    }
    fs::write(
        rust.join("Cargo.toml"),
        format!(
            r#"[package]
name = "game"
version = "0.1.0"
edition = "2024"

[dependencies]
keldryon-sdk = {{ git = "{uri}", tag = "{tag}" }}
"#
        ),
    )?;
    run(
        command("cargo", rust).args(["build", "--quiet", "--target-dir", "build"]),
        180,
        "Rust module consumer",
    )?;
    Ok(())
}

pub(super) fn test(root: &Path, out: &Path, tag: &str, edge: bool) -> Result<()> {
    let temp = tempfile::Builder::new().prefix("SDK modules ").tempdir()?;
    let work = temp.path().canonicalize()?;
    let uri = fixture(root, out, &work.join("source"), tag)?;
    let go = work.join("game-go");
    let rust = work.join("game-rust");
    build_go(root, &go, &work.join("cache"), &uri, tag)?;
    build_rust(root, &rust, &uri, tag)?;
    let bin = rust.join("build/debug");
    let game = install::guest_server(root)?;
    for (path, marker) in [
        (go.join("game"), "guest=ok"),
        (bin.join("game"), "guest=ok"),
        (go.join("resume-game"), "resume=ok"),
        (bin.join("resume"), "resume=ok"),
    ] {
        install::marker(command(path, &work).env_clear(), &game, marker, 30)?;
    }
    game.stop()?;
    installed_arena(
        root,
        &[
            ("go", &work, &[install::text(&go.join("arena-game"))?]),
            ("rust", &work, &[install::text(&bin.join("arena"))?]),
        ],
    )?;
    if edge {
        installed_edge(
            root,
            &[
                ("go", &work, &[install::text(&go.join("edge-game"))?]),
                ("rust", &work, &[install::text(&bin.join("edge"))?]),
            ],
        )?;
    }
    Ok(())
}
