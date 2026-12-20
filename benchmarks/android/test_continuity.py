"""只用内存中的模拟诊断和内存计数，不启动 adb。"""
from argparse import Namespace
from contextlib import redirect_stdout
from io import BytesIO, StringIO
import json
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import continuity
from continuity import PlaybackReport, first_delay, pss_coverage, summarize, timed_memory, window_samples


def metrics(backend="RUST_FLV"):
    reference = backend == "MEDIA3"
    return dict(version=1, profile="1080p60", backend=backend, input_sha256="a" * 64, session=1,
                attempt=1, source_index=0, width=1920, height=1080, packet_fps=60.0,
                video_decoder="test.video", audio_decoder="test.audio", first_keyframe_ms=50,
                first_submit_ms=171, first_render_ms=None, first_callback_ms=180, warmup_ms=10_200,
                start_ms=120_000, end_ms=150_000, elapsed_ms=30_000, samples=30, submitted=1770,
                submitted_per_s=59, max_abs_skew_ms=None if reference else 12,
                late_drops=None if reference else 30, late_drop_ratio=None if reference else 30 / 1800,
                decoder_drops=22 if reference else None, opened=1, released=1)


def metrics_v2(backend="RUST_FLV"):
    # 样本起点在首轮第 600 号帧，终点在第四轮第 242 号帧，和墙钟 30 秒不对齐。
    window = dict(cycle_ms=12_032, frames_per_cycle=720,
                  start_pts_us=10_000_000, end_pts_us=3 * 12_032_000 + 4_033_000,
                  start_frame_index=600, end_frame_index=3 * 720 + 242,
                  expected_frames=1802, late_drop_expected_ratio=30 / 1802)
    if backend == "MEDIA3":
        window = dict.fromkeys(window)
    return dict(metrics(backend), version=2, **window)


def report(raw, backend="RUST_FLV", end="OK (1 test)", *, earlier="", final=None):
    args = Namespace(backend=backend, profile="1080p60", seconds=30, warmup=10)
    summary = "丢帧 22 调度差绝对峰值 未知" if backend == "MEDIA3" else "丢帧 30 调度差绝对峰值 12ms"
    if final is None:
        final = f"30000ms 采样 30 提交 1770 {summary}"
    text = f"""
SLPLAY WINDOW {backend} 120000
{earlier}
SLPLAY {backend} {final}
SLPLAY {backend} 30000ms 采样 30 提交 1770 {summary} discard-this-line
SLPLAY METRICS {json.dumps(raw)}
{end}
"""
    result = PlaybackReport(backend)
    result.read(BytesIO(text.replace("\n", "\r\n").encode("utf-8")))
    return result, args


