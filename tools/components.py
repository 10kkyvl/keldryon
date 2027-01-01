"""Account for the contents of a local server, container and six SDK packages."""

import argparse
import hashlib
from io import BytesIO
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import tarfile
import tempfile
import tomllib
from zipfile import ZipFile

import backup
import component_licenses as licenses
import pack_godot
import pack_lua
import pack_modules
import pack_typescript
import pack_unity
from privacy import ROOT, scan
import sdk_release


def require(test, message):
    if not test:
        raise ValueError(message)


def run(*argv, cwd=ROOT):
    return subprocess.run(
        argv, cwd=cwd, check=True, capture_output=True, timeout=180
    ).stdout


def sha(data):
    return hashlib.sha256(data).hexdigest()


def rust(path, scope, write=False):
    lock = (path / "Cargo.lock").read_bytes()
    packages = tomllib.loads(lock.decode())["package"]
    metadata = json.loads(
        run("cargo", "metadata", "--locked", "--format-version", "1", cwd=path)
    )
    crates = []
    ids = {(x["name"], x["version"], x.get("source")): x for x in packages}
    result = []
    for crate in metadata["packages"]:
        key = crate["name"], crate["version"], crate["source"]
        entry = ids.pop(key, None)
        require(entry is not None, "Cargo metadata disagrees with lock")
        require(
            crate["license"] and (not key[2] or entry.get("checksum")),
            "Review missing license or checksum",
        )
        if key[2] is None:
            require(
                Path(crate["manifest_path"]) == path / "Cargo.toml"
                and crate["license"] == "Apache-2.0",
                "Unexpected local crate or license",
            )
        else:
            require(
                key[2] == "registry+https://github.com/rust-lang/crates.io-index",
                "Review Cargo registry",
            )
            crates.append(
                (*key[:2], crate["license"], entry["checksum"], crate["manifest_path"])
            )
        result.append(
            {
                "name": key[0],
                "version": key[1],
                "license": crate["license"],
                "checksum": entry.get("checksum"),
            }
        )
    require(not ids and len(packages) == len(result), "Incomplete Cargo metadata")
    licenses.cargo(scope, result)
    if path == ROOT:
        data = licenses.server_notices(crates)
        target = path / licenses.NOTICES
        require(not target.is_symlink(), "Unsafe notice file")
        if write:
            target.write_bytes(data)
        else:
            require(target.is_file(), "Missing " + licenses.NOTICES)
            licenses.verify_notices(data, target.read_bytes())
    return {"lock_sha256": sha(lock), "resolved_packages": result}


def go():
    path = ROOT / "sdk/go"
    entries = run(
        "go",
        "list",
        "-mod=readonly",
        "-m",
        "-f",
        "{{if not .Main}}{{.Path}} {{.Version}} {{.Dir}}{{end}}",
        "all",
        cwd=path,
    )
    run("go", "mod", "verify", cwd=path)
    result = []
    sums = (path / "go.sum").read_text().splitlines()
    for line in entries.decode().splitlines():
        if not line.strip():
            continue
        name, version, folder = line.split(" ", 2)
        record = [s.split()[2] for s in sums if s.startswith(f"{name} {version} ")]
        require(
            len(record) == 1 and folder, "Go dependency missing from cache or go.sum"
        )
        license_file = Path(folder) / "LICENSE.txt"
        require(
            license_file.is_file() and license_file.stat().st_size, "Review Go license"
        )
        result.append(
            {
                "name": name,
                "version": version,
                "checksum": record[0],
                "license_file": "LICENSE.txt",
                "license_sha256": sha(license_file.read_bytes()),
            }
        )
    require(result, "Missing Go dependencies")
    licenses.reviewed("Go SDK", result)
    return result


def file_map(files):
    inventory = {}
    for name, data in files:
        require(
            name not in inventory and not any(scan(name, data)),
            "Duplicate or private package file",
        )
        inventory[name] = sha(data)
    return inventory


def members(product):
    data = product.read_bytes()
    if product.name.endswith((".tgz", ".crate")):
        with tarfile.open(fileobj=BytesIO(data), mode="r:gz") as archive:
            require(
                all(f.isfile() for f in archive.getmembers()), "Unexpected tar entry"
            )
            return file_map(
                (f.name, archive.extractfile(f).read()) for f in archive.getmembers()
            )
    if product.suffix in (".zip", ".rock"):
        with ZipFile(BytesIO(data)) as archive:
            rows = [(f.filename, archive.read(f)) for f in archive.infolist()]
        if product.suffix == ".rock":
            (nested,) = [(k, v) for k, v in rows if k.endswith(".zip")]
            with ZipFile(BytesIO(nested[1])) as archive:
                rows.extend(
                    (nested[0] + "/" + f.filename, archive.read(f))
                    for f in archive.infolist()
                )
        return file_map(rows)
    return file_map([(product.name, data)])


def inventory(path):
    return {"sha256": sha(path.read_bytes()), "files": members(path)}


