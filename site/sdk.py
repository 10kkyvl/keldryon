"""Use the SDK generators' own identifiers for typed reference calls."""

import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "sdk"))
import gen_go
import gen_rust
from roles import scope


def literal(value, shape, name, go, depth=0):
    indent = "    " * depth
    pascal = gen_go.pascal if go else gen_rust.pascal

    def child(arg, kind, model=name):
        return literal(arg, kind, model, go, depth + 1)

    def group(prefix, entries, delimiters="{}"):
        start, end = delimiters
        inline = ", ".join(entries)
        if len(indent + prefix + inline) < 57:
            return prefix + start + (f" {inline} " if inline else "") + end
        rows = "".join(f"{indent}    {entry},\n" for entry in entries)
        return f"{prefix}{start}\n{rows}{indent}{end}"

    if isinstance(shape, dict):
        fields = []
        for raw, kind in shape.items():
            key = raw.removesuffix("?")
            if key not in value:
                if not raw.endswith("?"):
                    raise ValueError(f"Missing {name}.{key}")
                if go:
                    continue
                arg = "None"
            else:
                arg = child(value[key], kind, name + pascal(key))
                if raw.endswith("?"):
                    if go and kind == "number":
                        arg = f"keldryon.Ptr[float64]({arg})"
                    else:
                        arg = f"keldryon.Ptr({arg})" if go else f"Some({arg})"
            fields.append(f"{pascal(key) if go else key}: {arg}")
        return group(("keldryon." if go else "") + name + ("" if go else " "), fields)
    if isinstance(shape, list):
        item = shape[0]
        if go:
            ty = "keldryon." + name if isinstance(item, dict) else gen_go.SCALARS[item]
            return group("[]" + ty, [child(v, item) for v in value])
        return group("vec!", [child(v, item) for v in value], "[]")
    encoded = json.dumps(value, ensure_ascii=False, separators=(",", ":"))
    if shape == "json":
        return (
            "keldryon.JSON(" + json.dumps(encoded) + ")" if go else f"json!({encoded})"
        )
    if shape.endswith("?"):
        if value is None:
            return "nil" if go else "None"
        item = shape[:-1]
        inner = child(value, item)
        return (
            f"keldryon.Ptr[{gen_go.SCALARS[item]}]({inner})" if go else f"Some({inner})"
        )
    if shape == "string":
        term = value["variable"] if isinstance(value, dict) else encoded
        return term if go else term + ".to_owned()"
    return encoded


def symbols(op, sample):
    method = op.replace(".", "_")
    role = scope(op)
    client = "access" if role == "public" else role
    go = gen_go.pascal(op)
    rust = gen_rust.pascal(method)

    def args(name, go):
        return literal(sample["values"], sample["input"], name + "Input", go)

    return {
        "role": role,
        "client": client,
        "go": f"result, err := {client}.{go}(ctx, {args(go, True)})\nif err != nil {{\n    return err\n}}\n_ = result",
        "rust": f"let result = {client}.{method}(&{args(rust, False)})?;",
    }


if __name__ == "__main__":
    json.dump(
        {op: symbols(op, data) for op, data in json.load(sys.stdin).items()}, sys.stdout
    )
