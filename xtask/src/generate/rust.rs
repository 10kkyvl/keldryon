use super::schema::{Ops, pascal, plain, scope, sorted};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

fn model(
    out: &mut String,
    names: &mut BTreeSet<String>,
    name: String,
    shape: &Value,
) -> Result<String> {
    match shape {
        Value::Array(items) => return Ok(format!("Vec<{}>", model(out, names, name, &items[0])?)),
        Value::String(kind) => {
            let ty = match plain(kind) {
                "string" => "String",
                "number" => "i64",
                "boolean" => "bool",
                "json" => "Value",
                _ => unreachable!("validated scalar"),
            };
            return Ok(if kind.ends_with('?') {
                format!("Option<{ty}>")
            } else {
                ty.to_owned()
            });
        }
        _ => {}
    }
    ensure!(
        names.insert(name.clone()),
        "Rust model name collision: {name}"
    );
    let mut fields = String::new();
    for (key, child) in sorted(shape) {
        let field = plain(key);
        let mut ty = model(out, names, format!("{name}{}", pascal(field)), child)?;
        if key.ends_with('?') {
            fields.push_str("    #[serde(default, skip_serializing_if = \"Option::is_none\")]\n    #[serde(deserialize_with = \"optional\")]\n");
            ty = format!("Option<{ty}>");
        } else if child.as_str().is_some_and(|s| s.ends_with('?')) {
            fields.push_str("    #[serde(deserialize_with = \"required\")]\n");
        }
        if ty == "Value" {
            fields.push_str("    #[serde(serialize_with = \"bounded_json\")]\n");
        }
        fields.push_str(&format!("    pub {field}: {ty},\n"));
    }
    out.push_str(&format!("\n#[derive(Clone, PartialEq, Serialize, Deserialize)]\n#[serde(deny_unknown_fields)]\npub struct {name} {{"));
    if !fields.is_empty() {
        out.push('\n');
        out.push_str(&fields);
    }
    out.push_str(&format!("}}\nredact!({name});\n"));
    Ok(name)
}

pub(super) fn generate(ops: &Ops) -> Result<String> {
    let mut out = format!("// {}\nuse super::*;\n", super::HEADER);
    let mut names = BTreeSet::new();
    let mut methods: BTreeMap<_, String> = BTreeMap::new();
    for (op, spec) in ops {
        let method = op.replace('.', "_");
        let base = pascal(&method);
        let input = model(&mut out, &mut names, format!("{base}Input"), &spec["input"])?;
        let output = model(
            &mut out,
            &mut names,
            format!("{base}Output"),
            &spec["output"],
        )?;
        let group = methods.entry(scope(op)).or_default();
        if !group.is_empty() {
            group.push('\n');
        }
        let prefix = format!("    pub fn {method}(");
        let suffix = format!(") -> Result<{output}, Error> {{");
        let signature = format!("{prefix}&self, input: &{input}{suffix}");
        group.push_str(&format!("    /// `{op}`\n"));
        if signature.len() <= 100 {
            group.push_str(&signature);
        } else {
            group.push_str(&format!(
                "{prefix}\n        &self,\n        input: &{input},\n    {suffix}"
            ));
        }
        group.push_str(&format!("\n        self.0.call(\"{op}\", input)\n    }}\n"));
    }
    for (role, group) in methods {
        out.push_str(&format!("\nimpl {}Client {{\n{group}}}\n", pascal(role)));
    }
    Ok(out)
}
