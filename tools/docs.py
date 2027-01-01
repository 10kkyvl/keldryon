"""Check local Markdown links, skill headers and executable documentation."""

import json
from pathlib import Path
import re
import tomllib

root = Path(__file__).resolve().parents[1]


def require(ok, reason):
    if not ok:
        raise SystemExit(reason)


def check_overview(readme, migrations):
    package = tomllib.loads((root / "Cargo.toml").read_text())["package"]
    versions = re.findall(r"\bVersion (\S+)", readme)
    require(set(versions) == {package["version"]}, "README version drift")
    require(f"git clone {package['repository']}.git" in readme, "Clone URL drift")
    require(
        package["license"]
        == json.loads((root / "sdk/package.json").read_text())["license"]
        == "Apache-2.0"
        and "Apache License" in (root / "LICENSE").read_text(),
        "Distribution license drift",
    )
    for path in ("install.md", "install-ru.md"):
        guide = (root / "docs" / path).read_text()
        for command in ("cargo run --locked -- demo", "python3 -B tools/arena.py"):
            require(command in guide, "Installation guide drift")
        require("remaining_tasks=0 remaining_rooms=0" in guide, "Demo result drift")
    count = sum(len(json.loads(p.read_text())) for p in (root / "api").glob("*.json"))
    require(f"includes {count} operations" in readme, "README operation count drift")
    last = migrations[-1].split("_")[0]
    require(f"migrations through {last}." in readme, "README migration drift")
    require("](docs/README.md)" in readme, "Missing guide index link")
    index = root / "docs/README.md"
    guides = {p.name for p in index.parent.glob("*.md") if p != index}
    links = set(re.findall(r"\]\(([^/#)]+\.md)[#)]", index.read_text()))
    guides.remove("install-ru.md")
    require(guides <= links, "Unindexed guides: " + ", ".join(sorted(guides - links)))
    ru = index.parent / "ru"
    ru_index = (ru / "README.md").read_text()
    for file in guides:
        path = "../install-ru.md" if file == "install.md" else file
        require(
            (ru / path).is_file() and f"]({path}" in ru_index,
            "Missing Russian guide " + file,
        )
    require("Godot 4.8" in (index.parent / "godot.md").read_text(), "Godot guide drift")
    unity = json.loads((root / "sdk/unity/package.json").read_bytes())
    minimum = unity["unity"]
    require(unity["version"] == package["version"], "Unity SDK version drift")
    require(minimum == "2022.3", "Review the Unity SDK minimum")
    for path in ("docs/unity.md", "docs/ru/unity.md"):
        guide = (root / path).read_text()
        for item in (
            "keldryon-unity.tgz",
            unity["name"],
            "Unity 6.7 LTS",
            f"Unity {minimum} LTS",
            'tools/unity.py --compile "$UNITY_APP" --compat "$UNITY_COMPAT_APP" --newtonsoft "$UNITY_JSON"',
            'tools/unity.py --scene --engine "$GODOT_BIN"',
        ):
            require(item in guide, "Unity SDK guide drift in " + path)


