"""合成 HEVC 首帧记录，不依赖设备或媒体文件。"""
from contextlib import redirect_stdout
from io import StringIO
import json
from pathlib import Path
import unittest
from unittest.mock import patch

from hevc_startup import load_runs, main, paired_render_deltas, parse, report


def sample(render="190", *, suffixes=("", "-legacy")):
    lines = ["org.simplelive.player.HevcDeviceTest:"]
    for suffix in suffixes:
        for attempt in (1, 2):
            lines.append(
                f"SLHEVC hevc{suffix}.flv HEVC attempt={attempt} source=0 test HARDWARE "
                "first=201ms frames=31 drops=1 gate=20 audio=30/84/107 "
                "video=1/5/10/32/35/40/50/66/76/100/130/132/201 "
                f"skewUs=21000 earlyDrops=0 render={render}"
            )
        lines.append(".")
    footer = "OK (1 test)" if len(suffixes) == 1 else "OK (2 tests)"
    return "\n".join([*lines, "Time: 7.15", footer])


ENHANCED = sample(suffixes=("",))
LEGACY = sample(suffixes=("-legacy",))


def run_logs(*logs, isolated=True):
    paths = [Path(f"test-{n}.log") for n in range(len(logs))]
    with patch.object(Path, "read_bytes", side_effect=[s.encode() for s in logs]):
        return load_runs(paths, isolated=isolated)


