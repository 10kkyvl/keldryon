use super::archive::{Files, tarball, verify_tar};
use super::*;
use crate::clients::{installed_arena, installed_edge};
use serde_json::{Map, json};

const MODULES: [&str; 8] = [
    "index",
    "arena",
    "guest",
    "inbox",
    "operations",
    "rotation",
    "routing",
    "slots",
];
const SMOKE: &str = r#"
import { adminClient, playerClient, publicClient, RpcError, serverClient } from "@keldryon/sdk";
import { openArena, openActiveArena } from "@keldryon/sdk/arena";
import { GuestError, openGuest } from "@keldryon/sdk/guest";
import { Inbox } from "@keldryon/sdk/inbox";
import { operations, scopes } from "@keldryon/sdk/operations";
import { resumeRotation, rotateSecret } from "@keldryon/sdk/rotation";
import { routedMove } from "@keldryon/sdk/routing";
import { prepareSlot, loadSlot } from "@keldryon/sdk/slots";

const client = publicClient(7350);
const methods = [client.auth.register, playerClient, adminClient, serverClient, Inbox, resumeRotation,
  rotateSecret, routedMove, prepareSlot, loadSlot, openArena, openActiveArena];
if (methods.some(method => typeof method !== "function") ||
    !operations["auth.register"] || scopes["auth.register"] !== "public") {
  throw new Error("Broken SDK exports");
}
try {
  publicClient(0);
  throw new Error("Invalid RPC port accepted");
} catch (error) {
  if (!(error instanceof RpcError && error.code === "invalid_port")) throw error;
}
try {
  await openGuest(0);
  throw new Error("Invalid guest port accepted");
} catch (error) {
  if (!(error instanceof GuestError && error.code === "invalid_port")) throw error;
}
"#;

fn npm(cwd: &Path, args: &[&str]) -> Result<()> {
    let parent = cwd.parent().context("Missing npm workspace")?;
    run(
        command("npm", cwd)
            .args(args)
            .args([
                "--offline",
                "--ignore-scripts",
                "--no-audit",
                "--no-fund",
                "--no-update-notifier",
                "--loglevel=error",
                "--cache",
            ])
            .arg(parent.join("cache"))
            .arg("--userconfig")
            .arg(parent.join("empty.npmrc")),
        60,
        "Offline npm command",
    )?;
    Ok(())
}

fn manifest(version: &str) -> Result<Vec<u8>> {
    let exports: Map<_, _> = MODULES
        .iter()
        .map(|&name| {
            let key = if name == "index" {
                ".".into()
            } else {
                format!("./{name}")
            };
            (
                key,
                json!({"types":format!("./{name}.d.ts"),"import":format!("./{name}.js")}),
            )
        })
        .collect();
    let mut bytes = serde_json::to_vec_pretty(&json!({
        "name":"@keldryon/sdk","version":version,"private":true,
        "license":"Apache-2.0","type":"module","engines":{"node":"26.x"},
        "types":"./index.d.ts","exports":exports
    }))?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(super) fn build(root: &Path, out: &Path, version: &str) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let compiled = temp.path().join("compiled");
    let stage = temp.path().join("package");
    fs::create_dir(&stage)?;
    run(
        command("tsc", &root.join("sdk"))
            .args(["--project", "tsconfig.json", "--outDir"])
            .arg(&compiled)
            .args([
                "--noEmit",
                "false",
                "--declaration",
                "--newLine",
                "lf",
                "--rewriteRelativeImportExtensions",
            ]),
        60,
        "Compile TypeScript SDK",
    )?;
    let mut files = Files::from([
        ("package/package.json".into(), manifest(version)?),
        ("package/LICENSE".into(), read(root, "LICENSE")?),
        ("package/README.md".into(), read(root, "sdk/README.md")?),
        ("package/upgrade.mjs".into(), read(root, "sdk/upgrade.mjs")?),
    ]);
    // TypeScript rewrites runtime imports but leaves declarations pointing to .ts files.
    let declarations = Regex::new(r#"(from "\./\w+)\.ts""#)?;
    for name in MODULES {
        let js = fs::read(compiled.join(format!("{name}.js")))?;
        let dts = fs::read_to_string(compiled.join(format!("{name}.d.ts")))?;
        let dts = declarations.replace_all(&dts, r#"$1.js""#);
        files.insert(format!("package/{name}.js"), js);
        files.insert(
            format!("package/{name}.d.ts"),
            dts.into_owned().into_bytes(),
        );
    }
    for (name, bytes) in &files {
        privacy::check(root, name, bytes)?;
        write_new(&temp.path().join(name), bytes)?;
    }
    npm(&stage, &["pack"])?;
    let packed = stage.join(format!("keldryon-sdk-{version}.tgz"));
    // npm versions can vary header fields even for identical members. Normalize
    // metadata after checking that npm packed exactly the intended files.
    let verified = verify_tar(&packed, &files)?;
    write_new(&out.join(TYPESCRIPT), &tarball(&verified)?)
}

fn imports(mut text: String, base: &str) -> String {
    for name in MODULES {
        let subpath = if name == "index" {
            String::new()
        } else {
            format!("/{name}")
        };
        text = text.replace(
            &format!("\"{base}/{name}.ts\""),
            &format!("\"@keldryon/sdk{subpath}\""),
        );
    }
    text
}

pub(super) fn test(root: &Path, out: &Path, edge: bool) -> Result<()> {
    let temp = tempfile::Builder::new().prefix("keldryon sdk ").tempdir()?;
    let dir = temp.path().join("consumer");
    fs::create_dir(&dir)?;
    fs::write(
        dir.join("package.json"),
        r#"{"private":true,"type":"module"}"#,
    )?;
    npm(
        &dir,
        &[
            "install",
            "--no-save",
            &install::text(&out.join(TYPESCRIPT))?,
        ],
    )?;
    fs::write(
        dir.join("types.ts"),
        imports(fs::read_to_string(root.join("sdk/types.test.ts"))?, "."),
    )?;
    fs::write(dir.join("smoke.ts"), SMOKE)?;
    run(
        command("tsc", &dir).args([
            "--strict",
            "--exactOptionalPropertyTypes",
            "--noUncheckedIndexedAccess",
            "--target",
            "ES2022",
            "--module",
            "NodeNext",
            "types.ts",
            "smoke.ts",
        ]),
        60,
        "Check installed TypeScript types",
    )?;
    run(
        command("node", &dir).arg("smoke.js"),
        15,
        "Check installed TypeScript exports",
    )?;
    for name in ["resume", "arena", "edge"] {
        let path = format!("{name}.mts");
        let text = fs::read_to_string(root.join("sdk/examples").join(&path))?;
        fs::write(dir.join(path), imports(text, ".."))?;
    }
    let game = install::guest_server(root)?;
    install::marker(
        command("node", &dir).arg("resume.mts"),
        &game,
        "resume=ok",
        25,
    )?;
    game.stop()?;
    installed_arena(root, &[("ts", &dir, &["node".into(), "arena.mts".into()])])?;
    if edge {
        installed_edge(root, &[("ts", &dir, &["node".into(), "edge.mts".into()])])?;
    }
    Ok(())
}
