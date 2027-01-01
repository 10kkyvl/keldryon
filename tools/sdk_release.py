"""Build a release in a fresh directory. This command never publishes."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
from zipfile import ZipFile

import pack_godot
import pack_lua
import pack_modules
import pack_typescript
import pack_unity
from privacy import ROOT, scan

REPO = "10kkyvl/keldryon"
CHECKSUMS = "SHA256SUMS"


def project_tag() -> str:
    package = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]
    version = package["version"]
    number = r"(?:0|[1-9][0-9]*)"
    if not re.fullmatch(
        rf"[01]\.{number}\.{number}(?:-(?:alpha|beta|rc)(?:\.{number})?)?", version
    ):
        raise ValueError(
            "Expected 0.x.y or 1.x.y with optional alpha, beta or rc suffix. Go v2 requires a new module path."
        )
    rust = tomllib.loads((ROOT / "sdk/rust/Cargo.toml").read_text())["package"]
    if (rust["name"], rust["version"]) != ("keldryon-sdk", version):
        raise ValueError("Rust SDK and server versions differ")
    if (ROOT / "sdk/go/go.mod").read_text().splitlines()[
        0
    ] != f"module {pack_modules.MODULE}":
        raise ValueError("Go module path differs from its release tag prefix")
    return "v" + version


def names(tag: str) -> list[str]:
    return [
        "keldryon-sdk.tgz",
        pack_lua.filename(tag[1:]),
        "keldryon-godot.zip",
        "keldryon-go.zip",
        "keldryon-rust.zip",
        pack_unity.NAME,
        "docs-en.md",
        "docs-ru.md",
        "skills-en.zip",
        "skills-ru.zip",
    ]


def checksums(out: Path, tag: str) -> bytes:
    lines = []
    for name in sorted(names(tag)):
        path = out / name
        if (
            path.is_symlink()
            or not path.is_file()
            or not 0 < path.stat().st_size <= 10_000_000
        ):
            raise ValueError(f"Missing or unsafe release asset {name}")
        lines.append(f"{hashlib.sha256(path.read_bytes()).hexdigest()}  {name}\n")
    return "".join(lines).encode()


def guides(out: Path, tag: str) -> None:
    # Identical inputs and rendering to Pages, including search text and versioned skills.
    subprocess.run(["node", "prepare.mjs"], cwd=ROOT / "site", check=True, timeout=120)
    for locale, prefix, skill in [("en", "", "SKILL.md"), ("ru", "ru", "SKILL.ru.md")]:
        folder = ROOT / "site/generated" / prefix
        doc = (folder / "llms-full.txt").read_text()
        if not doc.startswith("# Keldryon " + tag + "\n") or any(
            scan("docs.md", doc.encode())
        ):
            raise ValueError("Mismatched or unsafe release guide")
        files = {
            p.parent.name + "/SKILL.md": p for p in (ROOT / "skills").glob("*/" + skill)
        }
        files["LICENSE"] = ROOT / "LICENSE"
        with ZipFile(folder / "skills.zip") as bundle:
            if sorted(files) != sorted(bundle.namelist()):
                raise ValueError("Unexpected skill archive members")
            for path, src in files.items():
                data = bundle.read(path)
                if data != src.read_text().replace("vX.Y.Z", tag).encode() or any(
                    scan(path, data)
                ):
                    raise ValueError(f"Skill mismatch in {path}")
            for skill_id in ("keldryon-sdk", "keldryon-unity"):
                content = bundle.read(skill_id + "/SKILL.md").decode()
                if any(
                    s not in content
                    for s in (tag, pack_unity.NAME, "dev.keldryon.client", CHECKSUMS)
                ):
                    raise ValueError(
                        f"Incomplete Unity instructions in {locale}/{skill_id}"
                    )
        for phrase in [
            tag,
            "keldryon-sdk.tgz",
            "keldryon-godot.zip",
            "sdk/go@" + tag,
            "--tag " + tag,
            pack_lua.filename(tag[1:]),
            pack_unity.NAME,
            "dev.keldryon.client",
            CHECKSUMS,
        ]:
            if phrase not in doc or "vX.Y.Z" in doc:
                raise ValueError(f"Missing installation details for {locale}: {phrase}")
        shutil.copyfile(folder / "skills.zip", out / f"skills-{locale}.zip")
        (out / f"docs-{locale}.md").write_text(doc)


def build(out: Path, tag: str, engine: str, *, edge=False) -> None:
    if tag != project_tag():
        raise ValueError("Release tag must be " + project_tag())
    if out.exists() or out.is_symlink():
        raise ValueError("Use a new release directory")
    subprocess.run(
        [sys.executable, "-B", ROOT / "sdk/generate.py", "--check"],
        check=True,
        timeout=60,
    )
    out.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=out.parent) as tmp:
        stage = Path(tmp) / "release"
        stage.mkdir()
        guides(stage, tag)
        ts = pack_typescript.build(stage, tag[1:])
        lua = pack_lua.build(stage, tag[1:])
        addon = pack_godot.build(stage, tag[1:])
        unity = pack_unity.build(stage, tag[1:])
        for lang in pack_modules.FILES:
            pack_modules.build(stage, lang)
        if sorted(f.name for f in stage.iterdir()) != sorted(names(tag)):
            raise ValueError("Unexpected SDK assets")
        expected = checksums(stage, tag)
        pack_unity.test(unity, tag[1:], engine)
        pack_typescript.test(ts, edge=edge)
        pack_lua.test(lua, edge=edge)
        pack_godot.test(addon, engine, edge=edge)
        pack_modules.test(stage, tag, edge=edge)
        if checksums(stage, tag) != expected:
            raise ValueError("An installation modified a release file")
        (stage / CHECKSUMS).write_bytes(expected)
        stage.rename(out)
    print(f"Ready locally: {tag}, six SDKs, EN/RU guides and skills, {CHECKSUMS}")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--out", required=True, type=Path)
    cli.add_argument("--tag", default=project_tag())
    cli.add_argument("--engine", default="godot")
    cli.add_argument(
        "--edge",
        action="store_true",
        help="also run the five network clients via a Docker TLS proxy",
    )
    args = cli.parse_args()
    if not __debug__:
        sys.exit("Run without Python optimization")
    build(args.out.resolve(), args.tag, args.engine, edge=args.edge)
