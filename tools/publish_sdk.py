"""Attach tested SDKs to an existing release. Never replace assets or move tags."""

import argparse
from hashlib import sha256
import http.client
import json
import os
from pathlib import Path
import re

from sdk_release import REPO, CHECKSUMS, checksums, names, project_tag


def github(path, *, data=None, upload=None, allow_missing=False):
    # Do not forward credentials to redirects, arbitrary API hosts or build steps.
    host = "uploads.github.com" if upload is not None else "api.github.com"
    headers = {
        "Accept": "application/vnd.github+json",
        "Authorization": "Bearer " + os.environ["GH_TOKEN"],
        "User-Agent": "keldryon-sdk-release",
    }
    body = None
    if upload is not None:
        body = upload
        headers["Content-Type"] = "application/octet-stream"
    elif data is not None:
        body = json.dumps(data).encode()
        headers["Content-Type"] = "application/json"
    conn = http.client.HTTPSConnection(host, timeout=60)
    try:
        conn.request(
            "GET" if body is None else "POST", f"/repos/{REPO}/{path}", body, headers
        )
        reply = conn.getresponse()
        if allow_missing and reply.status == 404:
            return None
        if reply.status not in (200, 201):
            raise RuntimeError(f"GitHub {path} failed with HTTP {reply.status}")
        return json.loads(reply.read())
    finally:
        conn.close()


def publish(out: Path, tag: str, commit: str, release_id: str, api=github):
    if (
        tag != project_tag()
        or not re.fullmatch("[0-9a-f]{40}", commit)
        or not re.fullmatch("[1-9][0-9]*", release_id)
    ):
        raise ValueError("Release metadata does not match this build")
    order = [*names(tag), CHECKSUMS]
    if (
        sorted(p.name for p in out.iterdir()) != sorted(order)
        or (out / CHECKSUMS).is_symlink()
    ):
        raise ValueError("Unexpected release contents")
    if (out / CHECKSUMS).read_bytes() != checksums(out, tag):
        raise ValueError("Invalid checksums")
    blobs = {name: (out / name).read_bytes() for name in order}
    digests = {
        name: "sha256:" + sha256(data).hexdigest() for name, data in blobs.items()
    }

    release = f"releases/{release_id}"
    module_tag = f"sdk/go/{tag}"

    def target(name, missing_ok=False):
        ref = api("git/ref/tags/" + name, allow_missing=missing_ok)
        if ref is None:
            return None
        obj = ref["object"]
        # Git refs can point to an annotated tag instead of a commit.
        for _ in range(8):
            if obj["type"] == "commit":
                return obj["sha"]
            if obj["type"] != "tag":
                break
            obj = api("git/tags/" + obj["sha"])["object"]
        raise ValueError("Expected a tag pointing to a commit")

    def check_release():
        obj = api(release)
        if obj["tag_name"] != tag or obj["draft"] or obj.get("immutable"):
            raise ValueError(
                "Expected a published, mutable release with the requested tag"
            )
        if target(tag) != commit:
            raise ValueError("Release tag changed")

    def state():
        check_release()
        ref = target(module_tag, missing_ok=True)
        if ref is not None and ref != commit:
            raise ValueError("Go tag already points elsewhere")
        assets = set()
        page = 1
        while True:
            batch = api(f"{release}/assets?per_page=100&page={page}")
            for asset in batch:
                name = asset["name"]
                if name not in blobs:
                    continue
                if (
                    name in assets
                    or asset["state"] != "uploaded"
                    or asset["digest"] != digests[name]
                ):
                    raise ValueError(f"Refusing to replace {name}")
                assets.add(name)
            if len(batch) < 100:
                break
            page += 1
        return assets, ref is not None

    # Allow backfills for older commits on main without redeploying their site.
    if api(f"compare/{commit}...main")["merge_base_commit"]["sha"] != commit:
        raise ValueError("Release commit is outside main")
    assets, tagged = state()
    if CHECKSUMS in assets and (not tagged or assets != set(order)):
        raise ValueError(
            "Published release is incomplete. Inspect it before making changes."
        )
    for name in names(tag):
        if name not in assets:
            check_release()
            result = api(f"{release}/assets?name={name}", upload=blobs[name])
            if (
                result["name"] != name
                or result["digest"] != digests[name]
                or result["state"] != "uploaded"
            ):
                raise ValueError(f"Upload verification failed for {name}")
    assets, tagged = state()
    if not set(names(tag)) <= assets:
        raise ValueError("Incomplete SDK upload")
    if not tagged:
        api("git/refs", data={"ref": "refs/tags/" + module_tag, "sha": commit})
    # Only complete sets have a checksum marker. Re-read GitHub before and after.
    assets, tagged = state()
    if not tagged or not set(names(tag)) <= assets:
        raise ValueError("Incomplete SDK upload")
    if CHECKSUMS not in assets:
        api(f"{release}/assets?name={CHECKSUMS}", upload=blobs[CHECKSUMS])
    if state() != (set(order), True):
        raise ValueError("Incomplete release")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path)
    args = cli.parse_args()
    if (
        os.getenv("GITHUB_EVENT_NAME") != "release"
        or os.getenv("GITHUB_REPOSITORY") != REPO
        or os.getenv("GITHUB_REF") != "refs/tags/" + project_tag()
    ):
        cli.error("This entry point only runs on a Keldryon release")
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_bytes())
    if event["action"] != "published" or event["repository"]["full_name"] != REPO:
        cli.error("Expected a release publication event")
    publish(
        args.directory,
        event["release"]["tag_name"],
        os.environ["GITHUB_SHA"],
        str(event["release"]["id"]),
    )
    print("Verified SDK release", project_tag(), os.environ["GITHUB_SHA"])
