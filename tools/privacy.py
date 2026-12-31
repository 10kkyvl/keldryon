"""Scan publishable files and the Git index without copying matches to logs."""

import argparse
import os
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile
from urllib.parse import unquote

ROOT = Path(__file__).resolve().parents[1]
PRIVATE = {".keldryon-local", "Keldryon-Codex.md", ".agents", ".codex", "AGENTS.md"}
HOME = Path.home().as_posix().casefold()
PREFIXES = (HOME, ROOT.as_posix().casefold(), os.path.realpath(ROOT).casefold())
RULES = {
    "home-path": re.compile(
        r"/(?:users|home)/[^/\s]+|/mnt/[a-z]/user[s]/|[a-z]:/user[s]/|/roo[t]/[^/\s]",
        re.I,
    ),
    "file-uri": re.compile(r"fil[e]:/{1,}[^/\s]", re.I),
    "private-key": re.compile(r"-----BEGIN (?:\w+ )*PRIVATE KEY-----"),
    "credential": re.compile(
        r"(?:gh[pousr]_|github_pat_|sk-(?:proj-)?|AKIA)[A-Za-z0-9_-]{16,}|://[^/\s:@]+:[^/\s@]+@"
    ),
    "board-link": re.compile(r"trello\.com/[bc]/|ari:cloud:trell[o]:", re.I),
}


def classify(line):
    line = unquote(line)
    line = re.sub(r"\\u00(?:2[fF]|5[cC])", "/", line)
    line = re.sub(r"\\+/", "/", line)
    line = re.sub(r"\\{2,}", "//", line).replace("\\", "/")
    if re.search(r"(?<![:/\w])//[\w.-]+/+[\w.$-]+", line):
        return "unc"
    line = re.sub("/+", "/", line)
    if any(len(p) > 2 and p in line.casefold() for p in PREFIXES):
        return "local-path"
    for name, pattern in RULES.items():
        if pattern.search(line):
            return name


def safe_name(name):
    if classify(name) or name.startswith("/") or ".." in Path(name).parts:
        return "<redacted>"
    return re.sub(r"[^A-Za-z0-9_./-]", "_", name)[:180]


def private(name):
    p = Path(name)
    return (
        bool(PRIVATE.intersection(p.parts))
        or p.suffix in {".key", ".pem", ".pfx", ".p12"}
        or p.name.startswith(("id_rsa", "id_ed25519"))
        or (p.name == ".env" or p.name.startswith(".env."))
        and p.name != ".env.example"
    )


def scan(name, data):
    if private(name) or classify(name):
        yield ("<redacted>", 1, "restricted-name")
    for n, line in enumerate(data.split(b"\n"), 1):
        kind = classify(line.decode("utf-8", "replace").replace("\0", ""))
        if kind:
            yield (safe_name(name), n, kind)


def sources(root):
    def git(*args):
        return subprocess.check_output(
            ["git", *args], cwd=root, stderr=subprocess.DEVNULL
        )

    if (root / ".git").exists():
        entries = git("ls-files", "-s", "-z").split(b"\0")
        for entry in filter(None, entries):
            meta, name = entry.split(b"\t", 1)
            mode, oid, _ = meta.split()
            if mode == b"160000":
                raise RuntimeError("Review submodule separately")
            yield os.fsdecode(name), git("cat-file", "blob", oid)
        names = map(
            os.fsdecode,
            filter(
                None,
                git(
                    "ls-files", "-z", "--cached", "--others", "--exclude-standard"
                ).split(b"\0"),
            ),
        )
    else:

        def files():
            for directory, dirs, files in os.walk(root):
                dirs[:] = [
                    d
                    for d in dirs
                    if d not in {".git", "target", "__pycache__", ".keldryon-local"}
                ]
                for name in files:
                    rel = (Path(directory) / name).relative_to(root).as_posix()
                    if not private(rel) and name != ".DS_Store":
                        yield rel

        names = files()
    for name in names:
        p = root / name
        if p.is_symlink():
            yield name, os.fsencode(os.readlink(p))
        elif p.is_file() and p.resolve().is_relative_to(root):
            yield name, p.read_bytes()


def test():
    with tempfile.TemporaryDirectory() as d:
        root = Path(d).resolve()
        samples = [
            "/Use" + "rs/person/src",
            "/ho" + "me/person/doc",
            r"C:\Use" + r"rs\person\x",
            r"D:\\Use" + r"rs\\person\\x",
            "/mnt/c/" + "Users/person/a",
            r"\\machine" + r"\share\file",
            "file:" + "/" * 3 + "sample/path",
            r"\/Use" + r"rs\/person\/src",
            HOME + "/example",
            "ghp_" + "a" * 20,
        ]
        for i, sample in enumerate(samples):
            assert classify(sample), i
        assert not classify("docs/protocol.md")
        for name in ("AGENTS.md", ".agents/notes.md", ".codex/config.toml"):
            assert list(scan("candidate/" + name, b"")) == [
                ("<redacted>", 1, "restricted-name")
            ]

        def git(*args):
            subprocess.run(["git", *args], cwd=d, check=True, capture_output=True)

        git("init", "-q")
        path = root / "staged"
        path.write_text(samples[0])
        git("add", "staged")
        path.write_text("docs/protocol.md")
        (root / "new").write_text(samples[1])
        other = root / "changed"
        other.write_text("safe")
        git("add", "changed")
        other.write_text(samples[2])
        assert {x[0] for n, b in sources(root) for x in scan(n, b)} == {
            "staged",
            "changed",
            "new",
        }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--test", action="store_true")
    parser.add_argument("--package", type=Path)
    args = parser.parse_args()
    if args.test:
        test()
    findings = set()
    for name, data in sources(ROOT):
        findings.update(scan(name, data))
    docs = Path(os.environ.get("CARGO_TARGET_DIR", "target")) / "doc"
    for tree in (docs / "keldryon", docs / "src" / "keldryon"):
        if tree.is_dir():
            for page in tree.rglob("*.html"):
                if page.is_file() and not page.is_symlink():
                    findings.update(
                        scan(page.relative_to(docs).as_posix(), page.read_bytes())
                    )
    if args.package:
        with tarfile.open(args.package, "r:gz") as archive:
            for entry in archive:
                if not entry.isfile():
                    raise RuntimeError("Unexpected archive entry")
                findings.update(scan(entry.name, archive.extractfile(entry).read()))
    for f in sorted(findings):
        print(*f, sep=":")
    return int(bool(findings))


if __name__ == "__main__":
    raise SystemExit(main())