def sdk_files(out, tag):
    names = sdk_release.names(tag)
    require(
        sorted(x.name for x in out.iterdir())
        == sorted(names + [sdk_release.CHECKSUMS]),
        "Unexpected or missing release file",
    )
    checks = out / sdk_release.CHECKSUMS
    require(
        not checks.is_symlink()
        and checks.read_bytes() == sdk_release.checksums(out, tag),
        "Checksum mismatch",
    )
    # Regenerate from the checkout instead of trusting a replacement archive
    # accompanied by a replacement checksum list.
    with tempfile.TemporaryDirectory() as temp:
        stage = Path(temp)
        sdk_release.guides(stage, tag)
        pack_typescript.build(stage, tag[1:])
        pack_lua.build(stage, tag[1:])
        pack_godot.build(stage, tag[1:])
        pack_unity.build(stage, tag[1:])
        for lang in pack_modules.FILES:
            pack_modules.build(stage, lang)
        for file in stage.iterdir():
            require(
                file.read_bytes() == (out / file.name).read_bytes(),
                "Release file differs from this checkout",
            )
    assets = {name: inventory(out / name) for name in names}
    licenses.assets(out, assets, tag)
    return assets


def server_archive(tag):
    package = tomllib.loads((ROOT / "Cargo.toml").read_text())["package"]
    run("cargo", "package", "--locked", "--offline", "--allow-dirty", "--no-verify")
    prefix = f"keldryon-{tag[1:]}"
    actual = inventory(
        Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))
        / "package"
        / (prefix + ".crate")
    )
    files = {k.removeprefix(prefix + "/"): v for k, v in actual["files"].items()}
    expected = {
        p.relative_to(ROOT).as_posix()
        for pattern in package["include"]
        for p in ROOT.glob(pattern.lstrip("/"))
        if p.is_file()
    }
    require(
        set(files) - {".cargo_vcs_info.json", "Cargo.toml.orig"} == expected,
        "Server archive drift",
    )
    require({"LICENSE", licenses.NOTICES} <= files.keys(), "Server notices missing")
    for name in expected:
        key = name + ".orig" if name == "Cargo.toml" else name
        require(
            files[key] == sha((ROOT / name).read_bytes()),
            "Server file differs from source",
        )
    return actual


def filesystem(image):
    # Never run the image. Compare the flattened filesystem with the local base.
    identity = (
        run("docker", "create", "--network", "none", "--pull=never", image)
        .strip()
        .decode()
    )
    require(re.fullmatch("[a-f0-9]{64}", identity), "Invalid temporary container ID")
    try:
        with tempfile.TemporaryFile() as stream:
            subprocess.run(
                ["docker", "export", identity], stdout=stream, check=True, timeout=90
            )
            stream.seek(0)
            files = {}
            packages = []
            with tarfile.open(fileobj=stream, mode="r|") as archive:
                for entry in archive:
                    if entry.isdir():
                        continue
                    require(entry.name not in files, "Duplicate container entry")
                    if entry.isfile():
                        data = archive.extractfile(entry).read()
                        if entry.name == "var/lib/dpkg/status":
                            for stanza in data.decode().split("\n\n"):
                                fields = dict(
                                    re.findall(
                                        r"^(Package|Version|Status): (.+)$",
                                        stanza,
                                        re.M,
                                    )
                                )
                                if fields.get("Status") == "install ok installed":
                                    packages.append(
                                        {
                                            "name": fields["Package"],
                                            "version": fields["Version"],
                                        }
                                    )
                        value = sha(data)
                    else:
                        value = entry.type.hex() + ":" + entry.linkname
                    files[entry.name] = [entry.mode, entry.uid, entry.gid, value]
            require(packages, "Missing base package metadata")
            return files, packages
    finally:
        run("docker", "rm", "-v", identity)


def container(image):
    backup.require_local_compose()
    require(re.fullmatch(r"[a-z0-9][a-z0-9./:_-]*", image), "Use a local image tag")
    base, built = json.loads(
        run("docker", "image", "inspect", "debian:bookworm-slim", image)
    )
    require(
        built["RootFS"]["Layers"][:-3] == base["RootFS"]["Layers"]
        and built["Config"]["User"] == "65532:65532"
        and built["Config"]["Entrypoint"] == ["keldryon"],
        "Unexpected image base or launcher",
    )
    original, packages = filesystem(base["Id"])
    files, installed = filesystem(built["Id"])
    extra = licenses.image_notices(files)
    require(
        installed == packages
        and files.keys() - original.keys() == extra
        and all(files.get(k) == v for k, v in original.items()),
        "Container filesystem drift",
    )
    for pkg in packages:
        directory = "usr/share/doc/" + pkg["name"]
        # Debian shares GCC runtime notices through sibling directory symlinks.
        if directory in files:
            target = files[directory][-1]
            require(
                re.fullmatch(r"32:[a-z0-9][a-z0-9.+-]*", target),
                "Unexpected Debian notice link",
            )
            directory = "usr/share/doc/" + target[3:]
        legal = directory + "/copyright"
        require(legal in files, "Missing Debian copyright information")
        pkg["notice"] = legal
    licenses.debian(packages, files)
    return {"id": built["Id"], "base": base["Id"], "packages": packages, "files": files}


