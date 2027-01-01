"""Screen public text against pinned upstream sources, without uploading project files."""

import argparse
from collections import defaultdict
import hashlib
import json
from pathlib import Path
import re
import subprocess
import tarfile
import tempfile

from privacy import ROOT, safe_name, sources

# A review trigger, not a legal determination. A 40-word run necessarily
# contains a 21-word seed starting at a multiple of 20 in the first text.
RUN = 40
STRIDE = 20
SEED = RUN - STRIDE + 1
LIMIT = 8 * 1024**2
PINS = Path(__file__).with_name("upstreams.txt")
PIN_SHA256 = "9ffe06079ce6d7e138c2171c3cfb2a790a9747d9a11a94ad1eb1f05e6e7ab64c"
NOTICES = {
    "LICENSE",
    "sdk/unity/LICENSE.md",
    "addons/keldryon/LICENSE",
    "THIRD_PARTY_LICENSES.txt",
}
MARKER = re.compile(
    r"SPDX-License-Identifier\s*:|(?:copyright|\(c\)|©)\s+(?:\(c\)\s+)?\d{4}"
    r"|permission\s+is hereby granted|all rights\s+reserved|^[\s#/*-]*licensed under the"
    r"|(?:adapted|ported|copied|borrowed|modified) from\b",
    re.I,
)
EXTENSIONS = set(
    ".rs .go .cs .gd .lua .ts .mts .mjs .cjs .js .jsx .tsx .py .svelte .html "
    ".sql .css .md .c .h .cpp .swift .kt .sh .java .proto .rb .yaml .yml "
    ".markdown .mdx .rst .txt .t .script .tmpl .jinja .erb .bash .json .toml "
    ".tscn .godot .svg .csproj .s .mod .rockspec .conf .cmake .tex .cmd .bat".split()
)


def words(text):
    return re.findall(r"\w+", text.casefold())


# Only the normalized npm metadata runs reviewed against these specific files.
# They cover Vite peer requirements, lightningcss targets and shared Markdown dependencies.
LOCK_METADATA = {
    ("heroiclabs/nakama-js/package-lock.json",): {
        "2dfcf09eedfd4cd08edf6a7d862bc3844ada7688026be4a174ca87f7094adc77",
        "312b3efaf8160e4d08b52d7a863f133c1d9b2ca2818dfa4531f61a397be5e0ae",
        "4e42727954a1f574965630bc048a9912508266045ec4fc28088e96508a24824b",
        "6cab7f5c413dd22dc30b0418cc29f59d1150358f7b05825a8724f5aa40a2d8ff",
        "6d4d6488c177a5740fdac2c96c8655f1b9e921a2f02449151e03c38933c15ebb",
        "7c9fdf0699d2eabddb2fe98f09c72fdf7bfc6da103cfafa656c6e8258e78905e",
        "7f01ae3dbb79b7b70cc2bd43104bfeecc1d116ac8c427ae1dc67816d4080583f",
        "8091de2c100ce2cb419bef71010a5adb051c2720103b39912fdd8d3da907e116",
        "b68c7a624c0a5eb2f0306001dc9413332a96151b5979de2c6234c1927ad600d9",
        "bcbff72191e6e777809eb015e583cde0f8d57b585803b848aa1b10271a8f1f8e",
        "be199ae8b3f687b8e8071f399cd0a800b8a33741849ee8a6ba3365cab5cdf7af",
        "e7d52da48b346f2189e3e26bd9e772ac150e204803dbbd7826b8934fef8d1bab",
        "f0d82d7cadcd6373d25cc8cab54080abe0b95be508d7a27f96dd8260cf431588",
    },
    ("panva/oauth4webapi/package-lock.json", "panva/openid-client/package-lock.json"): {
        "4887551c14bb7cdfe099e2023dea923c1a3d01fefaddced7dc2d33164883fea5",
        "48d4bd9866de5d654877877a8cbcc5deeb64d749746562415dedf24cd7d6be6a",
        "7e4f4e049868a620f0e731e4148280af8fe72c96b88ef8ae444bc511d92407f2",
        "912aba5e353d8650a3f825ee93d43aac3adad30f5517b816723b8da4f63e3615",
        "9bbf17b4424728f6a195a23940d14928c67a49065df0f79fbfecfa9892f4da7c",
        "b8021772d9d9c450a7efa3a4bad70308a7162dcb4bf15dae3d43c96c34da774a",
    },
    ("sveltejs/kit/packages/kit/package.json",): {
        "92a2740b17b647152e737dc26cb38a15ed0743a2621c8ae5f571e5ffa94cab09",
    },
    ("sveltejs/kit/pnpm-lock.yaml", "colyseus/colyseus/pnpm-lock.yaml"): {
        "2a109bc3542dcb30f1d5aba3a539c819e7c76519a7d1a5c77ea0a73173ea0940",
        "d0a6014d8ebe6e7ad56e06e191172bdbe19896b15bb816c18d23334ce3e3f389",
    },
}


