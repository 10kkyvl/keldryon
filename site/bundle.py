"""Only public skill files and their license belong in the download."""

from pathlib import Path
import re
import sys
from zipfile import ZipFile, ZIP_DEFLATED

folder = Path("generated")
files = sys.argv[1:]
if not files or not all(
    re.fullmatch(r"skills/keldryon-[a-z-]+/SKILL.md", f) for f in files
):
    raise ValueError("Unexpected public skill path")
with ZipFile(folder / "skills.zip", "w", compression=ZIP_DEFLATED) as bundle:
    bundle.write("../LICENSE", "LICENSE")
    for path in files:
        bundle.write(folder / path, path.removeprefix("skills/"))