def lua():
    dependencies = {}
    for name, deb in (
        ("luasocket", "lua-socket"),
        ("dkjson", "lua-dkjson"),
        ("luaossl", "lua-luaossl"),
        ("luasec", "lua-sec"),
    ):
        notice = Path("/usr/share/doc") / deb / "copyright"
        require(
            notice.is_file(),
            "Use the Ubuntu 24.04 Lua test packages or --licenses-only",
        )
        dependencies[name] = {
            "package": deb,
            "version": run("dpkg-query", "-W", "-f=${Version}", deb).decode(),
            "license_sha256": sha(notice.read_bytes()),
        }
    licenses.reviewed("Lua test packages", dependencies)
    return dependencies


def oidc_example():
    folder = ROOT / "examples/oidc"
    manifest = json.loads((folder / "package.json").read_bytes())
    lock = (folder / "package-lock.json").read_bytes()
    packages = json.loads(lock)["packages"]
    require(
        packages.pop("")["dependencies"] == manifest["dependencies"],
        "OIDC example lock differs from package.json",
    )
    resolved = {}
    for path, package in packages.items():
        require(
            path.startswith("node_modules/")
            and package.get("license")
            and package.get("version")
            and package.get("integrity", "").startswith("sha512-"),
            "Missing OIDC dependency metadata",
        )
        resolved[path] = {k: package[k] for k in ("version", "license", "integrity")}
    for name, version in manifest["dependencies"].items():
        require(
            resolved.get("node_modules/" + name, {}).get("version") == version,
            "OIDC example needs matching pinned dependencies",
        )
    return {"lock_sha256": sha(lock), "resolved_packages": resolved}


def check_licenses(write=False):
    oidc = oidc_example()
    licenses.declarations(oidc)
    return {
        "rust_sdk": rust(ROOT / "sdk/rust", "Rust SDK"),
        "http_example": rust(ROOT / "examples/http/rust", "HTTP example"),
        "server": rust(ROOT, "server", write),
        "oidc_example": oidc,
    }


def build(sdk, image):
    tag = sdk_release.project_tag()
    dependencies = check_licenses()
    return {
        "format": 1,
        "version": tag,
        "license": "Apache-2.0",
        "server_archive": server_archive(tag),
        "assets": sdk_files(sdk, tag),
        "container": container(image),
        "dependencies": {
            **dependencies,
            "go_sdk": go(),
            "unity_external": json.loads(
                (pack_unity.SOURCE / "package.json").read_bytes()
            )["dependencies"],
        },
        "environment": {
            "tested_lua_dependencies": lua(),
            "rust": run("rustc", "--version").decode().strip(),
            "dotnet": run("dotnet", "--version").decode().strip(),
            "go": run("go", "version").decode().strip(),
            "node": run("node", "--version").decode().strip(),
            "typescript": run("tsc", "--version").decode().strip(),
        },
    }


def negative_checks(folder, tag):
    with tempfile.TemporaryDirectory() as tmp:
        out = Path(tmp) / "changed"
        shutil.copytree(folder, out)
        with ZipFile(out / "keldryon-go.zip", "a") as archive:
            archive.writestr("unexpected", "test")
        (out / sdk_release.CHECKSUMS).write_bytes(sdk_release.checksums(out, tag))
        for version in (tag, "v0.0.0"):
            try:
                sdk_files(out if version == tag else folder, version)
            except (OSError, ValueError):
                continue
            raise AssertionError("Unexpected package or version accepted")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--sdk", type=Path)
    parser.add_argument("--image")
    parser.add_argument("--out", type=Path)
    parser.add_argument("--test", action="store_true")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--licenses-only", action="store_true")
    mode.add_argument("--write-notices", action="store_true")
    args = parser.parse_args()
    local = args.licenses_only or args.write_notices
    paths = (args.sdk, args.image, args.out)
    if (local and any(paths)) or (not local and not all(paths)):
        parser.error("Supply --sdk, --image and --out together or choose a local check")
    try:
        if local:
            dependencies = check_licenses(args.write_notices)
            if args.test:
                licenses.negative_checks(dependencies["server"]["resolved_packages"])
            print("Reviewed dependency inputs and server notices verified")
            raise SystemExit(0)
        result = build(args.sdk, args.image)
        if args.test:
            licenses.negative_checks(
                result["dependencies"]["server"]["resolved_packages"]
            )
            negative_checks(args.sdk, result["version"])
        with args.out.open("x") as handle:
            json.dump(result, handle, sort_keys=True, indent=2)
            handle.write("\n")
        print(
            "Server archive, base and container files, five SDKs and dependencies verified"
        )
    except ValueError as exc:
        raise SystemExit(str(exc)) from None
    except subprocess.CalledProcessError as exc:
        # Tool diagnostics may contain account names, local paths or private URLs.
        step = " ".join(exc.cmd[:2]) if exc.cmd[0] == "docker" else exc.cmd[0]
        raise SystemExit(
            f"Inventory command failed ({step}, exit {exc.returncode})"
        ) from None
    except (OSError, subprocess.SubprocessError):
        raise SystemExit(
            "Check local build tools, image and fresh output path"
        ) from None
