//! Verify changes from the perspective of the installed v1 caller. Old inputs
//! must still work and all new replies must pass the old strict decoder.
use super::{
    read, run,
    schema::{self, Ops, plain},
};
use anyhow::{Result, bail, ensure};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

const SNAPSHOT: &str = "fixtures/compat/v1";
const ROOM: &str = "fixtures/v1/room.json";
// Deliberately independent of the generator and mutable contracts.
const PINS: [(&str, &str); 5] = [
    (
        "index.ts",
        "7a292ac4b2052955977b45355cb934372b2d63c8955d00735b5c791354883909",
    ),
    (
        "operations.ts",
        "cafe023da45fde05799b9bd3889a7e3637189a1d2238f458aba07042b90c3811",
    ),
    (
        "package.json",
        "609158e6c5fbc237939fa3ddf7faab80ab690bdc0c8d584414a885130103c4e8",
    ),
    (
        "room.json",
        "43e6f1f7a7c14ef63815f46574ac9ad02cc41fc347f7d7e608e8c9355885fa21",
    ),
    (
        "rpc.json",
        "3bcb7ba7f4a82d59633e30bd3c930ec4a1d8f5b07bf24a626fb99cc1cd863395",
    ),
];

fn accepts(sent: &Value, accepted: &Value, path: &str) -> Result<()> {
    if sent == accepted
        || matches!(accepted.as_str(), Some("json" | "json?"))
        || sent.as_str().is_some_and(|s| accepted == &format!("{s}?"))
    {
        return Ok(());
    }
    match (sent, accepted) {
        (Value::Array(a), Value::Array(b)) => accepts(&a[0], &b[0], &format!("{path}[]")),
        (Value::Object(a), Value::Object(b)) => {
            for (key, source) in a {
                let field = plain(key);
                let Some(target) = b.get(field).or_else(|| b.get(&format!("{field}?"))) else {
                    bail!("v1 incompatible: {path}.{field}")
                };
                accepts(source, target, &format!("{path}.{field}"))?;
            }
            for key in b.keys() {
                ensure!(
                    key.ends_with('?') || a.contains_key(key),
                    "v1 incompatible: {path}.{key}"
                );
            }
            Ok(())
        }
        _ => bail!("v1 incompatible: {path}"),
    }
}

fn rpc(old: &Ops, new: &Ops) -> Result<()> {
    for (name, spec) in old {
        let Some(next) = new.get(name) else {
            bail!("v1 incompatible: {name}")
        };
        accepts(&spec["input"], &next["input"], &format!("{name}.input"))?;
        accepts(&next["output"], &spec["output"], &format!("{name}.output"))?;
    }
    Ok(())
}

fn guest(old: &Value, new: &Value, path: &str) -> Result<()> {
    match (old, new) {
        (Value::Array(steps), Value::Array(current)) => {
            // Appending examples is safe, reordering old ones is not.
            for (index, step) in steps.iter().enumerate() {
                let Some(next) = current.get(index) else {
                    bail!("v1 incompatible: {path}[{index}]")
                };
                guest(step, next, &format!("{path}[{index}]"))?;
            }
        }
        (Value::Object(before), Value::Object(after)) => {
            for key in before.keys().chain(after.keys()).collect::<BTreeSet<_>>() {
                let (Some(a), Some(b)) = (before.get(key), after.get(key)) else {
                    bail!("v1 incompatible: {path}.{key}")
                };
                guest(a, b, &format!("{path}.{key}"))?;
            }
        }
        _ => ensure!(old == new, "v1 incompatible: {path}"),
    }
    Ok(())
}

pub(super) fn verify(root: &Path, ops: &Ops) -> Result<()> {
    let mut files = std::collections::BTreeMap::new();
    for (name, digest) in PINS {
        let data = read(&root.join(SNAPSHOT).join(name))?;
        ensure!(
            format!("{:x}", Sha256::digest(&data)) == digest,
            "Modified v1 baseline: {name}"
        );
        files.insert(name, data);
    }
    rpc(&serde_json::from_slice(&files["rpc.json"])?, ops)?;
    let updated = schema::parse(&read(&root.join(ROOM))?)
        .map_err(|_| anyhow::anyhow!("Malformed guest contract"))?;
    guest(
        &serde_json::from_slice(&files["room.json"])?,
        &updated,
        "guest",
    )
}

fn rejected(result: Result<()>, expected: &str) -> Result<()> {
    match result {
        Err(e) if e.to_string() == expected => Ok(()),
        Err(e) => Err(e),
        Ok(()) => bail!("Missed compatibility fault at {expected}"),
    }
}

