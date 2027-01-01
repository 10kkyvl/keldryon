//! Validate the schema before allocating any output. JSON object order matters
//! in Unity constructors, while other clients deliberately sort their fields.
use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::Path;
use std::sync::LazyLock;

use anyhow::{Context, Result, bail, ensure};
use regex::Regex;
use serde::de::{self, Deserialize, Deserializer, MapAccess, SeqAccess, Visitor};
use serde_json::{Map, Value};

pub(super) type Ops = BTreeMap<String, Value>;
type Modules = BTreeMap<String, Value>;

// Value normally keeps the last duplicate. Reject duplicates before either
// contract comparison or rendering, including inside nested records.
struct Unique(Value);

impl<'de> Deserialize<'de> for Unique {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Json;
        impl<'de> Visitor<'de> for Json {
            type Value = Unique;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("JSON with unique field names")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut entries: A) -> Result<Unique, A::Error> {
                let mut result = Map::new();
                while let Some(key) = entries.next_key::<String>()? {
                    if result.contains_key(&key) {
                        return Err(de::Error::custom(format!("duplicate key {key}")));
                    }
                    result.insert(key, entries.next_value::<Unique>()?.0);
                }
                Ok(Unique(Value::Object(result)))
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut entries: A) -> Result<Unique, A::Error> {
                let mut items = Vec::new();
                while let Some(item) = entries.next_element::<Unique>()? {
                    items.push(item.0);
                }
                Ok(Unique(Value::Array(items)))
            }
            fn visit_str<E>(self, v: &str) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_bool<E>(self, v: bool) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_i64<E>(self, v: i64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_u64<E>(self, v: u64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_f64<E>(self, v: f64) -> Result<Unique, E> {
                Ok(Unique(v.into()))
            }
            fn visit_unit<E>(self) -> Result<Unique, E> {
                Ok(Unique(Value::Null))
            }
        }
        deserializer.deserialize_any(Json)
    }
}

pub(super) fn parse(data: &[u8]) -> Result<Value> {
    Ok(serde_json::from_slice::<Unique>(data)?.0)
}

pub(super) fn plain(key: &str) -> &str {
    key.strip_suffix('?').unwrap_or(key)
}

fn identifier(name: &str) -> bool {
    static IDENT: LazyLock<Regex> = LazyLock::new(|| Regex::new("^[a-z][a-z0-9_]*$").unwrap());
    IDENT.is_match(name)
}

pub(super) fn operation(name: &str) -> bool {
    name.split_once('.')
        .is_some_and(|(group, method)| identifier(group) && identifier(method))
}

pub(super) fn validate(shape: &Value) -> Result<()> {
    match shape {
        Value::Object(fields) => {
            let mut names = BTreeSet::new();
            for (key, child) in fields {
                let field = plain(key);
                ensure!(
                    identifier(field) && names.insert(field),
                    "invalid or repeated field {key}"
                );
                validate(child)?;
            }
        }
        Value::Array(items) if items.len() == 1 => validate(&items[0])?,
        Value::String(kind) if matches!(plain(kind), "string" | "number" | "boolean" | "json") => {}
        _ => bail!("invalid type"),
    }
    Ok(())
}

fn module(data: &[u8], ops: &mut Ops) -> Result<Value> {
    let value = parse(data)?;
    let entries = value
        .as_object()
        .filter(|m| !m.is_empty())
        .context("expected operations")?;
    for (name, spec) in entries {
        ensure!(
            operation(name) && !ops.contains_key(name),
            "invalid or repeated operation {name}"
        );
        ensure!(
            spec.as_object().is_some_and(|m| m.len() == 2
                && m.contains_key("input")
                && m.contains_key("output")),
            "expected input and output for {name}"
        );
        ensure!(
            spec["input"].is_object() && spec["output"].is_object(),
            "expected objects for {name}"
        );
        validate(spec)?;
        ops.insert(name.clone(), spec.clone());
    }
    Ok(value)
}

pub(super) fn contracts(root: &Path) -> Result<(Modules, Ops)> {
    let mut modules = Modules::new();
    let mut ops = Ops::new();
    let api = root.join("api");
    super::safe(&api, true)?;
    let mut files = Vec::new();
    for entry in api.read_dir()? {
        let path = entry?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            files.push(path);
        }
    }
    files.sort();
    for file in files {
        let name = file
            .file_stem()
            .and_then(|s| s.to_str())
            .context("Invalid API schema filename")?;
        let data = super::read(&file)?;
        let spec = module(&data, &mut ops).map_err(|e| anyhow::anyhow!("{name}.json: {e}"))?;
        modules.insert(name.to_owned(), spec);
    }
    ensure!(!ops.is_empty(), "No API contracts found");
    Ok((modules, ops))
}

pub(super) fn scope(op: &str) -> &'static str {
    match op {
        "auth.register" | "auth.login" | "auth.login_external" => "public",
        _ if op.starts_with("admin.") => "admin",
        _ if op.starts_with("server.") => "server",
        _ => "player",
    }
}

// These helpers receive validated ASCII identifiers only.
pub(super) fn pascal(name: &str) -> String {
    plain(name)
        .split(['.', '_'])
        .filter(|s| !s.is_empty())
        .map(capitalize)
        .collect()
}

pub(super) fn capitalize(word: &str) -> String {
    let mut s = word.to_owned();
    s[..1].make_ascii_uppercase();
    s
}

pub(super) fn sorted(shape: &Value) -> BTreeMap<&str, &Value> {
    shape
        .as_object()
        .expect("validated record")
        .iter()
        .map(|(k, v)| (k.as_str(), v))
        .collect()
}