class ContinuityTest(unittest.TestCase):
    def test_memory_slope_uses_device_seconds_and_ignores_missing_categories(self):
        rows = [
            dict(elapsed_s=t, total=1000 + 2 * t, native=500 - t if t != 28 else None,
                 java=120 if t < 30 else None, graphics=None)
            for t in (14, 28, 52, 84)
        ]
        result = summarize(rows, elapsed_ms=100_300, seconds=100, interval=25)
        self.assertEqual(120, result["total"]["slope_kib_per_min"])
        self.assertEqual(-60, result["native"]["slope_kib_per_min"])
        self.assertIsNone(result["java"]["slope_kib_per_min"])
        self.assertNotIn("graphics", result)
        self.assertIsNone(summarize([rows[0]] * 3)["total"]["slope_kib_per_min"])

    def test_long_run_measures_edges_and_abnormal_internal_gaps_per_category(self):
        rows = [
            dict(elapsed_s=t, total=1000 + t, java=None if t in (300, 310) else 400 + t,
                 native=300 if t > 20 else None, graphics=100 if t < 580 else None)
            for t in range(10, 600, 10)
        ]
        result = summarize(rows, elapsed_ms=600_450, seconds=600, interval=10)
        self.assertTrue(result["total"]["coverage"]["ok"])
        self.assertEqual([20, 20, 19], result["total"]["coverage"]["section_samples"])
        self.assertEqual(60, result["total"]["slope_kib_per_min"])
        for key, gap in (("java", 30), ("native", 30), ("graphics", 30.45)):
            item = result[key]
            self.assertFalse(item["coverage"]["ok"])
            self.assertEqual(gap, item["coverage"]["max_gap_s"])
            self.assertEqual(25, item["coverage"]["gap_limit_s"])
            self.assertIsNone(item["slope_kib_per_min"])
            self.assertEqual(57, item["samples"])
            self.assertGreater(item["median"], 0)

    def test_long_run_requires_all_thirds_and_sufficient_density(self):
        # 三点、间隔合格，但没有中段读数。
        coverage = pss_coverage([195, 401, 530], 600_000, 600, 180)
        self.assertEqual([1, 0, 2], coverage["section_samples"])
        self.assertFalse(coverage["ok"])
        early = pss_coverage([10, 20, 30], 600_000, 600, 10)
        self.assertFalse(early["ok"])
        sparse = pss_coverage(range(20, 600, 20), 600_000, 600, 10)
        self.assertEqual(45, sparse["minimum"])
        self.assertFalse(sparse["ok"])
        one_missing = [t for t in range(10, 600, 10) if t != 290]
        self.assertTrue(pss_coverage(one_missing, 600_000, 600, 10)["ok"])
        self.assertFalse(pss_coverage([0, 20, 20, 50], 60_000, 60, 15)["ok"])

    def test_short_check_and_coarsest_supported_long_interval(self):
        self.assertEqual(10, first_delay(30, 10))
        short = pss_coverage([10, 20], 30_800, 30, 10)
        self.assertTrue(short["ok"])
        self.assertEqual(2, short["minimum"])
        self.assertFalse(pss_coverage([10, 12], 30_800, 30, 10)["ok"])
        self.assertEqual(100, first_delay(600, 200))
        coarse = pss_coverage([100, 300, 500], 600_200, 600, 200)
        self.assertTrue(coarse["ok"])
        self.assertEqual(3, coarse["planned"])

    def test_failure_keeps_only_a_fixed_category_and_invalidates_partial_output(self):
        parsed, args = report(metrics())
        message = "java.lang.IllegalStateException: 稳态播放被打断，BUFFERING discard-this-line"
        parsed.read(BytesIO(message.encode()))
        self.assertEqual("buffering", parsed.failure)
        self.assertIsNone(parsed.verified(args))
        self.assertNotIn("discard-this-line", str(vars(parsed)))

    def run_mock_cli(self, partial=False, *, fault=None):
        cleanup = []

        class Runner:
            now = 0
            returncode = None
            stdout = BytesIO(b"diagnostic-not-for-export\n" if fault == "start_timeout" else (
                "diagnostic-not-for-export\nSLPLAY WINDOW RUST_FLV 120000\n"
                "SLPLAY RUST_FLV 30000ms 采样 30 提交 1770 丢帧 30 调度差绝对峰值 12ms\n"
                f"SLPLAY METRICS {json.dumps(metrics())}\nOK (1 test)\n"
            ).encode())

            def __enter__(self):
                return self

            def __exit__(self, *args):
                return False

            def poll(self):
                if fault == "start_timeout":
                    self.now = 100_000  # 超过 12 小时长测的主机期限，尚未收到 WINDOW。
                return self.returncode

            def terminate(self):
                self.returncode = -15

            def wait(self, timeout=None):
                if self.returncode is not None:
                    return self.returncode
                if fault == "interrupt" and self.now >= 5:
                    raise KeyboardInterrupt("private-interruption")
                self.now += timeout
                if self.now <= 30:
                    raise subprocess.TimeoutExpired("simulation", timeout)
                if fault == "end_timeout":
                    self.now += 1
                    raise subprocess.TimeoutExpired("private-wait", timeout)
                self.returncode = 7 if fault == "exit" else 0
                return self.returncode

        job = Runner()

        def shell(cmd, **kwargs):
            if "getprop" in cmd:
                return Namespace(stdout=b"34")
            if "pm" in cmd:
                return Namespace(stdout=b"package:simulated")
            if "force-stop" in cmd:
                cleanup.append(cmd[-3:])
                if fault == "interrupt":
                    raise subprocess.TimeoutExpired("private-cleanup", timeout=10)
                return Namespace(stdout=b"")
            self.assertIn("dumpsys meminfo", cmd[-1])
            if partial and job.now == 20:
                raise subprocess.TimeoutExpired("simulation", timeout=15)
            if partial and job.now == 25:
                raise subprocess.CalledProcessError(1, "simulation")
            timestamp = 120 + job.now
            return Namespace(stdout=(
                f"{timestamp:.2f} 300.00\nTOTAL PSS: 1000\n{timestamp + 0.02:.2f} 300.20\n"
            ).encode())

        seconds = "43200" if fault == "start_timeout" else "30"
        argv = ["continuity.py", "--serial", "local-device", "--profile", "1080p60",
                "--backend", "RUST_FLV", "--seconds", seconds, "--warmup", "10", "--interval", "5"]
        (continuity.ROOT / "target").mkdir(exist_ok=True)
        with (TemporaryDirectory(dir=continuity.ROOT / "target") as root,
              patch.object(continuity, "ROOT", Path(root)),
              patch.object(continuity, "time", Namespace(monotonic=lambda: job.now)),
              patch.object(subprocess, "run", side_effect=shell),
              patch.object(subprocess, "Popen", return_value=job) as instrument,
              patch("sys.argv", argv), redirect_stdout(StringIO())):
            if fault == "interrupt":
                with self.assertRaises(KeyboardInterrupt):
                    continuity.main()
                self.assertIn(["am", "force-stop", continuity.PACKAGE], cleanup)
            elif fault:
                with self.assertRaises(SystemExit) as caught:
                    continuity.main()
                self.assertNotIn(caught.exception.code, (None, 0))
            elif partial:
                with self.assertRaisesRegex(SystemExit, "insufficient_pss"):
                    continuity.main()
            else:
                continuity.main()
            cmd = instrument.call_args.args[0]
            self.assertEqual("10", cmd[cmd.index("matrixWarmup") + 1])
            path, = Path(root).rglob("*.json")
            output = path.read_text(encoding="utf-8")
        for private in ("diagnostic-not-for-export", "local-device", "private-", "KeyboardInterrupt",
                        "TimeoutError", "等待正式采样窗口超时", "等待仪器测试超时"):
            self.assertNotIn(private, output)
        return json.loads(output)

    def assert_failed_cli(self, fault, failure):
        result = self.run_mock_cli(fault=fault)
        self.assertEqual(failure, result["failure"])
        self.assertIs(result["playback_ok"], False)
        self.assertIs(result["pss_ok"], False)
        self.assertEqual([], result["samples_kib"])
        self.assertIsNone(result["metrics"])
        self.assertEqual({}, result["pss_kib"])
        return result

    def test_cli_deadline_before_window_or_while_waiting_for_exit(self):
        start = self.assert_failed_cli("start_timeout", "host_timeout")
        self.assertEqual(43_200, start["requested_s"])
        self.assert_failed_cli("end_timeout", "host_timeout")

    def test_cli_interrupt_survives_force_stop_timeout_and_saves_failure(self):
        self.assert_failed_cli("interrupt", "interrupted")

    def test_cli_nonzero_exit_invalidates_otherwise_complete_metrics(self):
        self.assert_failed_cli("exit", "instrument_exit")

    def test_cli_uses_window_and_discards_raw_output_and_device_id(self):
        parsed = self.run_mock_cli()
        self.assertTrue(parsed["playback_ok"])
        self.assertTrue(parsed["pss_ok"])
        self.assertEqual([5, 10, 15, 20, 25], [item["elapsed_s"] for item in parsed["samples_kib"]])

    def test_partial_cli_keeps_valid_points_without_reporting_trend(self):
        parsed = self.run_mock_cli(partial=True)
        self.assertTrue(parsed["playback_ok"])
        self.assertFalse(parsed["pss_ok"])
        self.assertEqual("insufficient_pss", parsed["failure"])
        self.assertEqual([5, 10, 15], [item["elapsed_s"] for item in parsed["samples_kib"]])
        self.assertIsNone(parsed["pss_kib"]["total"]["slope_kib_per_min"])
        self.assertEqual(1000, parsed["pss_kib"]["total"]["peak"])

    def test_output_is_whitelisted_and_self_managed_drops_have_a_ratio(self):
        for backend in ("MEDIA_CODEC", "RUST_FLV"):
            raw = metrics(backend)
            raw["unknown"] = "discard-this-key"
            parsed, args = report(raw, backend)
            self.assertTrue(parsed.window.is_set())
            result = parsed.verified(args)
            self.assertEqual(1 / 60, result["late_drop_ratio"])
            self.assertEqual(59, result["submitted_per_s"])
            self.assertIsNone(result["decoder_drops"])
            self.assertIsNone(result["first_render_ms"])
            self.assertEqual(1, len(parsed.playback))
            for key in ("unknown", "start_ms", "end_ms", "expected_frames", "unaccounted_frames"):
                self.assertNotIn(key, result)

    def test_v2_keeps_both_ratios_and_derives_unaccounted_frames_from_the_input(self):
        for backend in ("MEDIA_CODEC", "RUST_FLV"):
            raw = metrics_v2(backend)
            parsed, args = report(dict(raw, unaccounted_frames=0, extra="discard-this-key"), backend)
            result = parsed.verified(args)
            self.assertEqual(2, result["version"])
            self.assertEqual(30 / 1800, result["late_drop_ratio"])
            self.assertEqual(30 / 1802, result["late_drop_expected_ratio"])
            self.assertEqual(2, result["unaccounted_frames"])
            self.assertNotIn("extra", result)
            for key in raw.keys() - metrics().keys():
                self.assertEqual(raw[key], result[key])

    def test_v2_exact_cycle_edges_at_30fps_include_only_the_end_boundary(self):
        raw = dict(metrics_v2(), profile="720p", width=1280, height=720, packet_fps=30,
                   frames_per_cycle=360, start_pts_us=0, end_pts_us=5 * 12_032_000,
                   start_frame_index=0, end_frame_index=1800, expected_frames=1800,
                   late_drops=0, late_drop_ratio=0, late_drop_expected_ratio=0,
                   elapsed_ms=60_160, end_ms=180_160, samples=60,
                   submitted=1800, submitted_per_s=1800 / 60.16)
        final = "60160ms 采样 60 提交 1800 丢帧 0 调度差绝对峰值 12ms"
        parsed, args = report(raw, final=final)
        args.profile, args.seconds = "720p", 60
        self.assertEqual(0, parsed.verified(args)["unaccounted_frames"])
        for key, value in (("frames_per_cycle", 720), ("start_pts_us", 1), ("end_pts_us", 60_160_001),
                           ("late_drop_expected_ratio", False), ("late_drop_expected_ratio", 0.0001)):
            with self.subTest(field=key):
                parsed, _ = report({**raw, key: value}, final=final)
                self.assertIsNone(parsed.verified(args))

    def test_v2_matches_the_same_frame_across_repeated_cycles_with_long_pts(self):
        first = 3_000
        start = first * 12_032_000 + 1_667_000
        end = start + 3 * 12_032_000
        raw = dict(metrics_v2(), start_pts_us=start, end_pts_us=end,
                   start_frame_index=first * 720 + 100, end_frame_index=(first + 3) * 720 + 100,
                   expected_frames=2160, late_drop_expected_ratio=30 / 2160)
        parsed, args = report(raw)
        self.assertEqual(360, parsed.verified(args)["unaccounted_frames"])
        parsed, args = report(dict(raw, end_pts_us=end + 1))
        self.assertIsNone(parsed.verified(args))

    def test_v2_requires_all_window_fields_and_media3_requires_explicit_nulls(self):
        direct = metrics_v2()
        for backend in ("RUST_FLV", "MEDIA3"):
            raw = metrics_v2(backend)
            if backend == "MEDIA3":
                parsed, args = report(raw, backend)
                result = parsed.verified(args)
                self.assertEqual(22, result["decoder_drops"])
                self.assertIsNone(result["unaccounted_frames"])
            for key in direct.keys() - metrics().keys():
                with self.subTest(backend=backend, field=key):
                    missing = raw.copy()
                    del missing[key]
                    parsed, args = report(missing, backend)
                    self.assertIsNone(parsed.verified(args))
                    if backend == "MEDIA3":
                        self.assertIsNone(result[key])
                        wrong = (0, direct[key])
                    else:
                        wrong = (None, True, -1, float("inf"), float("nan"), str(raw[key]))
                        if key != "late_drop_expected_ratio":
                            wrong += (float(raw[key]),)
                    for value in wrong:
                        parsed, args = report({**raw, key: value}, backend)
                        self.assertIsNone(parsed.verified(args))

    def test_v2_rejects_wrong_cycles_misordered_pts_and_inconsistent_counts(self):
        raw = metrics_v2()
        for change in (
            {"version": 3}, {"version": True}, {"version": 2.0},
            {"cycle_ms": 12_000}, {"frames_per_cycle": 360},
            {"start_pts_us": 12_032_000 + 10_000_000}, {"end_pts_us": 2 * 12_032_000 + 4_033_000},
            {"start_pts_us": raw["end_pts_us"]}, {"end_pts_us": 9_000_000},
            {"start_pts_us": 4_033_000}, {"end_pts_us": 3 * 12_032_000 + 11_000_000},
            {"start_frame_index": 601}, {"end_frame_index": 2401}, {"expected_frames": 1801},
            {"end_frame_index": 2399, "expected_frames": 1799, "late_drop_expected_ratio": 30 / 1799},
            {"late_drop_ratio": 30 / 1802}, {"late_drop_expected_ratio": 30 / 1800},
        ):
            with self.subTest(change=change):
                parsed, args = report({**raw, **change})
                self.assertIsNone(parsed.verified(args))

    def test_media3_keeps_decoder_counts_separate(self):
        raw = metrics("MEDIA3")
        parsed, args = report(raw, "MEDIA3")
        result = parsed.verified(args)
        self.assertEqual(22, result["decoder_drops"])
        self.assertIsNone(result["late_drops"])
        self.assertIsNone(result["late_drop_ratio"])
        for field in ("late_drops", "late_drop_ratio", "max_abs_skew_ms"):
            parsed, args = report({**raw, field: 0}, "MEDIA3")
            self.assertIsNone(parsed.verified(args))

    def test_final_summary_must_agree_with_metrics_for_each_backend(self):
        for backend, drops, skew in (("MEDIA3", 22, "未知"), ("RUST_FLV", 30, "12ms"),
                                     ("MEDIA_CODEC", 30, "12ms")):
            raw = metrics(backend)
            summary = f"30000ms 采样 30 提交 1770 丢帧 {drops} 调度差绝对峰值 {skew}"
            parsed, args = report(raw, backend)
            self.assertIsNotNone(parsed.verified(args))
            for value, wrong in (("30000ms", "30001ms"), ("采样 30", "采样 29"), ("提交 1770", "提交 1771"),
                                 (f"丢帧 {drops}", f"丢帧 {drops + 1}"), (skew, "13ms")):
                with self.subTest(backend=backend, field=value):
                    parsed, args = report(raw, backend, final=summary.replace(value, wrong))
                    self.assertIsNone(parsed.verified(args))

    def test_only_final_summary_must_match_after_minute_update(self):
        for backend in ("MEDIA3", "RUST_FLV"):
            raw = dict(metrics(backend), elapsed_ms=90_000, end_ms=210_000, samples=90, submitted=5310)
            if backend == "MEDIA3":
                raw["decoder_drops"] = 66
                first, last = "44 调度差绝对峰值 未知", "66 调度差绝对峰值 未知"
            else:
                raw["late_drops"] = 90  # 迟到丢帧与提交数等比变化，比例仍为 1/60。
                first, last = "60 调度差绝对峰值 11ms", "90 调度差绝对峰值 12ms"
            earlier = f"SLPLAY {backend} 60000ms 采样 60 提交 3540 丢帧 {first}"
            final = f"90000ms 采样 90 提交 5310 丢帧 {last}"
            parsed, args = report(raw, backend, earlier=earlier, final=final)
            args.seconds = 90
            self.assertEqual(2, len(parsed.playback))
            self.assertIsNotNone(parsed.verified(args))

    def test_rejects_incomplete_release_mismatched_inputs_and_invalid_samples(self):
        for key, value in (
            ("opened", 2), ("released", 0), ("session", 2), ("attempt", 2), ("source_index", 1),
            ("profile", "720p"), ("backend", "MEDIA3"), ("width", 1280), ("height", 720),
            ("packet_fps", 30), ("first_callback_ms", None), ("first_render_ms", 200),
            ("video_decoder", "not/a/decoder"), ("audio_decoder", ""), ("input_sha256", "invalid"),
            ("first_submit_ms", 181), ("warmup_ms", 9_999), ("elapsed_ms", 29_999),
            ("start_ms", 110_000), ("end_ms", 190_000), ("submitted", 0), ("samples", 0),
            ("late_drops", -1), ("late_drop_ratio", 30 / 1770), ("late_drop_ratio", float("nan")),
            ("max_abs_skew_ms", None), ("submitted_per_s", 60), ("decoder_drops", 0),
        ):
            with self.subTest(field=key):
                parsed, args = report({**metrics(), key: value})
                self.assertIsNone(parsed.verified(args))
        for tail in ("", "FAILURES!!!", "SLPLAY WINDOW RUST_FLV 120000\nOK (1 test)",
                     "SLPLAY METRICS {}\nOK (1 test)"):
            parsed, args = report(metrics(), end=tail)
            self.assertIsNone(parsed.verified(args))

    def test_memory_bounds_exclude_warmup_and_teardown(self):
        def capture(begin, end, total, recent=True):
            label = "TOTAL PSS" if recent else "TOTAL"
            return timed_memory(f"{begin} 705.01\nJava Heap: 710\n{label}: {total}  TOTAL RSS: 10000\n"
                                f"{end} 705.04\n", "2026-01-01T00:00:00+00:00")
        rows = [
            capture("118.90", "119.00", 8200),
            capture("119.99", "120.03", 8700),
            capture("120.00", "120.04", 1800, recent=False),
            capture("149.95", "149.99", 2000),
            capture("149.99", "150.00", 8800),
        ]
        window = window_samples(rows, 120_000, 150_000)
        self.assertEqual([0, 29.95], [row["elapsed_s"] for row in window])
        self.assertEqual(50, window[0]["capture_ms"])
        self.assertEqual(1900, summarize(window)["total"]["median"])
        self.assertEqual(2000, summarize(window)["total"]["peak"])
        self.assertNotIn("native", summarize(window))
        self.assertIsNone(window[1]["graphics"])
        self.assertNotIn("begin_ms", window[0])

    def test_unstamped_partial_and_backwards_memory_results_are_rejected(self):
        for data in ("TOTAL: 1700", "1.02 3.50\nTOTAL: 1700\n", "7.00 3.00\nTOTAL: 1700\n6.00 3.00",
                     "1.02 3.50\nJava Heap: 710\n1.08 3.70\n"):
            with self.subTest(data=data):
                self.assertIsNone(timed_memory(data, "unused"))


if __name__ == "__main__":
    unittest.main()
