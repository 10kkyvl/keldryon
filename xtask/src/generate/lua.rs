use super::schema::{Ops, capitalize, plain, scope, sorted};
use serde_json::Value;
use std::collections::BTreeMap;

fn schema(shape: &Value) -> String {
    match shape {
        Value::String(kind) => format!("\"{kind}\""),
        Value::Array(items) => format!("{{{}}}", schema(&items[0])),
        _ => {
            let fields = sorted(shape)
                .into_iter()
                .map(|(k, v)| format!("[\"{k}\"] = {}", schema(v)))
                .collect::<Vec<_>>();
            format!("{{{}}}", fields.join(", "))
        }
    }
}

fn annotation(out: &mut String, name: String, shape: &Value) -> String {
    match shape {
        Value::String(kind) if plain(kind) == "json" => "Keldryon.Json".into(),
        Value::String(kind) if kind.ends_with('?') => format!("{}|Keldryon.Null", plain(kind)),
        Value::String(kind) => kind.to_owned(),
        Value::Array(items) => format!(
            "table<integer, {}>",
            annotation(out, format!("{name}.Item"), &items[0])
        ),
        _ => {
            let mut fields = String::new();
            for (key, child) in sorted(shape) {
                let ty = annotation(out, format!("{name}.{}", plain(key)), child);
                fields.push_str(&format!("---@field {key} {ty}\n"));
            }
            out.push_str(&format!("---@class (exact) {name}\n{fields}\n"));
            name
        }
    }
}

pub(super) fn generate(ops: &Ops) -> String {
    let mut out = format!("-- {}\n\n", super::HEADER);
    let mut groups: BTreeMap<_, String> = BTreeMap::new();
    let mut specs = String::new();
    for (op, spec) in ops {
        let method = op.replace('.', "_");
        let role = scope(op);
        let client = format!("Keldryon.{}", capitalize(role));
        let input = annotation(&mut out, format!("Keldryon.{method}.Input"), &spec["input"]);
        let output = annotation(
            &mut out,
            format!("Keldryon.{method}.Output"),
            &spec["output"],
        );
        groups.entry(client.clone()).or_default().push_str(&format!(
            "---@field {method} fun(self: {client}, input: {input}): {output}?, Keldryon.Error?\n"
        ));
        specs.push_str(&format!(
            "    [\"{op}\"] = {{role = \"{role}\", input = {}, output = {}}},\n",
            schema(&spec["input"]),
            schema(&spec["output"])
        ));
    }
    for (client, fields) in groups {
        out.push_str(&format!("---@class {client}: Keldryon.Client\n{fields}\n"));
    }
    out.push_str(&format!("return {{\n{specs}}}\n"));
    out
}
