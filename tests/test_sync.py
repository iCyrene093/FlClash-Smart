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

    def test_rust_port_update_with_unchanged_go_and_client(self):
        tag, sha = "v0.9.6", sync.SMART_BASELINE
        releases = [dict(tag_name=tag, body=f"<!-- smart: {tag} {sha} -->", draft=False)]
        change = sync.plan(releases, tag, sha, False)
        self.assertEqual(change["target_tag"], "v0.9.6.1")
        self.assertTrue(change["need_build"])
        self.assertFalse(change["existing"])
        releases.append(dict(tag_name="v0.9.6.1", body=change["marker"], draft=False))
        self.assertFalse(sync.plan(releases, tag, sha, False)["need_build"])
        with patch.object(sync, "PORT_REVISION", sync.PORT_REVISION + 1):
            self.assertEqual(sync.plan(releases, tag, sha, False)["target_tag"], "v0.9.6.2")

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

    def test_resume_requires_the_same_sources(self):
        sha = "b" * 40
        run = dict(head_repository={"full_name": "a/b"}, head_branch="main",
                   path=".github/workflows/sync-and-build.yml", status="completed",
                   event="workflow_dispatch", head_sha="c" * 40)
        artifacts = {"artifacts": [
            {"name": f"artifact-windows-amd64-v0.9.6-v0.9.6-{sha}", "expired": False},
            {"name": "artifact-linux-arm64", "expired": True},
        ]}
        with patch.dict(sync.os.environ, GITHUB_REPOSITORY="a/b", GITHUB_REF_NAME="main", GITHUB_SHA="d" * 40):
            for version, files, accepted in [
                ("v0.9.6", [], True),
                ("v0.9.6.1", [], False),
                ("v0.9.6", [{"filename": "concord/integration.patch"}], False),
            ]:
                with patch.object(sync, "api", side_effect=[run, dict(status="ahead", files=files), artifacts]):
                    if accepted:
                        self.assertEqual(sync.reusable_artifacts("123", "v0.9.6", sha, version),
                                         ["artifact-windows-amd64"])
                    else:
                        with self.assertRaises(ValueError):
                            sync.reusable_artifacts("123", "v0.9.6", sha, version)
