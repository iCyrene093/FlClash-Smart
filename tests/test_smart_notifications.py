import json
import os
import unittest
from unittest.mock import patch

from scripts import notify_smart_changes as notify


class NotificationTests(unittest.TestCase):
    def test_source_scope(self):
        self.assertTrue(notify.watched('component/smart/lightgbm/lightgbm.go'))
        self.assertTrue(notify.watched('component/smart/stats.go'))
        self.assertTrue(notify.watched('tunnel/statistic/tracker.go'))
        self.assertTrue(notify.watched('component/slowdown/slowdown.go'))
        self.assertFalse(notify.watched('tunnel/statistic/tracker_test.go'))
        self.assertTrue(notify.watched('adapter/outboundgroup/smart.go'))
        self.assertFalse(notify.watched('component/smart/stats_test.go'))
        self.assertFalse(notify.watched('component/smart/README.md'))

    def run_notify(self, issues, files, sha='a' * 40):
        with patch.dict(os.environ, GITHUB_REPOSITORY='owner/repo', SMART_NOTIFY_USER='owner'), \
                patch.object(notify, 'smart_commit', return_value=sha), \
                patch.object(notify, 'changes', return_value=files) as changed, \
                patch.object(notify, 'gh', side_effect=[json.dumps(issues), 'issue-url']) as gh:
            notify.main()
            return changed, gh

    def test_closed_issue_deduplicates_same_revision(self):
        issue = dict(user={'login': 'github-actions[bot]'}, state='closed',
                     body=f'<!-- concord-smart-review-iCyrene093: {"a" * 40} -->')
        changed, gh = self.run_notify([issue], ['component/smart/stats.go'])
        changed.assert_not_called()
        self.assertEqual(gh.call_count, 1)

    def test_no_relevant_changes_does_not_notify(self):
        changed, gh = self.run_notify([], [])
        changed.assert_called_once_with(notify.BASELINE, 'a' * 40)
        self.assertEqual(gh.call_count, 1)

    def test_new_revision_uses_previous_notification(self):
        issue = dict(user={'login': 'owner'}, body=f'<!-- concord-smart-review-iCyrene093: {"b" * 40} -->')
        changed, gh = self.run_notify([issue], ['component/smart/stats.go'])
        changed.assert_called_once_with('b' * 40, 'a' * 40)
        self.assertEqual(gh.call_args.args[:2], ('issue', 'create'))

    def test_untrusted_issue_cannot_advance_baseline(self):
        issue = dict(user={'login': 'visitor'}, body=f'<!-- concord-smart-review-iCyrene093: {"b" * 40} -->')
        changed, gh = self.run_notify([issue], ['component/smart/stats.go'])
        changed.assert_called_once_with(notify.BASELINE, 'a' * 40)
        self.assertEqual(gh.call_count, 2)
