import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

from scripts import check_upstream as sync
from scripts import patch_source


class SyncTests(unittest.TestCase):
    def test_client_selection(self):
        releases = [
            dict(tag_name="v0.9.7", draft=False, prerelease=True),
            dict(tag_name="v0.9.6", draft=False, prerelease=False),
            dict(tag_name="v0.9.5", draft=False, prerelease=False),
        ]
        with patch.object(sync, "api", side_effect=[
            releases, {"tree": [{"path": "concord", "type": "commit"}]}, {"tree": [{"path": "core", "type": "tree"}]},
        ]):
            self.assertEqual(sync.client_release(), "v0.9.6")

    def test_smart_release_tag(self):
        sha = "a" * 40
        with patch.object(sync, "api", return_value={"object": {"type": "commit", "sha": sha}}) as api:
            self.assertEqual(sync.smart_commit(), sha)
            api.assert_called_once_with("vernesong/mihomo/git/ref/tags/Prerelease-Alpha")
        with patch.object(sync, "api", return_value={"object": {"type": "commit", "sha": "invalid"}}):
            with self.assertRaises(ValueError):
                sync.smart_commit()

    def test_daily_and_manual_builds(self):
        client, sha = "v0.9.5", "a" * 40
        legacy = [{"tag_name": "v0.9.2-smart-77af480"}]
        initial = sync.plan(legacy, client, sha, False)
        self.assertTrue(initial["need_build"])
        self.assertEqual(initial["target_tag"], client)
        releases = [dict(tag_name=client, body=initial["marker"], draft=False)]
        self.assertFalse(sync.plan(releases, client, sha, False)["need_build"])
        forced = sync.plan(releases, client, sha, True)
        self.assertTrue(forced["need_build"])
        self.assertEqual(forced["target_tag"], client)

        # New cores advance numerically, independent of release order or SHA.
        for i in range(1, 12):
            sha = f"{i:040x}"
            changed = sync.plan(releases, client, sha, False)
            self.assertTrue(changed["need_build"])
            self.assertEqual(changed["target_tag"], f"{client}.{i}")
            releases.append(dict(tag_name=changed["target_tag"], body=changed["marker"], draft=False))
        self.assertFalse(sync.plan(releases, client, sha, False)["need_build"])
        for commit in (sha, "0" * 40):
            new_client = sync.plan(releases, "v0.9.7", commit, False)
            self.assertTrue(new_client["need_build"])
            self.assertEqual(new_client["target_tag"], "v0.9.7")
        releases.reverse()
        releases[0]["draft"] = True
        retry = sync.plan(releases, client, sha, False)
        self.assertTrue(retry["need_build"])
        self.assertTrue(retry["existing"])
        self.assertEqual(retry["target_tag"], "v0.9.5.11")

    def test_source_patch(self):
        with tempfile.TemporaryDirectory() as root:
            constant = Path(root, "lib/common/constant.dart")
            constant.parent.mkdir(parents=True)
            for owner in ["chen08209", "concord-net"]:
                constant.write_text(f'const repository = "{owner}/FlClash";\n')
                patch_source.patch_constant_dart(root, "owner/Smart")
                self.assertEqual(constant.read_text(), "const repository = 'owner/Smart';\n")
            constant.write_text("const renamed = '';")
            with self.assertRaises(ValueError):
                patch_source.patch_constant_dart(root, "owner/Smart")
            with self.assertRaises(ValueError):
                patch_source.patch_version(root, "v0.9.2-smart-77af480")
