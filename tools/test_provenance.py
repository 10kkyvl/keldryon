"""Regression controls for the source comparison. Uses only synthetic code."""

import hashlib
from io import BytesIO
import json
from pathlib import Path
import tarfile
from tempfile import TemporaryDirectory
import unittest

import provenance as review


class Comparison(unittest.TestCase):
    def test_boundary_at_every_alignment(self):
        for padding in range(20):
            code = [f"part{x}" for x in range(40)]
            baseline = review.Index()
            baseline.add("a", "prefix " * padding + " ".join(code))
            self.assertEqual(
                list(baseline.matches("else " + "();\n".join(code).upper())),
                [("a", padding, 1)],
            )
            self.assertEqual(list(baseline.matches(" ".join(code[1:]))), [])

    def test_licensed_text_and_binary(self):
        for value in (
            b"// Copy" + b"right (c) " + b"2025 Example",
            b"SPDX-" + b"License-Identifier: MIT",
            b"\x00",
        ):
            with self.assertRaisesRegex(ValueError, "Review"):
                review.project([("main.rs", value)])
        with self.assertRaisesRegex(ValueError, "No source text"):
            review.project([])

    def test_additional_match_in_reviewed_pair(self):
        platforms = (
            "android-arm64 darwin-arm64 darwin-x64 freebsd-x64 linux-arm-gnueabihf "
            "linux-arm64-gnu linux-arm64-musl linux-x64-gnu linux-x64-musl "
            "win32-arm64-msvc win32-x64-msvc"
        )
        metadata = "optionalDependencies " + " ".join(
            f"lightningcss-{name} 1.33.0" for name in platforms.split()
        )
        other = " ".join(f"word{n}" for n in range(40))
        local = review.Index()
        local.add("site/package-lock.json", "first " + metadata + " second " + other)
        peer = "sveltejs/kit/pnpm-lock.yaml"
        self.assertFalse(list(local.matches(metadata, peer)))
        self.assertTrue(list(local.matches(metadata, "other/pnpm-lock.yaml")))
        self.assertTrue(list(local.matches(metadata + " else " + other, peer)))
        self.assertTrue(list(local.matches("first " + metadata, peer)))

    def test_corrupt_or_empty_inputs_cannot_pass(self):
        self.assertTrue(review.references())
        data = " ".join(f"step_{n}" for n in range(50)).encode()
        index, _ = review.project([("local.go", data)])
        with TemporaryDirectory() as directory:
            path = Path(directory) / "peer.tar.gz"
            with tarfile.open(path, "w:gz") as tf:
                info = tarfile.TarInfo("upstream/main.go")
                info.size = len(data)
                tf.addfile(info, BytesIO(data))
            payload = [["main.go", hashlib.sha256(data).hexdigest()]]
            digest = hashlib.sha256(json.dumps(payload).encode()).hexdigest()
            count, hits = review.compare(index, "test/example", path, digest)
            self.assertEqual((count, hits), (1, [("local.go", 0, "main.go", 0)]))
            with self.assertRaisesRegex(ValueError, "digest"):
                review.compare(index, "test/example", path, "0" * 64)
            with self.assertRaises(FileNotFoundError):
                review.compare_all(index, Path(directory), False)


if __name__ == "__main__":
    unittest.main()