def reviewed_metadata(name, peer, local, remote, a, b):
    if name != "site/package-lock.json":
        return False
    accepted = next(
        (hashes for peers, hashes in LOCK_METADATA.items() if peer in peers), None
    )
    if not accepted:
        return False
    while a and b and local[a - 1] == remote[b - 1]:
        a -= 1
        b -= 1
    length = 0
    while (
        a + length < len(local)
        and b + length < len(remote)
        and local[a + length] == remote[b + length]
    ):
        length += 1
    digest = hashlib.sha256(" ".join(local[a : a + length]).encode()).hexdigest()
    return digest in accepted


class Index:
    def __init__(self):
        self.seeds = defaultdict(list)
        self.documents = {}

    def add(self, name, text):
        tokens = words(text)
        self.documents[name] = tokens
        for start in range(0, len(tokens) - SEED + 1, STRIDE):
            self.seeds[tuple(tokens[start : start + SEED])].append((name, start))

    def matches(self, text, peer=""):
        tokens = words(text)
        found = set()
        for pos in range(len(tokens) - SEED + 1):
            seed = tuple(tokens[pos : pos + SEED])
            for path, start in self.seeds.get(seed, ()):
                if path in found:
                    continue
                original = self.documents[path]
                # Check enough context on both sides, including the last
                # partial stride at EOF. Never match across file boundaries.
                before = 0
                while (
                    before < min(start, pos, STRIDE - 1)
                    and original[start - before - 1] == tokens[pos - before - 1]
                ):
                    before += 1
                if pos - before + RUN > len(tokens) or start - before + RUN > len(
                    original
                ):
                    continue
                if (
                    original[start - before : start - before + RUN]
                    == tokens[pos - before : pos - before + RUN]
                ):
                    if reviewed_metadata(path, peer, original, tokens, start, pos):
                        continue
                    found.add(path)
                    yield path, start - before, pos - before


def project(files):
    index = Index()
    checked = {}
    for path, data in files:
        if path in checked:
            raise ValueError("Duplicate input")
        checked[path] = hashlib.sha256(data).hexdigest()
        if len(data) > LIMIT or b"\x00" in data:
            raise ValueError(f"Review large or binary input {safe_name(path)}")
        if path in NOTICES:
            continue  # components.py checks these texts independently
        text = data.decode("utf-8")
        for line, body in enumerate(text.splitlines(), 1):
            if MARKER.search(body):
                raise ValueError(f"Review attribution in {safe_name(path)} line {line}")
        index.add(path, text)
    if not index.seeds:
        raise ValueError("No source text to compare")
    return index, checked


def references():
    manifest = PINS.read_text(encoding="utf-8")
    if hashlib.sha256(manifest.encode()).hexdigest() != PIN_SHA256:
        raise ValueError("Review the comparison set before changing its digest")
    rows = {}
    for line in manifest.splitlines():
        repo, revision, digest = line.split()
        if (
            not re.fullmatch(r"[\w-]+/[\w.-]+", repo, re.ASCII)
            or not re.fullmatch("[a-f0-9]{40}", revision)
            or not re.fullmatch("[a-f0-9]{64}", digest)
            or repo in rows
        ):
            raise ValueError("Invalid reference pin")
        rows[repo] = (revision, digest)
    if not rows:
        raise ValueError("Empty comparison set")
    return rows


