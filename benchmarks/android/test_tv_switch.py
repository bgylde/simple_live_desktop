"""同页切台的离线合成报告。"""
import unittest

import tv_switch


def sample():
    def status(code):
        return [
            f"INSTRUMENTATION_STATUS: class={tv_switch.CASE}",
            f"INSTRUMENTATION_STATUS: test={tv_switch.METHOD}",
            "INSTRUMENTATION_STATUS: current=1", "INSTRUMENTATION_STATUS: numtests=1",
            f"INSTRUMENTATION_STATUS_CODE: {code}",
        ]

    lines = status(1)
    for message in ("0 MEDIA3 频道 1 会话 1 已释放解码器 0", "10 MEDIA3 频道 1 会话 11 已释放解码器 20",
                    "12 MEDIA3 频道 3 会话 13 已释放解码器 24", "结束，切台 12 次，归还 13 份票据，释放 26 个解码器"):
        lines += ["INSTRUMENTATION_STATUS: stream=", "TVSWITCH " + message, "INSTRUMENTATION_STATUS_CODE: 0"]
    return [*lines, *status(0), "INSTRUMENTATION_RESULT: stream=", "OK (1 test)", "INSTRUMENTATION_CODE: -1"]


class SwitchTest(unittest.TestCase):
    def test_checkpoints_and_last_close(self):
        self.assertEqual(tv_switch.verify(sample(), "Media3", 12), dict(
            backend="Media3", switches=12, sessions=13, returned_tickets=13, released_decoders=26, checkpoints=3))

    def test_do_not_count_other_runs_or_partial_logs(self):
        for args in ((sample(), "RustFLV", 12), (sample(), "Media3", 100), (sample()[:-1], "Media3", 12),
                     (sample()[:8] + sample()[11:], "Media3", 12), (sample() + sample(), "Media3", 12)):
            with self.assertRaises(ValueError):
                tv_switch.verify(*args)

    def test_mismatches(self):
        for before, after in (("频道 3", "频道 1"), ("会话 11", "会话 12"), ("归还 13", "归还 11"),
                              ("释放 26", "释放 24"), ("解码器 20", "解码器 19"), ("0 MEDIA3", "0 RUST_FLV"),
                              ("TVSWITCH 10", "TVSWITCH 0"), (tv_switch.METHOD, "anotherTest")):
            with self.subTest(before=before), self.assertRaises(ValueError):
                tv_switch.verify([s.replace(before, after) for s in sample()], "Media3", 12)


if __name__ == "__main__":
    unittest.main()
