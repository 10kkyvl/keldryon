"""One local and CI entry point. Run from the project root."""

import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tomllib


def run(*args):
    print("+", *args, flush=True)
    subprocess.run(args, check=True, timeout=420)


if not __debug__:
    sys.exit("Run without Python optimization")
run("python3", "tools/privacy.py", "--test")
run("python3", "-B", "tools/test_provenance.py")
run("python3", "-B", "tools/provenance.py")
run("python3", "tools/docs.py")
run("python3", "-B", "tools/compat.py", "--test")
run("python3", "sdk/generate.py", "--check")
if Path(".agents/review").is_dir() or any(Path(".codex/agents").glob("kel_*.toml")):
    run("python3", "-B", ".agents/review/sync.py", "--check")
    run("python3", "-B", ".agents/review/test_sync.py")
run("python3", "-B", "tools/probe.py")
run("cargo", "fmt", "--all", "--", "--check")
run(
    "cargo",
    "clippy",
    "--workspace",
    "--all-targets",
    "--locked",
    "--",
    "-D",
    "warnings",
)
run("cargo", "test", "--workspace", "--locked")
run("cargo", "build", "--workspace", "--locked")
run("cargo", "doc", "--workspace", "--no-deps", "--locked")
run("python3", "tools/startup.py")
run("cargo", "run", "--locked", "--", "demo")
run("cargo", "package", "--locked", "--allow-dirty", "--no-verify", "--offline")
target = Path(os.environ.get("CARGO_TARGET_DIR", "target"))
pkg = tomllib.loads(Path("Cargo.toml").read_text())["package"]
base = pkg["name"] + "-" + pkg["version"]
archive = target / "package" / (base + ".crate")
expected = {
    p.as_posix()
    for pattern in pkg["include"]
    for p in Path(".").glob(pattern.removeprefix("/"))
    if p.is_file()
}
expected.add("Cargo.toml.orig")
with tarfile.open(archive) as f:
    contents = {Path(name).relative_to(base).as_posix() for name in f.getnames()}
    if contents - expected - {".cargo_vcs_info.json"} or expected - contents:
        sys.exit("Review unexpected package manifest")
run("python3", "tools/privacy.py", "--package", str(archive))
print("Checks passed")
