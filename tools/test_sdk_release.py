"""Exercise the GitHub publish sequence without a token or any network calls."""

from hashlib import sha256
import json
from pathlib import Path
import tarfile
import tempfile
import unittest

import pack_unity
from publish_sdk import publish
from sdk_release import CHECKSUMS, checksums, names, project_tag


class Repository:
    def __init__(self, tag, commit):
        self.release = {"tag_name": tag, "draft": False, "immutable": False}
        self.commit = self.base = commit
        self.ref = None
        self.uploads = {}
        self.writes = []

    def __call__(self, path, *, data=None, upload=None, allow_missing=False):
        if path == f"compare/{COMMIT}...main":
            return {"merge_base_commit": {"sha": self.base}}
        if path == "releases/123":
            return self.release
        if path == "git/ref/tags/" + TAG:
            return {"object": {"type": "commit", "sha": self.commit}}
        if path == "git/tags/" + "c" * 40:
            return {"object": {"type": "commit", "sha": COMMIT}}
        if path == "git/ref/tags/sdk/go/" + TAG and allow_missing:
            return self.ref
        if path == "git/refs" and data == {
            "ref": "refs/tags/sdk/go/" + TAG,
            "sha": COMMIT,
        }:
            if self.ref is not None:
                raise AssertionError("Second tag write")
            self.ref = {"object": {"type": "commit", "sha": COMMIT}}
            self.writes.append("tag")
            return self.ref
        if path == "releases/123/assets?per_page=100&page=1":
            return [{"name": f"other-{i}"} for i in range(100)]
        if path == "releases/123/assets?per_page=100&page=2":
            return list(self.uploads.values())
        if path.startswith("releases/123/assets?name=") and upload is not None:
            name = path.split("=")[1]
            if name in self.uploads:
                raise AssertionError("Second upload")
            self.writes.append(name)
            self.uploads[name] = {
                "name": name,
                "state": "uploaded",
                "digest": "sha256:" + sha256(upload).hexdigest(),
            }
            return self.uploads[name]
        raise AssertionError(path)


TAG = project_tag()
COMMIT = "a" * 40


class ReleaseTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.out = Path(temp.name)
        for name in names(TAG):
            (self.out / name).write_bytes(name.encode())
        (self.out / CHECKSUMS).write_bytes(checksums(self.out, TAG))
        self.api = Repository(TAG, COMMIT)

    def ship(self, api=None):
        publish(self.out, TAG, COMMIT, "123", api or self.api)

    def test_lost_response_and_complete_replay(self):
        expected = [*names(TAG), "tag", CHECKSUMS]
        for stop in [
            2,
            expected.index("keldryon-unity.tgz") + 1,
            len(expected) - 1,
            len(expected),
        ]:
            self.api = Repository(TAG, COMMIT)

            def interrupted(*args, **kwargs):
                result = self.api(*args, **kwargs)
                if len(self.api.writes) == stop:
                    raise TimeoutError
                return result

            with self.assertRaises(TimeoutError):
                self.ship(interrupted)
            self.assertEqual(self.api.writes, expected[:stop])
            self.ship()
            self.ship()
            self.assertEqual(self.api.writes, expected)

    def test_missing_unity_package_blocks_all_writes(self):
        (self.out / "keldryon-unity.tgz").unlink()
        with self.assertRaises(ValueError):
            self.ship()
        self.assertEqual(self.api.writes, [])

    def test_unity_release_contents(self):
        version = "1.2.3-rc.1"
        for folder in ("a", "b"):
            (self.out / folder).mkdir()
            archive = pack_unity.build(self.out / folder, version)
        self.assertEqual(
            archive.read_bytes(), (self.out / "a" / pack_unity.NAME).read_bytes()
        )
        installed = pack_unity.install(archive, version, self.out / "project")
        manifest = json.loads((installed / "package.json").read_bytes())
        self.assertEqual(manifest["version"], version)
        self.assertEqual(manifest["name"], "dev.keldryon.client")
        self.assertTrue((installed / "Runtime/Operations.cs").is_file())
        self.assertTrue((installed / "Samples~/Sparks/SparksScene.cs").is_file())
        self.assertFalse((installed / "Tests~").exists())
        self.assertFalse(list(installed.rglob("*.dll")))
        with self.assertRaisesRegex(ValueError, "Unity archive"):
            pack_unity.install(archive, "1.2.3", self.out / "other")
        with tarfile.open(archive, "w:gz") as bundle:
            bundle.addfile(tarfile.TarInfo("package/extra"))
        with self.assertRaisesRegex(ValueError, "archive members"):
            pack_unity.install(archive, version, self.out / "other")

    def test_preflight_conflicts_have_no_writes(self):
        for key in (
            "draft",
            "immutable",
            "tag_name",
            "commit",
            "base",
            "ref",
            "asset",
            "marker",
        ):
            with self.subTest(key=key):
                self.api = Repository(TAG, COMMIT)
                if key in self.api.release:
                    self.api.release[key] = True
                elif key == "ref":
                    self.api.ref = {"object": {"type": "commit", "sha": "b" * 40}}
                elif key in ("asset", "marker"):
                    name = CHECKSUMS if key == "marker" else names(TAG)[-1]
                    blob = (
                        (self.out / name).read_bytes() if key == "marker" else b"other"
                    )
                    self.api("releases/123/assets?name=" + name, upload=blob)
                    self.api.writes.clear()
                else:
                    setattr(self.api, key, "b" * 40)
                with self.assertRaises(ValueError):
                    self.ship()
                self.assertEqual(self.api.writes, [])

    def test_annotated_go_tag(self):
        self.api.ref = {"object": {"type": "tag", "sha": "c" * 40}}

        def wrong_target(path, **kwargs):
            if path.startswith("git/tags/"):
                return {"object": {"type": "commit", "sha": "d" * 40}}
            return self.api(path, **kwargs)

        with self.assertRaisesRegex(ValueError, "elsewhere"):
            self.ship(wrong_target)
        self.assertEqual(self.api.writes, [])
        self.ship()
        self.assertEqual(self.api.writes, [*names(TAG), CHECKSUMS])

    def test_moved_release_tag_stops_subsequent_writes(self):
        for count in [1, len(names(TAG))]:
            self.api = Repository(TAG, COMMIT)

            def moved(*args, **kwargs):
                result = self.api(*args, **kwargs)
                if len(self.api.writes) == count:
                    self.api.commit = "b" * 40
                return result

            with self.assertRaisesRegex(ValueError, "tag changed"):
                self.ship(moved)
            self.assertEqual(self.api.writes, names(TAG)[:count])

    def test_incomplete_upload_cannot_finish(self):
        def missing(*args, **kwargs):
            result = self.api(*args, **kwargs)
            if "tag" in self.api.writes:
                self.api.uploads.pop(names(TAG)[0], None)
            return result

        with self.assertRaisesRegex(ValueError, "Incomplete SDK"):
            self.ship(missing)
        self.assertNotIn(CHECKSUMS, self.api.writes)

    def test_build_conflicts_have_no_writes(self):
        with self.assertRaisesRegex(ValueError, "metadata"):
            publish(self.out, "v9.0.0", COMMIT, "123", self.api)
        extra = self.out / "extra"
        extra.write_bytes(b"unexpected")
        with self.assertRaisesRegex(ValueError, "contents"):
            self.ship()
        extra.unlink()
        (self.out / names(TAG)[0]).write_bytes(b"changed")
        with self.assertRaisesRegex(ValueError, "checksums"):
            self.ship()
        self.assertEqual(self.api.writes, [])


if __name__ == "__main__":
    unittest.main()
