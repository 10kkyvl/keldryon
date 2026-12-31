"""Build a local release candidate with path remapping. Does not publish."""

import os
from pathlib import Path
import subprocess
import sys
from privacy import ROOT, scan

if os.environ.get("RUSTFLAGS") or os.environ.get("CARGO_ENCODED_RUSTFLAGS"):
    sys.exit("Review existing compiler flags before building a portable binary")
target = ROOT / "target"
roots = [
    (Path.home(), "home"),
    (Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo")).resolve(), "cargo"),
    (ROOT, "project"),
]
flags = ["--remap-path-prefix=" + str(src) + "=" + dest for src, dest in roots]
env = dict(
    os.environ, CARGO_ENCODED_RUSTFLAGS="\x1f".join(flags), CARGO_TARGET_DIR=str(target)
)
subprocess.run(
    ["cargo", "build", "--jobs", "2", "--release", "--locked"],
    env=env,
    check=True,
    timeout=600,
)
binary = target / "release" / "keldryon"
findings = list(scan("release/keldryon", binary.read_bytes()))
if findings:
    for entry in findings:
        print(*entry, sep=":")
    sys.exit(1)
subprocess.run([binary, "demo"], check=True, timeout=10)
print("Release path scan OK")
