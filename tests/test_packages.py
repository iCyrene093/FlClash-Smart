import hashlib
import json
import tempfile
import unittest
from pathlib import Path

from scripts.packages import expected, matrix, merge


class PackageTests(unittest.TestCase):
    def test_platforms_and_architectures(self):
        self.assertEqual(len(matrix("all")["include"]), 7)
        self.assertEqual(len(matrix("windows")["include"]), 2)
        self.assertEqual(matrix("windows", ["artifact-windows-arm64"])["include"][0]["arch"], "amd64")
        self.assertEqual(len(matrix("all", ["artifact-windows-arm64", "artifact-linux-arm64"])["include"]), 5)
        self.assertEqual(len(expected("0.9.6")), 15)
        self.assertIn("FlClash-0.9.6.1-linux-arm64.AppImage", expected("0.9.6.1"))

    def test_partial_merge_and_corrupt_artifact(self):
        version = "0.9.6"
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            previous, current = root / "previous", root / "new"
            for directory, android in [(previous, False), (current, True)]:
                directory.mkdir()
                entries = []
                for name in expected(version):
                    if ("-android-" in name) != android:
                        continue
                    data = name.encode()
                    (directory / name).write_bytes(data)
                    entries.append(dict(name=name, version=version, size=len(data), channel="stable",
                                        sha256=hashlib.sha256(data).hexdigest(), commit="abc"))
                (directory / "manifest.json").write_text(json.dumps(dict(artifacts=entries)))
            self.assertFalse(merge(version, "android", [current], root / "draft"))
            self.assertTrue(merge(version, "android", [current, previous], root / "full"))
            (current / entries[0]["name"]).write_bytes(b"truncated")
            with self.assertRaises(ValueError):
                merge(version, "android", [previous, current], root / "bad")
