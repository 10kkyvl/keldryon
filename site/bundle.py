"""Only public skill files and their license belong in the download."""

from pathlib import Path
import re
import sys
from zipfile import ZipFile, ZipInfo

folder = Path("generated")
if sys.argv[1] == "ru":
    folder /= "ru"
elif sys.argv[1] != "en":
    raise ValueError("Unknown language")
files = sys.argv[2:]
if not files or not all(
    re.fullmatch(r"skills/keldryon-[a-z-]+/SKILL.md", f) for f in files
):
    raise ValueError("Unexpected public skill path")
# A retry on a different runner must match the uploaded asset byte for byte.
with ZipFile(folder / "skills.zip", "w") as bundle:
    for path in ["LICENSE", *sorted(files)]:
        source = Path("../LICENSE") if path == "LICENSE" else folder / path
        info = ZipInfo(path.removeprefix("skills/"))
        info.create_system = 3
        info.external_attr = 0o100644 << 16
        bundle.writestr(info, source.read_bytes())