def members(path):
    # No extraction and no execution. Bound archive work and hash the selected
    # files rather than depending on GitHub's gzip settings or entry timestamps.
    with tarfile.open(path, "r|gz") as archive:
        for i, member in enumerate(archive):
            if i >= 50000 or member.offset_data + member.size > 256 * 1024**2:
                raise ValueError("Reference archive exceeds review limits")
            name = Path(member.name)
            if member.isfile() and (
                name.suffix.lower() in EXTENSIONS
                or name.name
                in {"Dockerfile", "Makefile", "README", "build", "configure"}
            ):
                if member.size > LIMIT:
                    raise ValueError("Review large reference file")
                yield member.name.split("/", 1)[1], archive.extractfile(member).read()


def compare(index, repo, archive, expected):
    hashes = {}
    hits = []
    for path, data in members(archive):
        if path in hashes:
            raise ValueError("Duplicate reference entry")
        hashes[path] = hashlib.sha256(data).hexdigest()
        for name, a, b in index.matches(
            data.decode("utf-8", "replace"), f"{repo}/{path}"
        ):
            hits.append((safe_name(name), a, safe_name(path), b))
    digest = hashlib.sha256(json.dumps(sorted(hashes.items())).encode()).hexdigest()
    if not hashes or digest != expected:
        raise ValueError(f"Review upstream files and digest {digest}")
    return len(hashes), hits


def compare_all(index, directory, download):
    results = {}
    conflicts = 0
    for repo, (revision, digest) in references().items():
        path = directory / (repo.replace("/", "_") + ".tar.gz")
        if download:
            url = f"https://codeload.github.com/{repo}/tar.gz/{revision}"
            subprocess.run(
                [
                    "curl",
                    "-qfsS",
                    "--max-time",
                    "60",
                    "--max-filesize",
                    "35000000",
                    "--retry",
                    "2",
                    "--output",
                    str(path),
                    url,
                ],
                check=True,
                timeout=200,
            )
        count, hits = compare(index, repo, path, digest)
        results[repo] = {"revision": revision, "digest": digest, "files": count}
        print(f"{repo}: {count} reference files, {len(hits)} matches", flush=True)
        for name, a, other, b in hits[:20]:
            print(f"Review {name} word {a + 1} against {repo}/{other} word {b + 1}")
        conflicts += len(hits)
    if conflicts:
        raise ValueError(f"Review {conflicts} matching file pairs")
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument(
        "--compare", action="store_true", help="fetch pinned public references"
    )
    mode.add_argument(
        "--local", type=Path, help="use the same archives from a local directory"
    )
    parser.add_argument(
        "--report", type=Path, help="write evidence after a full comparison"
    )
    args = parser.parse_args()
    if args.report and not (args.compare or args.local):
        parser.error("A report requires a comparison")
    # privacy.sources includes both the Git index and working copies. Select
    # the current content for each path, including new, non-ignored sources.
    files = dict(sources(ROOT))
    index, checked = project(files.items())
    print(f"{len(checked)} inputs, {len(index.documents)} texts indexed")
    if args.compare or args.local:
        with tempfile.TemporaryDirectory() as work:
            results = compare_all(index, args.local or Path(work), args.compare)
        if args.report:
            report = {"minimum_words": RUN, "inputs": checked, "references": results}
            with args.report.open("x", encoding="utf-8") as out:
                json.dump(report, out, sort_keys=True, indent=2)
                out.write("\n")


if __name__ == "__main__":
    try:
        main()
    except (OSError, subprocess.SubprocessError, tarfile.TarError, ValueError) as error:
        raise SystemExit(f"Source review failed: {error}") from None
