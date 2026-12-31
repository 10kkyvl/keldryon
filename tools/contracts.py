"""Compare every successful live response, including nested objects, with its RPC schema."""

import json
from pathlib import Path


def load():
    schemas = {}
    for path in sorted((Path(__file__).resolve().parents[1] / "api").glob("*.json")):
        ops = json.loads(path.read_text())
        assert not schemas.keys() & ops.keys(), f"Duplicate operation in {path.name}"
        schemas.update(ops)
    return schemas


OPS = load()


def matches(value, shape):
    if isinstance(shape, dict):
        if not isinstance(value, dict):
            return False
        allowed = {s.removesuffix("?") for s in shape}
        return value.keys() <= allowed and all(
            matches(value[key], field) if key in value else s.endswith("?")
            for s, field in shape.items()
            for key in (s.removesuffix("?"),)
        )
    if isinstance(shape, list):
        return isinstance(value, list) and all(matches(x, shape[0]) for x in value)
    if value is None and shape.endswith("?"):
        return True
    return {
        "string": isinstance(value, str),
        "number": type(value) in (int, float) and abs(value) < 2**53,
        "boolean": isinstance(value, bool),
        "json": True,
    }[shape.removesuffix("?")]
