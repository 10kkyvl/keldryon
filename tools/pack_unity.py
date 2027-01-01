"""Build a reproducible Unity Package Manager archive and exercise its C# sources."""

from functools import partial
import gzip
from io import BytesIO
import json
from pathlib import Path
import tarfile
from tempfile import TemporaryDirectory
from types import SimpleNamespace

from privacy import ROOT, scan

NAME = "keldryon-unity.tgz"
SOURCE = ROOT / "sdk/unity"
RUNTIME = ("Client.cs", "Keldryon.asmdef", "Operations.cs", "Wire.cs")
SAMPLES = ("Sparks.cs", "SparksScene.cs")


def members(version: str) -> dict[str, bytes]:
    files = {"Runtime.meta"}
    for name in ["package.json", "LICENSE.md", *("Runtime/" + x for x in RUNTIME)]:
        files.update((name, name + ".meta"))
    files.update("Samples~/Sparks/" + x for x in SAMPLES)
    for folder in ("Runtime", "Samples~"):
        found = {
            str(p.relative_to(SOURCE))
            for p in (SOURCE / folder).rglob("*")
            if p.is_file() or p.is_symlink()
        }
        if found != {x for x in files if x.startswith(folder + "/")}:
            raise ValueError(f"Unexpected or missing Unity files in {folder}")

    result = {}
    for name in sorted(files):
        path = SOURCE / name
        if path.resolve() != path or not path.is_file():
            raise ValueError(f"Missing or unsafe Unity file: {name}")
        data = path.read_bytes()
        if name == "package.json":
            manifest = json.loads(data)
            if (
                manifest["name"] != "dev.keldryon.client"
                or manifest["license"] != "Apache-2.0"
                or manifest["unity"] != "2022.3"
                or manifest["dependencies"]
                != {"com.unity.nuget.newtonsoft-json": "3.2.1"}
                or [s["path"] for s in manifest["samples"]] != ["Samples~/Sparks"]
            ):
                raise ValueError("Unexpected Unity package identity or dependencies")
            manifest["version"] = version
            data = (json.dumps(manifest, indent=2) + "\n").encode()
        if name == "LICENSE.md" and data != (ROOT / "LICENSE").read_bytes():
            raise ValueError("Unity license mismatch")
        if any(scan(name, data)):
            raise ValueError(f"Unexpected data in {name}")
        result["package/" + name] = data
    return result


def build(out: Path, version: str) -> Path:
    files = members(version)
    archive = out / NAME
    with (
        archive.open("xb") as raw,
        gzip.GzipFile(
            filename="", fileobj=raw, mode="wb", mtime=0, compresslevel=9
        ) as stream,
        tarfile.open(fileobj=stream, mode="w", format=tarfile.USTAR_FORMAT) as bundle,
    ):
        for name, data in files.items():
            entry = tarfile.TarInfo(name)
            entry.size = len(data)
            bundle.addfile(entry, BytesIO(data))
    return archive


def install(archive: Path, version: str, work: Path) -> Path:
    expected = members(version)
    with tarfile.open(archive, "r:gz") as bundle:
        if bundle.getnames() != list(expected):
            raise ValueError("Unexpected Unity archive members")
        for entry in bundle:
            if not entry.isfile() or entry.size != len(expected[entry.name]):
                raise ValueError("Invalid Unity archive entry")
            data = bundle.extractfile(entry).read()
            if data != expected[entry.name]:
                raise ValueError("Unity archive differs from its source")
            dest = work / entry.name
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as f:
                f.write(data)
    return work / "package"


def test(archive: Path, version: str, engine: str) -> None:
    import unity

    with TemporaryDirectory(prefix="Unity SDK ") as folder:
        work = Path(folder)
        package = install(archive, version, work)
        dotnet = unity.build(work, package)
        args = SimpleNamespace(scene=False, engine=engine)
        unity.postgres.disposable(partial(unity.verify, work, args, dotnet))
