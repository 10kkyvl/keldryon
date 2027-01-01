"""Build and exercise the Lua 5.4 source rock included in a GitHub release."""

from io import BytesIO
import os
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

if __package__:
    from .privacy import ROOT, scan
else:
    from privacy import ROOT, scan

REPO = "https://github.com/10kkyvl/keldryon"
MODULES = (
    "keldryon",
    "keldryon.arena",
    "keldryon.codec",
    "keldryon.guest",
    "keldryon.operations",
    "keldryon.websocket",
    "keldryon.wire",
)


def rock_version(version: str) -> str:
    if not re.fullmatch(
        r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)*)?", version
    ):
        raise ValueError("invalid Lua SDK version")
    # LuaRocks reserves the hyphen for its package revision.
    return version.replace("-", ".") + "-1"


def filename(version: str) -> str:
    return f"keldryon-{rock_version(version)}.src.rock"


def _read(name: str) -> bytes:
    path = ROOT / name
    if path.resolve() != path or not path.is_file():
        raise SystemExit(f"Missing or unsafe Lua source file: {name}")
    data = path.read_bytes()
    if any(scan(name, data)):
        raise SystemExit(f"Privacy check failed for {name}")
    return data


def _write(archive: ZipFile, name: str, data: bytes) -> None:
    entry = ZipInfo(name)  # Fixed timestamp, independent of checkout mtimes.
    entry.create_system = 3
    entry.external_attr = 0o100644 << 16
    archive.writestr(entry, data, compress_type=ZIP_DEFLATED)


def build(out: Path, version: str) -> Path:
    target = out / filename(version)
    directory = f"keldryon-{version}"
    source = BytesIO()
    modules = []
    with ZipFile(source, "w") as files:
        _write(files, f"{directory}/LICENSE", _read("LICENSE"))
        for name in MODULES:
            path = "sdk/lua/" + name.replace(".", "/") + ".lua"
            _write(files, f"{directory}/{path}", _read(path))
            modules.append(f'        ["{name}"] = "{path}",')

    module_map = "\n".join(modules)
    rockspec = f'''package = "keldryon"
version = "{rock_version(version)}"
source = {{
    url = "{REPO}/archive/refs/tags/v{version}.zip",
    dir = "{directory}",
}}
description = {{
    summary = "Keldryon client for HTTPS and local game servers",
    homepage = "{REPO}",
    license = "Apache-2.0",
}}
dependencies = {{ "lua >= 5.4, < 5.5", "luasocket", "dkjson", "luaossl", "luasec >= 1.2" }}
build = {{
    type = "builtin",
    modules = {{
{module_map}
    }},
}}
'''
    with ZipFile(target, "x") as rock:
        _write(rock, f"keldryon-{rock_version(version)}.rockspec", rockspec.encode())
        _write(rock, f"v{version}.zip", source.getvalue())
    return target


def test(archive: Path, edge=False) -> None:
    import alpha
    import arena_clients

    interpreter = shutil.which("lua5.4") or shutil.which("lua")
    if not interpreter:
        raise RuntimeError("Lua 5.4 is required to test the source rock")
    # Resolve CI's lua symlink so LuaRocks looks next to the real interpreter for headers.
    lua_dir = Path(interpreter).resolve().parents[1]
    env = {k: v for k, v in os.environ.items() if not k.startswith("LUA_INIT")}
    with tempfile.TemporaryDirectory() as tmp:
        shutil.copyfile(archive, Path(tmp) / archive.name)
        # CI provides the native dependencies via apt, outside the rock manifest.
        subprocess.run(
            [
                "luarocks",
                "--lua-version=5.4",
                f"--lua-dir={lua_dir}",
                "--tree=tree",
                "install",
                "--deps-mode=none",
                archive.name,
            ],
            cwd=tmp,
            env=env,
            timeout=60,
            check=True,
        )
        # Resolve third-party modules first, then exclude all other SDK copies.
        setup = """
assert(_VERSION == "Lua 5.4")
for _, name in ipairs({"socket", "mime", "dkjson", "openssl.rand", "openssl.digest", "openssl.x509", "ssl"}) do
    require(name)
end
package.path = "tree/share/lua/5.4/?.lua"
package.cpath = ""
"""
        subprocess.run(
            [interpreter, "-e", setup, "-"],
            input=(ROOT / "sdk/lua/test.lua").read_bytes(),
            cwd=tmp,
            env=env,
            timeout=30,
            check=True,
        )
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            result = subprocess.run(
                [interpreter, "-e", setup, "-"],
                input=(ROOT / "sdk/lua/examples/resume.lua").read_bytes(),
                cwd=tmp,
                env=dict(env, PORT=str(port)),
                capture_output=True,
                check=True,
                timeout=30,
            )
            if result.stdout.splitlines() != [b"resume=ok"]:
                raise SystemExit("Installed Lua room recovery failed")

        shutil.copyfile(ROOT / "sdk/lua/examples/arena.lua", Path(tmp) / "arena.lua")
        arena_clients.installed(
            {"lua": (Path(tmp), [interpreter, "-e", setup, "arena.lua"])}
        )

        if edge:
            from edge import installed

            shutil.copyfile(ROOT / "sdk/lua/examples/edge.lua", Path(tmp) / "edge.lua")
            installed({"lua": (Path(tmp), [interpreter, "-e", setup, "edge.lua"])})
