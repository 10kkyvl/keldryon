"""Build the native HTTPS examples before starting the short owner leases."""

import json
from pathlib import Path
import subprocess

SDK = Path(__file__).resolve().parents[1] / "sdk"


def native_clients(work: Path) -> dict[str, tuple[Path, list]]:
    go = work.resolve() / "go-edge"
    subprocess.run(
        ["go", "build", "-o", go, "./examples/edge"],
        cwd=SDK / "go",
        check=True,
        timeout=180,
    )
    rust = SDK / "rust"
    subprocess.run(
        ["cargo", "build", "--locked", "--example", "edge"],
        cwd=rust,
        check=True,
        timeout=240,
    )
    meta = subprocess.check_output(
        ["cargo", "metadata", "--format-version=1", "--no-deps", "--locked"],
        cwd=rust,
        timeout=20,
    )
    target = Path(json.loads(meta)["target_directory"])
    return {
        "go": (work, [go]),
        "rust": (work, [target / "debug/examples/edge"]),
        "lua": (SDK / "lua", ["lua", "examples/edge.lua"]),
    }
