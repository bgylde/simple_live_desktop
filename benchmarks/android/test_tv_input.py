"""TV 遥控计时离线契约，不需要模拟器或 APK。"""
import json
import subprocess
import unittest
from unittest.mock import call, patch

import tv_input as timing


TIME = "SLTVTIME home 1000 1300 1721 1700 1715 1920x1080@59940"
ENTER = TIME.replace("home", "enter")
FRAME = "SLTVFRAME 1900 2020 190 196 214 MEDIA3 c2.test.avc.decoder"
OK = "OK (1 test)"


def read(mode, *events, previous=0):
    return timing.parse("\r\n".join(events), mode, previous)


class TvInputTest(unittest.TestCase):
    def test_process_activity_first_input_and_content_are_distinct(self):
        row, start = read("home", "未写入报告的窗口文本", TIME, ".", "Time: 1.0", OK)
        self.assertIsNone(row["failure"])
        self.assertEqual(start, 1000)
        self.assertEqual(row["process_to_activity_ms"], 300)
        self.assertEqual(row["process_to_content_ms"], 721)
        self.assertEqual(row["process_to_focus_ms"], 715)
        self.assertEqual(row["activity_to_key_ms"], 400)
        self.assertEqual(row["activity_to_focus_ms"], 415)
        self.assertEqual(row["key_to_focus_ms"], 15)
        self.assertEqual(row["refresh_millihz"], 59940)
        self.assertNotIn("窗口文本", json.dumps(row, ensure_ascii=False))

    def test_first_frame_timestamps_exclude_polling_and_pixel_copy(self):
        row, _ = read("enter", ENTER, FRAME, OK)
        self.assertIsNone(row["failure"])
        self.assertEqual(row["backend"], "MEDIA3")
        self.assertEqual(row["confirm_to_attempt_ms"], 120)
        self.assertEqual(row["attempt_to_render_ms"], 196)
        self.assertEqual(row["confirm_to_render_ms"], 316)
        self.assertEqual(row["confirm_to_callback_ms"], 334)
        missing, _ = read("enter", ENTER, FRAME.replace("190 196", "- -"), OK)
        self.assertIsNone(missing["confirm_to_render_ms"])
        self.assertIsNone(missing["attempt_to_submit_ms"])
        self.assertEqual(missing["confirm_to_callback_ms"], 334)

    def test_wrong_order_weak_evidence_or_stale_clock_cannot_pass(self):
        for lines in (
            (OK,), (TIME, FRAME, OK), (ENTER, OK), (FRAME, ENTER, OK), (ENTER, FRAME, FRAME, OK),
            (ENTER, FRAME), (ENTER, FRAME, OK, OK), (ENTER, FRAME, OK, "FAILURES!!!"),
            (ENTER, FRAME, "INSTRUMENTATION_FAILED: private-data", OK),
            (ENTER, FRAME, "SLTVFAIL private-data", OK), (ENTER, FRAME, OK, FRAME),
            (ENTER, FRAME.replace("1900", "1700"), OK), (ENTER, FRAME.replace("2020", "1800"), OK),
            (ENTER, FRAME.replace("196", "350"), OK), (ENTER, FRAME.replace("MEDIA3", "UNKNOWN"), OK),
            (ENTER, FRAME.replace("decoder", "decoder?private-data"), OK),
            (ENTER.replace("1300", "800"), FRAME, OK), (ENTER.replace("1715", "1699"), FRAME, OK),
            (ENTER.replace("1920", "0"), FRAME, OK),
        ):
            with self.subTest(lines=lines):
                result, _ = read("enter", *lines)
                self.assertIsNotNone(result["failure"])
                self.assertNotIn("private-data", json.dumps(result))
        for start in (1000, 1100):
            result, _ = read("home", TIME, OK, previous=start)
            self.assertEqual(result["failure"], "process_not_fresh")

    def test_20_rounds_reverse_order_and_retain_slow_and_failed_samples(self):
        order = list(timing.schedule(20))
        self.assertEqual(len(order), 40)
        self.assertEqual(order[:4], [(1, "home"), (1, "enter"), (2, "enter"), (2, "home")])
        self.assertEqual(order.count((20, "home")), 1)
        rows = [dict(mode="home", failure=None, process_to_focus_ms=t)
                for t in [*range(1, 19), 6000, 12000]]
        rows += [dict(mode="home", failure="home_input"), dict(mode="enter", failure="playback")]
        summary = timing.summarize(rows, "home")
        self.assertEqual((summary["attempts"], summary["failures"]), (21, 1))
        self.assertEqual(summary["process_to_focus_ms"], dict(n=20, missing=0, p50=10.5, p95=6000))
        self.assertEqual(summary["activity_to_key_ms"], dict(n=0, missing=20, p50=None, p95=None))
        self.assertIsNone(timing.summarize(rows, "enter")["confirm_to_callback_ms"]["p95"])

    @patch.object(timing.guest, "adb")
    def test_fixed_offline_instrumentation_once_per_process(self, adb):
        adb.side_effect = [b"", f"{ENTER}\n{FRAME}\n{OK}".encode()]
        result, start = timing.sample("emulator-5588", "enter", 0)
        self.assertIsNone(result["failure"])
        self.assertEqual(start, 1000)
        self.assertEqual(adb.call_args_list, [
            call("emulator-5588", "shell", "am", "force-stop", timing.guest.APP),
            call("emulator-5588", "shell", "am", "instrument", "-w", "-e", "class", timing.CASE,
                 "-e", "tvInputTiming", "enter", timing.guest.RUNNER, timeout=120),
        ])
        adb.side_effect = [b"", subprocess.TimeoutExpired(["private-data"], 120)]
        self.assertEqual(timing.sample("emulator-5588", "enter", start), ({"failure": "adb_timeout"}, start))

    @patch.object(timing.guest, "adb")
    def test_cli_keeps_partial_progress_and_failure_without_storing_raw_text(self, adb):
        with (patch.object(timing.guest, "identity", return_value={"api": 24, "abi": "x86"}),
              patch.object(timing.Path, "mkdir"), patch.object(timing.Path, "write_text") as write,
              patch("builtins.print")):
            adb.side_effect = [b"", f"{TIME}\n{OK}".encode(), b"",
                               b"SLTVFAIL pixels\njava.lang.Exception: private-data\nFAILURES!!!", b""]
            self.assertEqual(timing.run("emulator-5588", 1, False), 1)
            self.assertEqual(write.call_count, 2)
            text = write.call_args.args[0]
            report = json.loads(text)
            self.assertEqual(report["summary"]["enter"]["failures"], 1)
            self.assertEqual(report["samples"][1]["failure"], "pixels")
            self.assertEqual(report["summary"]["home"]["process_to_focus_ms"]["n"], 1)
            self.assertNotIn("private-data", text)
            self.assertNotIn("emulator-5588", text)
            adb.assert_called_with("emulator-5588", "shell", "am", "force-stop", timing.guest.APP)

    @patch.object(timing.guest, "identity")
    def test_requires_an_explicit_emulator_and_bounded_round_count(self, identity):
        for serial, rounds in (("", 20), ("device", 1), ("emulator-5588", 0), ("emulator-5588", 21)):
            with self.assertRaises(ValueError):
                timing.run(serial, rounds, False)
        identity.assert_not_called()


if __name__ == "__main__":
    unittest.main()
