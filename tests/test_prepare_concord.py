import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


class PrepareConcordTests(unittest.TestCase):
    def test_archive_inside_client_checkout(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            scripts = root / "scripts"
            scripts.mkdir()
            prepare = scripts / "prepare_concord.sh"
            shutil.copyfile(Path(__file__).resolve().parents[1] / "scripts" / prepare.name, prepare)
            (scripts / "smart_tables.py").write_text(
                "import pathlib, sys\npathlib.Path(sys.argv[2]).touch()\n"
            )
            (root / "concord/smart").mkdir(parents=True)
            (root / "concord/smart/model.rs").touch()
            (root / "concord/integration.patch").write_text(
                "diff --git a/Cargo.toml b/Cargo.toml\n--- a/Cargo.toml\n+++ b/Cargo.toml\n@@ -1 +1 @@\n-old\n+new\n"
            )
            (root / "component/smart/lightgbm").mkdir(parents=True)
            (root / "component/smart/lightgbm/lightgbm.go").touch()
            (root / "component/smart/target.go").touch()
            client = root / "client"
            core = client / "concord"
            (core / "crates/group/src/smart").mkdir(parents=True)
            subprocess.run(["git", "init", "-q", client], check=True)
            (client / "Cargo.toml").write_text("old\n")
            manifest = core / "Cargo.toml"
            manifest.write_text("old\n")
            subprocess.run(
                ["bash", prepare, core], check=True,
                env=dict(os.environ, SMART_SOURCE=str(root), SMART_COMMIT="a" * 40),
            )
            self.assertEqual(manifest.read_text(), "new\n")
            self.assertEqual((client / "Cargo.toml").read_text(), "old\n")
