"""Protect installed v1 clients before regenerating either SDK."""

import argparse
from copy import deepcopy
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
SNAPSHOT = Path("fixtures/compat/v1")
# Deliberately independent of the generator and the mutable contracts.
PIN = {
    "index.ts": "7a292ac4b2052955977b45355cb934372b2d63c8955d00735b5c791354883909",
    "operations.ts": "cafe023da45fde05799b9bd3889a7e3637189a1d2238f458aba07042b90c3811",
    "package.json": "609158e6c5fbc237939fa3ddf7faab80ab690bdc0c8d584414a885130103c4e8",
    "room.json": "43e6f1f7a7c14ef63815f46574ac9ad02cc41fc347f7d7e608e8c9355885fa21",
    "rpc.json": "3bcb7ba7f4a82d59633e30bd3c930ec4a1d8f5b07bf24a626fb99cc1cd863395",
}


def read(path):
    if path.resolve() != path or not path.is_file():
        raise SystemExit(f"Expected local contract file {path.name}")
    return path.read_bytes()


def incompatible(path):
    raise SystemExit(f"v1 incompatible: {path}")


def accepts(sent, accepted, path):
    """Every value the sender can emit must pass a strict receiver."""
    if sent == accepted or accepted in ("json", "json?"):
        return
    if isinstance(sent, str) and accepted == sent + "?":
        return
    if isinstance(sent, list) and isinstance(accepted, list):
        return accepts(sent[0], accepted[0], path + "[]")
    if not isinstance(sent, dict) or not isinstance(accepted, dict):
        incompatible(path)
    for field, value in sent.items():
        name = field.removesuffix("?")
        key = name if name in accepted else name + "?"
        if key not in accepted:
            incompatible(f"{path}.{name}")
        accepts(value, accepted[key], f"{path}.{name}")
    for key in accepted:
        if not key.endswith("?") and key not in sent:
            incompatible(f"{path}.{key}")


def check_rpc(old, new):
    for op, spec in old.items():
        if op not in new:
            incompatible(op)
        accepts(spec["input"], new[op]["input"], op + ".input")
        accepts(new[op]["output"], spec["output"], op + ".output")


def check_guest(old, new, path="guest"):
    # Keep the original example sequence intact, including values and rejections.
    if type(old) is not type(new):
        incompatible(path)
    if isinstance(old, list):
        for i, step in enumerate(old):
            if i >= len(new):
                incompatible(f"{path}[{i}]")
            check_guest(step, new[i], f"{path}[{i}]")
    elif isinstance(old, dict):
        for key in sorted(old.keys() | new.keys()):
            if key not in old or key not in new:
                incompatible(f"{path}.{key}")
            check_guest(old[key], new[key], f"{path}.{key}")
    elif old != new:
        incompatible(path)


def verify(operations, unique):
    frozen = {}
    for name, digest in PIN.items():
        data = read(ROOT / SNAPSHOT / name)
        if sha256(data).hexdigest() != digest:
            raise SystemExit(f"Modified v1 baseline: {name}")
        frozen[name] = data
    check_rpc(json.loads(frozen["rpc.json"]), operations)

    try:
        current = json.loads(
            read(ROOT / "fixtures/v1/room.json"), object_pairs_hook=unique
        )
    except ValueError:
        raise SystemExit("Malformed guest contract") from None
    check_guest(json.loads(frozen["room.json"]), current)


