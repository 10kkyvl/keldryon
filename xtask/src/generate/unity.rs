//! Unity exposes public and player RPCs. Preserve schema order for positional
//! constructor arguments and keep nullable values distinct from omitted fields.
use super::schema::{Ops, capitalize, pascal, plain, scope};
use anyhow::{Result, ensure};
use serde_json::Value;
use std::collections::BTreeSet;

fn encode(shape: &Value, arg: &str, level: usize) -> String {
    match shape {
        Value::Array(items) => {
            let item = format!("x{level}");
            let expr = encode(&items[0], &item, level + 1);
            format!("Wire.WriteArray({arg}, {item} => {expr})")
        }
        Value::Object(_) => format!("Wire.Required({arg}).Write()"),
        Value::String(kind) if kind.ends_with('?') => {
            format!("{arg} == null ? JValue.CreateNull() : new JValue({arg})")
        }
        Value::String(kind) if matches!(kind.as_str(), "string" | "json") => {
            format!("Wire.Required({arg})")
        }
        _ => arg.to_owned(),
    }
}

fn decode(shape: &Value, name: &str, source: &str, level: usize) -> String {
    match shape {
        Value::Array(items) => {
            let item = format!("x{level}");
            let expr = decode(&items[0], &format!("{name}Item"), &item, level + 1);
            format!("Wire.ReadArray({source}, {item} => {expr})")
        }
        Value::Object(_) => format!("new {name}({source})"),
        Value::String(kind) => {
            let prefix = if kind.ends_with('?') { "Nullable" } else { "" };
            format!("Wire.{prefix}{}({source})", pascal(kind))
        }
        _ => unreachable!("validated schema"),
    }
}

fn required_type(kind: &str) -> &'static str {
    match plain(kind) {
        "string" => "string",
        "boolean" => "bool",
        "number" => "long",
        "json" => "JToken",
        _ => unreachable!("validated scalar"),
    }
}

fn model(
    out: &mut String,
    names: &mut BTreeSet<String>,
    name: String,
    shape: &Value,
    request: bool,
) -> Result<String> {
    let members = match shape {
        Value::String(kind) => {
            let ty = required_type(kind);
            let suffix = if kind.ends_with('?') && matches!(ty, "long" | "bool") {
                "?"
            } else {
                ""
            };
            return Ok(format!("{ty}{suffix}"));
        }
        Value::Array(items) => {
            return Ok(format!(
                "{}[]",
                model(out, names, format!("{name}Item"), &items[0], request)?
            ));
        }
        Value::Object(fields) => fields,
        _ => unreachable!("validated schema"),
    };
    ensure!(names.insert(name.clone()), "Duplicate Unity model {name}");
    let mut fields = BTreeSet::new();
    let mut properties = String::new();
    let mut args = Vec::new();
    let mut ctor = String::new();
    let mut wire = String::new();
    for (key, child) in members {
        let field = pascal(key);
        ensure!(
            fields.insert(field.clone()),
            "Duplicate Unity field {name}.{field}"
        );
        let nested = format!("{name}{field}");
        let mut ty = model(out, names, nested.clone(), child, request)?;
        let optional = key.ends_with('?');
        ensure!(
            !optional || (request && !child.as_str().is_some_and(|s| s.ends_with('?'))),
            "Unsupported omission semantics for {name}.{field}"
        );
        if optional && matches!(ty.as_str(), "long" | "bool") {
            ty.push('?');
        }
        properties.push_str(&format!("        public {ty} {field} {{ get; }}\n"));
        if request {
            let mut arg = field.clone();
            arg[..1].make_ascii_lowercase();
            let default = if optional { " = null" } else { "" };
            args.push(format!("{ty} @{arg}{default}"));
            ctor.push_str(&format!("            {field} = @{arg};\n"));
            let mut value = field.clone();
            wire.push_str("            ");
            if optional {
                wire.push_str(&format!("if ({field} != null) "));
                if ty.ends_with('?') {
                    value.push_str(".Value");
                }
            }
            wire.push_str(&format!(
                "obj[\"{}\"] = {};\n",
                plain(key),
                encode(child, &value, 0)
            ));
        } else {
            let expr = decode(child, &nested, &format!("obj[\"{key}\"]"), 0);
            wire.push_str(&format!("            {field} = {expr};\n"));
        }
    }
    out.push_str(&format!(
        "\n    public sealed class {name}\n    {{\n{properties}"
    ));
    if request {
        args.sort_by_key(|s| s.ends_with(" = null"));
        let args = args.join(", ");
        out.push_str(&format!(
            r#"        public {name}({args})
        {{
{ctor}        }}
        internal JObject Write()
        {{
            var obj = new JObject();
{wire}            return obj;
"#
        ));
    } else {
        let count = fields.len();
        out.push_str(&format!("        internal {name}(JToken token)\n        {{\n            var obj = Wire.Object(token, {count});\n{wire}"));
    }
    out.push_str("        }\n    }\n");
    Ok(name)
}

pub(super) fn generate(ops: &Ops) -> Result<String> {
    let mut out = format!(
        "// {}\nusing System.Threading;\nusing System.Threading.Tasks;\nusing Newtonsoft.Json.Linq;\n\nnamespace Keldryon\n{{\n",
        super::HEADER
    );
    let mut names = BTreeSet::new();
    let mut public = String::new();
    let mut player = String::new();
    for (op, spec) in ops {
        let calls = match scope(op) {
            "public" => &mut public,
            "player" => &mut player,
            _ => continue,
        };
        let name = pascal(op);
        let input = model(
            &mut out,
            &mut names,
            format!("{name}Input"),
            &spec["input"],
            true,
        )?;
        let output = model(
            &mut out,
            &mut names,
            format!("{name}Output"),
            &spec["output"],
            false,
        )?;
        calls.push_str(&format!(r#"        public Task<{output}> {name}Async({input} input, CancellationToken cancellation)
            => rpc.Post("{op}", input.Write(), token => new {output}(token), cancellation);
"#));
    }
    for (role, calls) in [("public", public), ("player", player)] {
        out.push_str(&format!(
            "\n    public sealed partial class {}Client\n    {{\n{calls}    }}\n",
            capitalize(role)
        ));
    }
    out.push_str("}\n");
    Ok(out)
}
