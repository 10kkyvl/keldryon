//! Generate typed SDK examples with the same model names as the public clients.
use super::{
    go,
    schema::{self, pascal, plain, scope},
};
use anyhow::{Context, Result, ensure};
use serde_json::{Map, Value, json};
use std::io::{self, Read};

#[derive(Clone, Copy, PartialEq)]
enum Language {
    Go,
    Rust,
}

impl Language {
    fn symbol(self, name: &str) -> String {
        match self {
            Self::Go => go::pascal(name),
            Self::Rust => pascal(name),
        }
    }
    fn literal(self, value: &Value, shape: &Value, name: &str, depth: usize) -> Result<String> {
        let child = |v, k, n: &str| self.literal(v, k, n, depth + 1);
        let is_go = self == Self::Go;
        let result = match shape {
            Value::Object(fields) => {
                let mut entries = Vec::new();
                for (raw, kind) in fields {
                    let key = plain(raw);
                    let argument = if let Some(arg) = value.get(key) {
                        let nested = format!("{name}{}", self.symbol(key));
                        let expr = child(arg, kind, &nested)?;
                        if raw.ends_with('?') {
                            match self {
                                Self::Go if kind == "number" => {
                                    format!("keldryon.Ptr[float64]({expr})")
                                }
                                Self::Go => format!("keldryon.Ptr({expr})"),
                                Self::Rust => format!("Some({expr})"),
                            }
                        } else {
                            expr
                        }
                    } else {
                        ensure!(raw.ends_with('?'), "Missing {name}.{key}");
                        if is_go {
                            continue;
                        }
                        "None".to_owned()
                    };
                    let field = if is_go {
                        go::pascal(key)
                    } else {
                        key.to_owned()
                    };
                    entries.push(format!("{field}: {argument}"));
                }
                let prefix = if is_go {
                    format!("keldryon.{name}")
                } else {
                    format!("{name} ")
                };
                group(&prefix, entries, depth)
            }
            Value::Array(items) => {
                let values = value.as_array().context("Expected example array")?;
                let item = &items[0];
                let entries = values
                    .iter()
                    .map(|v| child(v, item, name))
                    .collect::<Result<_>>()?;
                let prefix = if is_go {
                    let ty = if item.is_object() {
                        format!("keldryon.{name}")
                    } else {
                        let kind = item.as_str().context("Expected scalar or object item")?;
                        ensure!(!kind.ends_with('?'), "Expected required array item");
                        go::scalar(kind).to_owned()
                    };
                    format!("[]{ty}")
                } else {
                    "vec!".into()
                };
                group(&prefix, entries, depth)
            }
            Value::String(ty) if ty.ends_with('?') => {
                if value.is_null() {
                    return Ok(if is_go { "nil" } else { "None" }.to_owned());
                }
                let base = plain(ty);
                let inner = child(value, &Value::from(base), name)?;
                match self {
                    Self::Go => format!("keldryon.Ptr[{}]({inner})", go::scalar(base)),
                    Self::Rust => format!("Some({inner})"),
                }
            }
            Value::String(ty) if ty == "json" => {
                let encoded = serde_json::to_string(value)?;
                match self {
                    Self::Go => format!("keldryon.JSON({})", serde_json::to_string(&encoded)?),
                    Self::Rust => format!("json!({encoded})"),
                }
            }
            Value::String(ty) if ty == "string" => {
                let term = if value.is_object() {
                    value["variable"]
                        .as_str()
                        .context("Expected variable name")?
                        .to_owned()
                } else {
                    serde_json::to_string(value)?
                };
                if is_go { term } else { term + ".to_owned()" }
            }
            _ => serde_json::to_string(value)?,
        };
        Ok(result)
    }
}

fn group(prefix: &str, entries: Vec<String>, depth: usize) -> String {
    let indent = "    ".repeat(depth);
    let (left, right) = if prefix == "vec!" {
        ('[', ']')
    } else {
        ('{', '}')
    };
    let inline = entries.join(", ");
    if indent.len() + prefix.len() + inline.chars().count() < 57 {
        let space = if inline.is_empty() { "" } else { " " };
        return format!("{prefix}{left}{space}{inline}{space}{right}");
    }
    let rows: String = entries
        .iter()
        .map(|item| format!("{indent}    {item},\n"))
        .collect();
    format!("{prefix}{left}\n{rows}{indent}{right}")
}

fn symbols(op: &str, sample: &Value) -> Result<Value> {
    ensure!(schema::operation(op), "Invalid operation name");
    let shape = &sample["input"];
    let values = &sample["values"];
    ensure!(
        shape.is_object() && values.is_object(),
        "Missing sample input"
    );
    schema::validate(shape)?;
    let role = scope(op);
    let client = if role == "public" { "access" } else { role };
    let method = op.replace('.', "_");
    let go = go::pascal(op);
    let go_input = Language::Go.literal(values, shape, &format!("{go}Input"), 0)?;
    let rust_input = Language::Rust.literal(values, shape, &format!("{}Input", pascal(op)), 0)?;
    Ok(json!({
        "role":role,"client":client,
        "go":format!("result, err := {client}.{go}(ctx, {go_input})\nif err != nil {{\n    return err\n}}\n_ = result"),
        "rust":format!("let result = {client}.{method}(&{rust_input})?;"),
    }))
}

pub fn samples() -> Result<()> {
    let mut input = Vec::new();
    io::stdin().lock().read_to_end(&mut input)?;
    let requests = schema::parse(&input)?;
    let mut result = Map::new();
    for (op, sample) in requests.as_object().context("Expected RPC examples")? {
        result.insert(op.clone(), symbols(op, sample)?);
    }
    serde_json::to_writer(io::stdout().lock(), &result)?;
    Ok(())
}