def controls():
    old = json.loads(read(ROOT / SNAPSHOT / "rpc.json"))
    for path, mutate in [
        ("match.move", lambda api: api.pop("match.move")),
        (
            "match.move.input.take",
            lambda api: api["match.move"]["input"].update(take="string"),
        ),
        (
            "auth.me.input.device",
            lambda api: api["auth.me"]["input"].update(device="number"),
        ),
        (
            "auth.me.output.tag",
            lambda api: api["auth.me"]["output"].update({"tag?": "string"}),
        ),
        (
            "match.get.output.version",
            lambda api: api["match.get"]["output"].update(version="number?"),
        ),
        (
            "lobby.get.output.members[].present",
            lambda api: api["lobby.get"]["output"]["members"][0].pop("present"),
        ),
        (
            "wallet.history.input.limit",
            lambda api: api["wallet.history"]["input"].pop("limit?"),
        ),
    ]:
        api = deepcopy(old)
        mutate(api)
        expect_rejection(path, check_rpc, old, api)
    api = deepcopy(old)
    api["sample.read"] = {"input": {}, "output": {}}
    api["match.get"]["output"]["turn_id"] = "number"
    api["auth.me"]["input"]["device?"] = "number"
    check_rpc(old, api)
    room = json.loads(read(ROOT / SNAPSHOT / "room.json"))
    altered = deepcopy(room)
    altered[6]["expect"]["from"] = "1"
    expect_rejection("guest[6].expect.from", check_guest, room, altered)

    # Even synchronized output and a rewritten baseline must fail before writes.
    with tempfile.TemporaryDirectory() as folder:
        work = Path(folder)
        sources = [
            "tools/pack_godot.py",
            "LICENSE",
            "sdk/client.gd",
            "sdk/guest.gd",
            "sdk/arena.gd",
            "sdk/rotation.gd",
            "sdk/generate.py",
            "sdk/generate_unity.py",
            "sdk/godot.py",
            "sdk/roles.py",
            "sdk/gen_go.py",
            "sdk/gen_rust.py",
            "sdk/gen_lua.py",
            "tools/compat.py",
            "fixtures/v1/room.json",
            *(SNAPSHOT / name for name in PIN),
        ]
        for name in sources:
            (work / name).parent.mkdir(exist_ok=True, parents=True)
            (work / name).write_bytes(read(ROOT / name))
        (work / "api").mkdir()
        schema = work / "api/game.json"
        schema.write_text(json.dumps(old))
        generate = [sys.executable, "-B", "sdk/generate.py"]
        subprocess.run(generate, cwd=work, timeout=10, check=True)
        # One additive operation must reach every language through the same entry point.
        generated = [
            "operations.ts",
            "operations.gd",
            "unity/Runtime/Operations.cs",
            "go/operations.go",
            "rust/src/operations.rs",
            "lua/keldryon/operations.lua",
        ]
        schema.write_text(
            json.dumps(
                {
                    **old,
                    "example.inspect": {
                        "input": {"slot_id": "number", "names?": ["string"]},
                        "output": {"found": "boolean"},
                    },
                }
            )
        )
        drift = subprocess.run(
            [*generate, "--check"], cwd=work, capture_output=True, text=True, timeout=10
        )
        if drift.returncode != 1 or not all(name in drift.stderr for name in generated):
            raise SystemExit("New operation did not invalidate all six SDKs")
        subprocess.run(generate, cwd=work, timeout=10, check=True)
        if (
            b"example.inspect"
            not in (work / "addons/keldryon/operations.gd").read_bytes()
        ):
            raise SystemExit("Missing new operation in the installable Godot add-on")
        for name in generated:
            if b"example.inspect" not in (work / "sdk" / name).read_bytes():
                raise SystemExit(f"Missing new operation in {name}")
        schema.write_text(json.dumps(old))
        subprocess.run(generate, cwd=work, timeout=10, check=True)
        targets = [schema, work / "sdk/operations.ts", work / "sdk/operations.gd"]
        for path in targets:
            data = path.read_bytes()
            if data.count(b'"take": "number"') != 1:
                raise SystemExit("Expected one move argument in each contract")
            path.write_bytes(data.replace(b'"take": "number"', b'"take": "string"'))
        targets.extend(
            work / "sdk" / name
            for name in (
                "go/operations.go",
                "lua/keldryon/operations.lua",
                "rust/src/operations.rs",
                "unity/Runtime/Operations.cs",
            )
        )
        before = [path.read_bytes() for path in targets]
        for reason in (
            "v1 incompatible: match.move.input.take",
            "Modified v1 baseline: rpc.json",
        ):
            for check in ([], ["--check"]):
                result = subprocess.run(
                    [*generate, *check],
                    cwd=work,
                    capture_output=True,
                    timeout=10,
                )
                if (
                    result.returncode != 1
                    or result.stderr.strip() != reason.encode()
                    or [path.read_bytes() for path in targets] != before
                ):
                    raise SystemExit("Compatibility control failed")
            (work / SNAPSHOT / "rpc.json").write_text("{}")


def expect_rejection(path, check, old, new):
    try:
        check(old, new)
    except SystemExit as error:
        if str(error) == f"v1 incompatible: {path}":
            return
        raise
    raise SystemExit(f"Missed compatibility fault at {path}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--test", action="store_true")
    args = parser.parse_args()
    sys.path.insert(0, str(ROOT / "sdk"))
    from generate import contracts, unique

    verify(
        {op: spec for module in contracts().values() for op, spec in module.items()},
        unique,
    )
    if args.test:
        controls()
    print("Installed RPC and guest v1 contract checks passed")
