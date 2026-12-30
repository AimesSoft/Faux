"""检查逐帧对照脚本的判定逻辑，不执行 Lean。"""
from subprocess import CompletedProcess
import unittest

from emit_compare import allowed, compare_rejection, compare_snapshots


class LoadRejection(unittest.TestCase):
    expectation = {'reject': ['host.fox', 8, 'duplicate-impl']}
    rust = CompletedProcess([], 1, '', '/src/host.fox:8:12: 装载失败：实现冲突')
    lean = CompletedProcess([], 1, '', 'uncaught exception: 实现冲突')

    def test_matching_rules(self):
        status, _ = compare_rejection(self.expectation, self.rust, self.lean)
        self.assertIn(status, allowed)

    def test_wrong_location(self):
        for location in ['host.fox:7', 'other.fox:8']:
            with self.subTest(location=location):
                wrong = CompletedProcess([], 1, '', f'{location}:12: 装载失败：实现冲突')
                status, _ = compare_rejection(self.expectation, wrong, self.lean)
                self.assertNotIn(status, allowed)

    def test_both_loaders_must_reject_for_the_expected_reason(self):
        for code, message in [(1, '不满足接口约束'), (0, '实现冲突'), (-9, '实现冲突')]:
            with self.subTest(code=code):
                bad = CompletedProcess([], code, '', f'host.fox:8:12: {message}')
                for rust, lean in [(bad, self.lean), (self.rust, bad)]:
                    status, _ = compare_rejection(self.expectation, rust, lean)
                    self.assertNotIn(status, allowed)


class FailedSessionLoad(unittest.TestCase):
    def test_unchanged_snapshots_require_a_rejection_report(self):
        snapshots = [dict(fault=None, viewErrors=[])]
        for count in [0, 1, 2]:
            with self.subTest(reported=count):
                status, _ = compare_snapshots(snapshots, snapshots, rejected_loads=1,
                                              stderr='新会话加载失败：缺少文件\n' * count)
                self.assertEqual(status in allowed, count == 1)

    def test_missing_checkpoints(self):
        status, _ = compare_snapshots([], [])
        self.assertNotIn(status, allowed)


if __name__ == '__main__':
    unittest.main()