def main():
    paths = list(root.glob("*.md"))
    for sub in ("docs", "sdk", "skills", ".agents", ".github"):
        paths.extend((root / sub).rglob("*.md"))
    names = set()
    for file in paths:
        if file.name == "Keldryon-Codex.md":
            continue
        body = file.read_text()
        for href in re.findall(r"\]\(([^)# ]+)", body):
            if href.startswith("https://"):
                continue
            dest = (file.parent / href).resolve()
            require(
                dest.is_relative_to(root) and dest.is_file(),
                "Broken relative link in " + file.name,
            )
        if file.name in {"SKILL.md", "SKILL.ru.md"} and file.is_relative_to(
            root / "skills"
        ):
            ru = file.name == "SKILL.ru.md"
            listing = "docs/ru/skills.md" if ru else "docs/skills.md"
            parent = "../.." if ru else ".."
            sibling = "SKILL.md" if ru else "SKILL.ru.md"
            require(
                re.fullmatch(r"keldryon-[a-z-]+", file.parent.name)
                and body.startswith(f"---\nname: {file.parent.name}\ndescription: ")
                and "\nlicense: Apache-2.0\n---\n" in body
                and file.with_name(sibling).is_file()
                and f"]({parent}/skills/{file.parent.name}/{file.name})"
                in (root / listing).read_text(),
                "Invalid or unlisted public skill",
            )
        elif file.name == "SKILL.md":
            header = re.match(
                r"---\nname: (keldryon-[a-z-]+)\ndescription: ([^:\n]+)\n---\n", body
            )
            require(
                header and header[1] == file.parent.name and header[1] not in names,
                "Bad skill header",
            )
            names.add(header[1])
            require(
                all(x in body for x in ["Input", "Stop", "Return"]), "Incomplete skill"
            )
    if (root / ".agents/skills").exists():
        required = {
            "keldryon-" + s
            for s in ("verify", "rust", "docs", "trello", "perf", "privacy")
        }
        require(required <= names, "Missing core skills")
    readme = (root / "README.md").read_text()
    src = (root / "src/lib.rs").read_text() + (root / "src/api/cluster.rs").read_text()

    def keys(text):
        return set(re.findall(r"KELDRYON_[A-Z_]+", text))

    require(keys(readme) == keys(src) and bool(keys(src)), "Configuration drift")
    for command in ("cargo run --locked -- demo", "python3 tools/check.py"):
        require(command in readme, "Quickstart drift")
    require("7350" in readme and '"7350"' in src, "Port default drift")
    protocol = (root / "docs/protocol.md").read_text()
    server = (root / "src/server.rs").read_text()
    for endpoint in (
        "/healthz",
        "/readyz",
        "/console/",
        "/v1/guest",
        "/v1/ws",
        "/v2/ws",
        "/lobby",
        "/arena",
        "/metrics",
    ):
        require(endpoint in server and endpoint in readme + protocol, "Endpoint drift")
    migrations = sorted(p.name for p in (root / "migrations").glob("*.sql"))
    embedded = re.findall(
        re.escape('include_str!("../../migrations/') + r'([^"]+)"[)]',
        (root / "src/api/mod.rs").read_text(),
    )
    require(embedded == migrations and bool(embedded), "Embedded migration drift")
    check_overview(readme, migrations)
    # Cargo packages omit GitHub metadata. A checkout must supply every CI script.
    for workflow in (root / ".github/workflows").glob("*.yml"):
        for script in re.findall(
            r"\bpython3 (?:-B )?([\w./-]+\.py)\b", workflow.read_text()
        ):
            require(
                (script.startswith(("tools/", "sdk/")) or script == "site/check-sdk.py")
                and (root / script).is_file(),
                "Missing public CI script: " + script,
            )
    docker = (root / ".dockerignore").read_text().splitlines()
    allowed = {
        "LICENSE",
        "THIRD_PARTY_LICENSES.txt",
        "Cargo.toml",
        "Cargo.lock",
        *(
            file.relative_to(root).as_posix()
            for path in ("src", "console", "migrations")
            for file in (root / path).rglob("*")
            if file.is_file() and file.suffix in {".rs", ".html", ".css", ".js", ".sql"}
        ),
    }
    # Standalone test modules are only compiled for cargo test.
    allowed.difference_update(
        {
            "src/demo/fixtures.rs",
            "src/demo/resume.rs",
            "src/rooms/limits.rs",
            "src/rooms/restore_tests.rs",
        }
    )
    require(
        docker[0] == "**" and set(docker[1:]) == {"!" + x for x in allowed},
        "Review Docker build allowlist",
    )
    print("README, guide index, links, settings, migrations and Docker inputs OK")


if __name__ == "__main__":
    main()