class HevcStartupTest(unittest.TestCase):
    def test_groups_count_submissions_and_attempts_with_drops_separately(self):
        legacy = LEGACY.replace("drops=1", "drops=0").replace("frames=31 drops=0", "frames=80 drops=3", 1)
        stats = report(run_logs(legacy, ENHANCED.replace("render=190", "render=null", 1)))
        for group, frames, affected, drops, rendered in (
            (stats["all"], 173, 3, 5, 3),
            (stats["operations"]["open"], 111, 2, 4, 1),
            (stats["operations"]["resume"], 62, 1, 1, 2),
            (stats["cases"]["legacy_open"], 80, 1, 3, 1),
            (stats["cases"]["legacy_resume"], 31, 0, 0, 1),
        ):
            self.assertEqual(group["submitted_frames"], frames)
            self.assertEqual(group["attempts_with_drops"], affected)
            self.assertEqual(group["drops"], drops)
            self.assertEqual(group["ms"]["render"]["n"], rendered)
        self.assertIsNone(stats["cases"]["enhanced_open"]["ms"]["render"])

    def test_paired_deltas_match_round_sample_and_operation_not_file_order(self):
        def timed(raw, start, resume):
            return "\n".join(line.replace("render=190", f"render={start if 'attempt=1' in line else resume}")
                             for line in raw.splitlines())

        baseline = run_logs(timed(ENHANCED, 140, 160), timed(LEGACY, 180, 190),
                            timed(LEGACY, 170, 182), timed(ENHANCED, 162, 145))
        candidate = run_logs(timed(LEGACY, 170, 200), timed(ENHANCED, 140, 140),
                             timed(ENHANCED, 159, 145), timed(LEGACY, 174, 182))
        self.assertEqual(paired_render_deltas(baseline, candidate), {
            "open": dict(n=4, median_delta_ms=-1.5, faster=2, tied=1, slower=1),
            "resume": dict(n=4, median_delta_ms=0, faster=1, tied=2, slower=1),
        })

    def test_paired_deltas_reject_empty_unequal_or_incomplete_runs(self):
        good = run_logs(ENHANCED, LEGACY)
        missing = run_logs(ENHANCED, LEGACY.replace("render=190", "render=null", 1))
        incomplete = [parse(LEGACY, isolated=True)]
        for a, b in (([], []), (good, good * 2), (good * 2, good), (missing, good),
                     (good, missing), (good, incomplete), (incomplete, incomplete)):
            with self.assertRaises(ValueError):
                paired_render_deltas(a, b)

    def test_isolated_pairs_either_order_and_matches_default_results(self):
        runs = run_logs(LEGACY, ENHANCED, ENHANCED, LEGACY)
        self.assertEqual(len(runs), 2)
        self.assertEqual(report(runs), report(run_logs(sample(), sample(), isolated=False)))
        self.assertEqual(report(runs)["operations"]["resume"]["count"], 4)
        self.assertEqual(report(runs)["cases"]["enhanced_open"]["count"], 2)

    def test_per_operation_durations_are_subtracted_before_aggregation(self):
        raw = "\n".join(line.replace("35/40/50/66/76/100", "36/42/50/72/90/126")
                        if "attempt=2" in line else line for line in sample().splitlines())
        stats = report([parse(raw)])
        for phase, decode, setup, configure in (("open", 24, 31, 26), ("resume", 36, 36, 30)):
            section = stats["operations"][phase]
            self.assertEqual(section["count"], 2)
            self.assertEqual(section["ms"]["input_to_output"]["median"], decode)
            self.assertEqual(section["ms"]["create_to_start"]["median"], setup)
            self.assertEqual(section["ms"]["created_to_start"]["median"], configure)
        self.assertEqual(stats["all"]["ms"]["input_to_output"]["p95"], 36)
        self.assertEqual(stats["all"]["ms"]["input_to_output"]["median"], 30)

    def test_isolated_requires_valid_complete_files_in_each_adjacent_pair(self):
        for logs in ((), (ENHANCED,), (LEGACY, LEGACY), (LEGACY, ENHANCED, ENHANCED),
                     (ENHANCED, ENHANCED, LEGACY, LEGACY), (sample(), LEGACY),
                     (ENHANCED, LEGACY.replace("OK (1 test)", "OK (2 tests)")),
                     (ENHANCED, LEGACY.replace("HevcDeviceTest:", "OtherTest:")),
                     (ENHANCED, LEGACY + "\n" + LEGACY), (ENHANCED, LEGACY + "\nFAILURES!!!"),
                     (ENHANCED, LEGACY.replace("OK (1 test)", "FAILURES!!!\nOK (1 test)")),
                     (ENHANCED, LEGACY.replace("Time: 7.15", "OK (2 tests)")),
                     (ENHANCED, LEGACY.replace("attempt=2", "attempt=1"))):
            with self.subTest(files=len(logs)), self.assertRaises(ValueError):
                run_logs(*logs)
        with self.assertRaises(ValueError):
            run_logs(ENHANCED, LEGACY, isolated=False)
        with self.assertRaises(ValueError):
            report([parse(ENHANCED, isolated=True), parse(LEGACY, isolated=True)])

    def test_partial_files_cannot_complete_each_other(self):
        first = ENHANCED.splitlines()
        second = LEGACY.splitlines()
        first[2], second[2] = second[2], first[2]
        with self.assertRaises(ValueError):
            run_logs("\n".join(first), "\n".join(second))
        with self.assertRaises(ValueError):
            run_logs(ENHANCED.split("Time:")[0], LEGACY)
        with self.assertRaises(ValueError):
            run_logs(ENHANCED.replace("SLHEVC", "missing", 1), LEGACY)

    def test_rejects_reused_paths_even_across_pairs(self):
        a, b, c = map(Path, ("a.log", "b.log", "c.log"))
        for paths, isolated in [([a, b, c, a.absolute()], True), ([a, a], False)]:
            with patch.object(Path, "read_bytes") as read, self.assertRaises(ValueError):
                load_runs(paths, isolated=isolated)
            read.assert_not_called()

    def test_cli_accepts_utf16_and_utf8_bom_and_keeps_failed_output_empty(self):
        args = ["hevc_startup.py", "--isolated", "x.log", "y.log"]
        raw = [ENHANCED.encode("utf-16"), LEGACY.encode("utf-8-sig")]
        stream = StringIO()
        with patch("sys.argv", args), patch.object(Path, "read_bytes", side_effect=raw), redirect_stdout(stream):
            main()
        stats = json.loads(stream.getvalue())
        self.assertEqual(stats["mode"], "isolated")
        self.assertEqual(stats["all"]["count"], 4)
        stream = StringIO()
        with patch("sys.argv", args), patch.object(Path, "read_bytes", side_effect=[raw[0], OSError()]), \
                redirect_stdout(stream), self.assertRaises(SystemExit):
            main()
        self.assertEqual(stream.getvalue(), "")

    def test_keeps_missing_render_times_separate_from_callbacks(self):
        stats = report([parse(sample()), parse(sample("null"))])
        self.assertEqual(stats["cases"]["legacy_resume"]["ms"]["render"]["n"], 1)
        self.assertEqual(stats["all"]["ms"]["render"]["n"], 4)
        self.assertEqual(stats["all"]["ms"]["callback"]["n"], 8)
        self.assertEqual(stats["all"]["ms"]["schedule"]["median"], 30)
        self.assertEqual(stats["all"]["first_skew_us"]["p95"], 21000)
        self.assertEqual(stats["all"]["render_within_1s"], 4)
        self.assertEqual(stats["all"]["drops"], 8)
        self.assertEqual(stats["all"]["early_drops"], 0)
        self.assertIsNone(report([parse(sample("null"))])["all"]["ms"]["render"])

    def test_rejects_skips_duplicates_truncation_and_out_of_order_attempts(self):
        raw = sample()
        for text in (raw + "\n" + raw, raw.split("Time:")[0], raw.replace("-legacy", ""),
                     raw.replace("attempt=2", "attempt=1"), raw.replace("attempt=1", "attempt=2"),
                     raw.replace("SLHEVC", "missing", 1), raw.replace("source=0", "source=1")):
            with self.assertRaises(ValueError):
                parse(text)

    def test_rejects_impossible_times_or_counts(self):
        for old, new in (("first=201", "first=200"), ("gate=20", "gate=32"), ("30/84/107", "30/108/107"),
                         ("frames=31", "frames=29"), ("earlyDrops=0", "earlyDrops=2"), ("render=190", "render=202"),
                         ("render=190", "render=0"), ("130/132", "130/100"), ("76/100", "101/100")):
            with self.subTest(old=old), self.assertRaises(ValueError):
                parse(sample().replace(old, new, 1))


if __name__ == "__main__":
    unittest.main()
