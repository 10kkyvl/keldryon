"""Build and exercise the offline Node SDK distributed on GitHub Releases."""

import json
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile

if __package__:
    from .privacy import ROOT, scan
else:
    from privacy import ROOT, scan

SDK = ROOT / "sdk"
MODULES = (
    "index",
    "arena",
    "guest",
    "inbox",
    "operations",
    "rotation",
    "routing",
    "slots",
)


def npm(cwd: Path, *args: str) -> None:
    subprocess.run(
        [
            "npm",
            *args,
            "--offline",
            "--ignore-scripts",
            "--no-audit",
            "--no-fund",
            "--no-update-notifier",
            "--loglevel=error",
            "--cache",
            str(cwd.parent / "cache"),
            "--userconfig",
            str(cwd.parent / "empty.npmrc"),
        ],
        cwd=cwd,
        check=True,
        timeout=60,
        stdout=subprocess.DEVNULL,
    )


def build(out: Path, version: str) -> Path:
    if not re.fullmatch(
        r"[0-9]+\.[0-9]+\.[0-9]+(?:-[A-Za-z0-9]+(?:\.[A-Za-z0-9]+)*)?", version
    ):
        raise ValueError("Invalid TypeScript SDK version")
    exports = {
        "." if name == "index" else f"./{name}": {
            "types": f"./{name}.d.ts",
            "import": f"./{name}.js",
        }
        for name in MODULES
    }
    package = {
        "name": "@keldryon/sdk",
        "version": version,
        "private": True,
        "license": "Apache-2.0",
        "type": "module",
        "engines": {"node": "26.x"},
        "types": "./index.d.ts",
        "exports": exports,
    }
    with tempfile.TemporaryDirectory() as tmp:
        compiled = Path(tmp) / "compiled"
        stage = Path(tmp) / "package"
        stage.mkdir()
        subprocess.run(
            [
                "tsc",
                "--project",
                "tsconfig.json",
                "--outDir",
                str(compiled),
                "--noEmit",
                "false",
                "--declaration",
                "--newLine",
                "lf",
                "--rewriteRelativeImportExtensions",
            ],
            cwd=SDK,
            check=True,
            timeout=60,
        )
        files = {
            "package.json": json.dumps(package, indent=2) + "\n",
            "LICENSE": (ROOT / "LICENSE").read_text(encoding="utf-8"),
            "README.md": (SDK / "README.md").read_text(encoding="utf-8"),
            "upgrade.mjs": (SDK / "upgrade.mjs").read_text(encoding="utf-8"),
        }
        for name in MODULES:
            files[f"{name}.js"] = (compiled / f"{name}.js").read_text(encoding="utf-8")
            # tsc rewrites runtime imports but preserves .ts paths in declarations.
            declaration = (compiled / f"{name}.d.ts").read_text(encoding="utf-8")
            files[f"{name}.d.ts"] = re.sub(
                r'(from "\./\w+)\.ts"', r'\1.js"', declaration
            )
        for name, contents in files.items():
            (stage / name).write_bytes(contents.encode("utf-8"))
        npm(stage, "pack")
        (packed,) = stage.glob("*.tgz")
        with tarfile.open(packed, "r:gz") as archive:
            if sorted(archive.getnames()) != sorted(
                f"package/{name}" for name in files
            ):
                raise ValueError("Unexpected TypeScript package contents")
            for member in archive:
                if not member.isfile() or any(
                    scan(member.name, archive.extractfile(member).read())
                ):
                    raise ValueError("Unsafe TypeScript package entry")
        result = out / "keldryon-sdk.tgz"
        shutil.copyfile(packed, result)
        return result


def test(archive: Path, edge=False) -> None:
    with tempfile.TemporaryDirectory(prefix="keldryon sdk ") as tmp:
        project = Path(tmp) / "consumer"
        project.mkdir()
        (project / "package.json").write_text('{"private":true,"type":"module"}\n')
        npm(project, "install", "--no-save", str(archive.resolve()))
        # Replay the SDK's positive and negative type checks through package exports.
        checks = (SDK / "types.test.ts").read_text(encoding="utf-8")
        for name in MODULES:
            path = "@keldryon/sdk" + ("" if name == "index" else f"/{name}")
            checks = checks.replace(f'"./{name}.ts"', f'"{path}"')
        (project / "types.ts").write_text(checks, encoding="utf-8")
        (project / "smoke.ts").write_text(
            """
import { adminClient, playerClient, publicClient, RpcError, serverClient } from "@keldryon/sdk";
import { openArena, openActiveArena } from "@keldryon/sdk/arena";
import { GuestError, openGuest } from "@keldryon/sdk/guest";
import { Inbox } from "@keldryon/sdk/inbox";
import { operations, scopes } from "@keldryon/sdk/operations";
import { resumeRotation, rotateSecret } from "@keldryon/sdk/rotation";
import { routedMove } from "@keldryon/sdk/routing";
import { prepareSlot, loadSlot } from "@keldryon/sdk/slots";

const client = publicClient(7350);
const methods = [client.auth.register, playerClient, adminClient, serverClient, Inbox, resumeRotation,
  rotateSecret, routedMove, prepareSlot, loadSlot, openArena, openActiveArena];
if (methods.some(method => typeof method !== "function") ||
    !operations["auth.register"] || scopes["auth.register"] !== "public") {
  throw new Error("Broken SDK exports");
}
try {
  publicClient(0);
  throw new Error("Invalid RPC port accepted");
} catch (error) {
  if (!(error instanceof RpcError && error.code === "invalid_port")) throw error;
}
try {
  await openGuest(0);
  throw new Error("Invalid guest port accepted");
} catch (error) {
  if (!(error instanceof GuestError && error.code === "invalid_port")) throw error;
}
""",
            encoding="utf-8",
        )
        subprocess.run(
            [
                "tsc",
                "--strict",
                "--exactOptionalPropertyTypes",
                "--noUncheckedIndexedAccess",
                "--target",
                "ES2022",
                "--module",
                "NodeNext",
                "types.ts",
                "smoke.ts",
            ],
            cwd=project,
            check=True,
            timeout=60,
        )
        subprocess.run(["node", "smoke.js"], cwd=project, check=True, timeout=15)
        import alpha
        import arena_clients

        script = (
            (SDK / "examples/resume.mts")
            .read_text()
            .replace('"../guest.ts"', '"@keldryon/sdk/guest"')
        )
        (project / "resume.mts").write_text(script)
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            result = subprocess.run(
                [shutil.which("node") or "node", "resume.mts"],
                cwd=project,
                env={"PORT": str(port)},
                capture_output=True,
                check=True,
                timeout=25,
            )
            if result.stdout.splitlines() != [b"resume=ok"]:
                raise SystemExit("Installed Node room recovery failed")

        script = (
            (SDK / "examples/arena.mts")
            .read_text()
            .replace('"../index.ts"', '"@keldryon/sdk"')
            .replace('"../arena.ts"', '"@keldryon/sdk/arena"')
        )
        (project / "arena.mts").write_text(script)
        arena_clients.installed({"ts": (project, ["node", "arena.mts"])})

        if edge:
            from edge import installed

            script = (SDK / "examples/edge.mts").read_text()
            for name in MODULES:
                path = "@keldryon/sdk" + ("" if name == "index" else f"/{name}")
                script = script.replace(f'"../{name}.ts"', f'"{path}"')
            (project / "edge.mts").write_text(script)
            installed({"ts": (project, ["node", "edge.mts"])})