pub(super) fn controls(root: &Path) -> Result<()> {
    let old: Ops = serde_json::from_slice(&read(&root.join(SNAPSHOT).join("rpc.json"))?)?;
    for field in [
        "match.move",
        "match.move.input.take",
        "auth.me.input.device",
        "auth.me.output.tag",
        "match.get.output.version",
        "lobby.get.output.members[].present",
        "wallet.history.input.limit",
    ] {
        let mut mutated = old.clone();
        match field {
            "match.move" => {
                mutated.remove(field);
            }
            "match.move.input.take" => {
                mutated.get_mut("match.move").unwrap()["input"]["take"] = json!("string")
            }
            "auth.me.input.device" => {
                mutated.get_mut("auth.me").unwrap()["input"]["device"] = json!("number")
            }
            "auth.me.output.tag" => {
                mutated.get_mut("auth.me").unwrap()["output"]["tag?"] = json!("string")
            }
            "match.get.output.version" => {
                mutated.get_mut("match.get").unwrap()["output"]["version"] = json!("number?")
            }
            "lobby.get.output.members[].present" => {
                mutated.get_mut("lobby.get").unwrap()["output"]["members"][0]
                    .as_object_mut()
                    .unwrap()
                    .remove("present");
            }
            "wallet.history.input.limit" => {
                mutated.get_mut("wallet.history").unwrap()["input"]
                    .as_object_mut()
                    .unwrap()
                    .remove("limit?");
            }
            _ => unreachable!(),
        }
        rejected(rpc(&old, &mutated), &format!("v1 incompatible: {field}"))?;
    }
    let mut expanded = old.clone();
    expanded.insert("sample.read".into(), json!({"input":{},"output":{}}));
    expanded.get_mut("match.get").unwrap()["output"]["turn_id"] = json!("number");
    expanded.get_mut("auth.me").unwrap()["input"]["device?"] = json!("number");
    rpc(&old, &expanded)?;
    let room: Value = serde_json::from_slice(&read(&root.join(SNAPSHOT).join("room.json"))?)?;
    let mut altered = room.clone();
    altered[6]["expect"]["from"] = json!("1");
    rejected(
        guest(&room, &altered, "guest"),
        "v1 incompatible: guest[6].expect.from",
    )?;
    check_writes(root, &old)
}

fn check_writes(root: &Path, old: &Ops) -> Result<()> {
    let temp = tempfile::Builder::new()
        .prefix("SDK compatibility ")
        .tempdir()?;
    let work = temp.path();
    let mut inputs = vec!["LICENSE".to_owned(), ROOM.to_owned()];
    inputs.extend(PINS.map(|(name, _)| format!("{SNAPSHOT}/{name}")));
    inputs.extend(super::GODOT_SOURCES.map(|name| format!("sdk/{name}")));
    for name in inputs {
        let path = work.join(&name);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, read(&root.join(&name))?)?;
    }
    fs::create_dir(work.join("api"))?;
    let schema = work.join("api/game.json");
    let original = serde_json::to_vec_pretty(old)?;
    fs::write(&schema, &original)?;
    run(work, &[])?;
    let targets = [
        "sdk/operations.ts",
        "sdk/operations.gd",
        "sdk/unity/Runtime/Operations.cs",
        "sdk/go/operations.go",
        "sdk/rust/src/operations.rs",
        "sdk/lua/keldryon/operations.lua",
        "addons/keldryon/operations.gd",
    ];
    let check = ["--check".to_owned()];
    let mut updated = old.clone();
    updated.insert(
        "example.inspect".into(),
        json!({"input":{"slot_id":"number","names?":["string"]},"output":{"found":"boolean"}}),
    );
    fs::write(&schema, serde_json::to_vec(&updated)?)?;
    let err = run(work, &check).expect_err("new operation must invalidate all SDKs");
    ensure!(
        targets.iter().all(|name| err.to_string().contains(name)),
        "New operation did not invalidate all six SDKs"
    );
    run(work, &[])?;
    for name in targets {
        ensure!(
            fs::read_to_string(work.join(name))?.contains("example.inspect"),
            "Missing new operation in {name}"
        );
    }
    fs::write(&schema, original)?;
    run(work, &[])?;
    // Synchronized drift and a rewritten baseline must both fail before writes.
    for path in [schema.clone(), work.join(targets[0]), work.join(targets[1])] {
        let data = fs::read_to_string(&path)?;
        let marker = r#""take": "number""#;
        ensure!(
            data.matches(marker).count() == 1,
            "Expected one move argument in each contract"
        );
        fs::write(path, data.replace(marker, r#""take": "string""#))?;
    }
    let snapshot = || {
        targets
            .iter()
            .map(|n| work.join(n))
            .chain([schema.clone()])
            .map(fs::read)
            .collect::<std::io::Result<Vec<_>>>()
    };
    let before = snapshot()?;
    for reason in [
        "v1 incompatible: match.move.input.take",
        "Modified v1 baseline: rpc.json",
    ] {
        for mode in [&[][..], &check] {
            rejected(run(work, mode), reason)?;
            ensure!(
                snapshot()? == before,
                "Compatibility check modified the SDK"
            );
        }
        fs::write(work.join(SNAPSHOT).join("rpc.json"), "{}")?;
    }
    Ok(())
}
