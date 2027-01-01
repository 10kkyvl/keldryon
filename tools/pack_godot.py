"""Keep the GodotEnv subfolder and the release ZIP identical."""

from pathlib import Path
import shutil
import subprocess
from tempfile import TemporaryDirectory
from zipfile import ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]
ADDON = ROOT / "addons/keldryon"


def _read(path: Path) -> bytes:
    if path.resolve() != path or not path.is_file():
        raise SystemExit(f"Missing or unsafe Godot file: {path.relative_to(ROOT)}")
    return path.read_bytes()


def outputs(models: bytes) -> dict[Path, bytes]:
    """Use the freshly generated RPC models even on the first generation."""
    files = {
        ADDON / "LICENSE": _read(ROOT / "LICENSE"),
        ADDON / "operations.gd": models,
    }
    for name in ("client.gd", "guest.gd", "rotation.gd", "arena.gd"):
        files[ADDON / name] = _read(ROOT / "sdk" / name)
    # GodotEnv copies the whole directory, including any unlisted files.
    if ADDON.resolve() != ADDON or (ADDON.exists() and not ADDON.is_dir()):
        raise SystemExit("Unsafe Godot add-on directory")
    if ADDON.exists() and set(ADDON.iterdir()) - files.keys():
        raise SystemExit("Unexpected files in addons/keldryon")
    return files


def _members() -> dict[str, bytes]:
    files = outputs(_read(ROOT / "sdk/operations.gd"))
    for path, data in files.items():
        if _read(path) != data:
            raise SystemExit(f"Godot drift in {path.name}. Run python3 sdk/generate.py")
    return {path.relative_to(ROOT).as_posix(): files[path] for path in sorted(files)}


def build(out: Path, version: str) -> Path:
    if __package__:
        from .privacy import scan
    else:
        from privacy import scan

    members = _members()
    for name, data in members.items():
        if any(scan(name, data)):
            raise SystemExit(f"Unexpected data in {name}")
    archive = out / "keldryon-godot.zip"
    with ZipFile(archive, "x") as bundle:
        bundle.comment = f"Keldryon Godot SDK v{version}".encode("ascii")
        for name, data in members.items():
            info = ZipInfo(name)  # Fixed timestamp and no host-dependent compression.
            info.create_system = 3
            info.external_attr = 0o100644 << 16
            bundle.writestr(info, data)
    return archive


SMOKE = """extends SceneTree

const Client = preload("res://addons/keldryon/operations.gd")
const Guest = preload("res://addons/keldryon/guest.gd")
const Rotation = preload("res://addons/keldryon/rotation.gd")

func _initialize() -> void:
    run.call_deferred()

func run() -> void:
    var port := OS.get_environment("PORT").to_int()
    var client := Client.new(port)
    var guest := Guest.new()
    root.add_child(client)
    root.add_child(guest)
    root.add_child(Rotation.new(port))
    var reply := await client.rpc_auth_register({"name": "addon_test"})
    if reply == {"status": 503, "error": "database_disabled"} and await exchange(guest, port):
        print("addon=ok")
    guest.close()
    quit()

func exchange(guest: Guest, port: int) -> bool:
    if (await guest.open(port)).get("event") != "hello":
        return false
    if guest.create() != OK or (await guest.next()).get("event") != "joined":
        return false
    var echo := {"event": "message", "room": guest.room, "from": guest.id, "text": "hi"}
    return guest.say(guest.room, "hi") == OK and await guest.next() == echo
"""


def test(archive: Path, engine: str, edge=False) -> None:
    import alpha
    import arena_clients

    binary = shutil.which(engine)
    if not binary:
        raise SystemExit("Godot not found. Use --engine PATH.")
    members = _members()
    with TemporaryDirectory(prefix="Godot SDK ") as folder:
        project = Path(folder)
        with ZipFile(archive) as bundle:
            if bundle.namelist() != list(members) or any(
                bundle.read(name) != data for name, data in members.items()
            ):
                raise SystemExit("Unexpected Godot archive contents")
            bundle.extractall(project)
        (project / "project.godot").write_text("config_version=5\n")
        (project / "main.gd").write_text(SMOKE)
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            result = subprocess.run(
                [Path(binary).resolve(), "--headless", "--script", "res://main.gd"],
                cwd=project,
                env={"HOME": folder, "PORT": str(port)},
                capture_output=True,
                timeout=25,
            )
        if (
            result.returncode
            or result.stderr
            or b"addon=ok" not in result.stdout.splitlines()
        ):
            raise SystemExit("Godot add-on failed its RPC or guest room check")
        script = (
            (ROOT / "sdk/examples/resume.gd")
            .read_text()
            .replace('"res://guest.gd"', '"res://addons/keldryon/guest.gd"')
        )
        (project / "main.gd").write_text(script)
        with alpha.start({"KELDRYON_PORT": "0"}) as (port, _, _):
            result = subprocess.run(
                [Path(binary).resolve(), "--headless", "--script", "res://main.gd"],
                cwd=project,
                env={"HOME": folder, "PORT": str(port)},
                capture_output=True,
                check=True,
                timeout=30,
            )
            if result.stderr or b"resume=ok" not in result.stdout.splitlines():
                raise SystemExit("Installed Godot room recovery failed")

        script = (
            (ROOT / "sdk/examples/arena.gd")
            .read_text()
            .replace('"res://', '"res://addons/keldryon/')
        )
        (project / "main.gd").write_text(script)
        arena_clients.installed(
            {
                "godot": (
                    project,
                    [Path(binary).resolve(), "--headless", "--script", "res://main.gd"],
                )
            }
        )

        if edge:
            from edge import installed

            script = (
                (ROOT / "sdk/examples/edge.gd")
                .read_text()
                .replace('"res://', '"res://addons/keldryon/')
            )
            (project / "main.gd").write_text(script)
            installed(
                {
                    "godot": (
                        project,
                        [
                            Path(binary).resolve(),
                            "--headless",
                            "--script",
                            "res://main.gd",
                        ],
                    )
                }
            )
