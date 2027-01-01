"""Package only the importable Go and Rust modules and test both tagged installs."""

import os
from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo

from privacy import ROOT, scan

MODULE = "github.com/10kkyvl/keldryon/sdk/go"
FILES = {
    "go": [
        "go.mod",
        "go.sum",
        "arena.go",
        "client.go",
        "guest.go",
        "https.go",
        "json.go",
        "operations.go",
        "recovery.go",
        "replay.go",
        "resume.go",
    ],
    "rust": [
        "Cargo.toml",
        "Cargo.lock",
        "src/lib.rs",
        "src/arena.rs",
        "src/guest.rs",
        "src/https.rs",
        "src/operations.rs",
        "src/rotation.rs",
        "src/rpc.rs",
        "src/resume.rs",
    ],
}


def build(out: Path, lang: str) -> Path:
    path = out / f"keldryon-{lang}.zip"
    with ZipFile(path, "x") as bundle:
        for name in [*FILES[lang], "LICENSE"]:
            source = ROOT / name if name == "LICENSE" else ROOT / "sdk" / lang / name
            if source.resolve() != source:
                raise ValueError("Unsafe module path")
            data = source.read_bytes()
            if any(scan(name, data)):
                raise ValueError(f"Unexpected data in {name}")
            info = ZipInfo(f"keldryon-{lang}/{name}")
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            bundle.writestr(info, data)
    return path


def test(out: Path, tag: str, edge=False) -> None:
    """Use a disposable repository. Never write a tag or a replacement in the real checkout."""
    import alpha
    import arena_clients

    with TemporaryDirectory(prefix="SDK modules ") as tmp:
        work = Path(tmp).resolve()
        source = work / "source"
        source.mkdir()
        for lang in FILES:
            with ZipFile(out / f"keldryon-{lang}.zip") as bundle:
                bundle.extractall(work)
            dest = source / "sdk" / lang
            dest.parent.mkdir(exist_ok=True)
            (work / f"keldryon-{lang}").rename(dest)
        for args in [
            ["init", "-q"],
            ["add", "sdk"],
            [
                "-c",
                "user.name=SDK",
                "-c",
                "user.email=sdk@example.invalid",
                "commit",
                "-qm",
                "SDK",
            ],
            ["tag", tag],
            ["tag", "sdk/go/" + tag],
        ]:
            subprocess.run(
                ["git", *args],
                cwd=source,
                check=True,
                timeout=15,
                env={
                    **os.environ,
                    "GIT_CONFIG_GLOBAL": os.devnull,
                    "GIT_CONFIG_NOSYSTEM": "1",
                },
            )

        # Go resolves module tags by directory. Route only this public module to
        # the fixture and isolate its cache so a real version cannot mask a bad tag.
        go = work / "game-go"
        go.mkdir()
        shutil.copyfile(ROOT / "sdk/go/examples/guest/main.go", go / "main.go")
        for name in ("resume", "arena", "edge"):
            (go / name).mkdir()
            shutil.copyfile(
                ROOT / f"sdk/go/examples/{name}/main.go", go / name / "main.go"
            )
        env = dict(
            os.environ,
            GOWORK="off",
            GOMODCACHE=str(work / "cache"),
            GOPRIVATE="github.com/10kkyvl/keldryon",
            GIT_CONFIG_COUNT="1",
            GIT_CONFIG_KEY_0=f"url.{source.as_uri()}.insteadOf",
            GIT_CONFIG_VALUE_0="https://github.com/10kkyvl/keldryon",
        )
        try:
            for args in [
                ["mod", "init", "example.org/game"],
                ["get", MODULE + "@" + tag],
                ["build", "-o", "game", "."],
                ["build", "-o", "resume-game", "./resume"],
                ["build", "-o", "arena-game", "./arena"],
                ["build", "-o", "edge-game", "./edge"],
            ]:
                subprocess.run(["go", *args], cwd=go, env=env, check=True, timeout=120)
        finally:
            # Module directories are read-only by default.
            subprocess.run(
                ["go", "clean", "-modcache"], cwd=go, env=env, check=True, timeout=30
            )

        rust = work / "game-rust"
        (rust / "src/bin").mkdir(parents=True)
        for name in ("resume", "arena", "edge"):
            shutil.copyfile(
                ROOT / f"sdk/rust/examples/{name}.rs", rust / f"src/bin/{name}.rs"
            )
        shutil.copyfile(ROOT / "sdk/rust/examples/guest.rs", rust / "src/main.rs")
        (rust / "Cargo.toml").write_text(
            '[package]\nname = "game"\nversion = "0.1.0"\nedition = "2024"\n'
            f'[dependencies]\nkeldryon-sdk = {{ git = "{source.as_uri()}", tag = "{tag}" }}\n'
        )
        subprocess.run(
            ["cargo", "build", "--quiet", "--target-dir", "build"],
            cwd=rust,
            check=True,
            timeout=180,
        )
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            for binary, marker in [
                (go / "game", b"guest=ok"),
                (rust / "build/debug/game", b"guest=ok"),
                (go / "resume-game", b"resume=ok"),
                (rust / "build/debug/resume", b"resume=ok"),
            ]:
                result = subprocess.run(
                    [binary],
                    cwd=work,
                    env={"PORT": str(port)},
                    capture_output=True,
                    check=True,
                    timeout=30,
                )
                if result.stdout.splitlines() != [marker]:
                    raise SystemExit("Installed guest example failed")

        arena_clients.installed(
            {
                "go": (work, [go / "arena-game"]),
                "rust": (work, [rust / "build/debug/arena"]),
            }
        )

        if edge:
            from edge import installed

            installed(
                {
                    "go": (work, [go / "edge-game"]),
                    "rust": (work, [rust / "build/debug/edge"]),
                }
            )
