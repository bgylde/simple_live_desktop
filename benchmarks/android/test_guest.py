"""公开直播抽测的报告契约。离线合成输入，不连 ADB 或站点。"""
import argparse
import hashlib
import json
import tempfile
import unittest
from unittest.mock import patch

import guest


def record(stage, attempt, q, line, session=1, submitted=19):
    return (f"SLGUEST {stage} 会话 {session} 尝试 {attempt} 画质 {q} 线路 {line} flv AVC "
            f"1280×720 c2.test.avc.decoder 首帧回调 120ms 提交 {submitted}")


def run_report(*lines, end="OK (1 test)", quality_index=None, source_index=None, backend=None):
    return guest.read_report("\r\n".join(("SLGUEST 站点 huya", *lines, end)), "huya",
                             quality_index, source_index, backend)


class GuestSourcePlanTest(unittest.TestCase):
    def test_explicit_public_room_must_be_echoed_by_the_runner(self):
        lines = "\n".join(("SLGUEST 站点 huya 推荐序号 2", record("起播", 1, "1/1", "1/1"),
                           "SLGUEST 画质 无备选", "SLGUEST 线路 无备选", "OK (1 test)"))
        self.assertTrue(guest.read_report(lines, "huya", room_index=2)["test_ok"])
        self.assertFalse(guest.read_report(lines, "huya", room_index=1)["test_ok"])
        self.assertFalse(guest.read_report(lines, "huya")["test_ok"])
        with self.assertRaises(ValueError):
            guest.read_report(lines, "huya", room_index=33)
        category = lines.replace("推荐序号 2", "分类序号 3 房间序号 1")
        self.assertTrue(guest.read_report(category, "huya", category_index=3)["test_ok"])
        self.assertFalse(guest.read_report(category, "huya", category_index=2)["test_ok"])
        self.assertFalse(guest.read_report(category, "huya", room_index=2, category_index=3)["test_ok"])
        self.assertFalse(guest.read_report(lines, "huya", room_index=2, category_index=3)["test_ok"])
        with self.assertRaises(ValueError):
            guest.read_report(category, "huya", category_index=0)

    initial = record("起播", 1, "1/3", "1/1")
    order = "SLGUEST 选线 画质 总数 3 顺序 3,2,1"
    failed = ("SLGUEST 恢复 画质 尝试 2 线路 3 MEDIA_CODEC OPEN UNSUPPORTED 自动 1 换线 0 "
              "细分 redirect_origin 首次 尝试 2 线路 3 MEDIA_CODEC OPEN UNSUPPORTED redirect_origin")
    subscription = "SLGUEST 订阅 画质 保持"
    restored = record("画质", 3, "1/3", "1/1") + " 恢复原画质 目标 2"

    def test_start_and_quality_follow_ranked_sources_without_changing_menu_numbers(self):
        report = run_report(
            "SLGUEST 选线 起播 总数 7 顺序 4,2,7,5",
            "SLGUEST 恢复 起播 尝试 1 线路 4 MEDIA3 OPEN NETWORK 自动 1 换线 1 "
            "细分 network 首次 尝试 1 线路 4 MEDIA3 OPEN NETWORK network",
            record("起播", 2, "1/3", "2/7"),
            self.order, self.subscription, record("画质", 3, "2/3", "3/3"),
            "SLGUEST 选线 线路 总数 3 顺序 2,1,3",
            "SLGUEST 订阅 线路 保持", record("线路", 4, "2/3", "2/3"),
        )
        self.assertTrue(report["all_switches_verified"])
        self.assertEqual(report["stages"][0]["source_order"], [4, 2, 7, 5])
        self.assertEqual(report["stages"][0]["candidate_count"], 7)
        self.assertEqual(report["stages"][1]["source"], 3)

    def test_same_source_retry_and_manual_selection_still_require_matching_evidence(self):
        start = [self.initial, self.order, self.failed, self.subscription, record("画质", 3, "2/3", "3/3")]
        tail = ["SLGUEST 订阅 线路 保持", record("线路", 4, "2/3", "2/3")]
        self.assertTrue(run_report(*start, *tail)["test_ok"])
        self.assertFalse(run_report(*start, "SLGUEST 选线 线路 总数 3 顺序 1,2,3", *tail)["test_ok"])
        for order in ("2,3,1", "3,1", "3,1,1", "3,4,1", "3,2,1 private"):
            result = run_report(self.initial, self.order.replace("3,2,1", order), *start[2:], *tail)
            self.assertFalse(result["test_ok"])
            self.assertNotIn("private", json.dumps(result))
        self.assertFalse(run_report(self.initial, self.order, *start[1:], *tail)["test_ok"])
        self.assertFalse(run_report(self.initial, self.order, self.subscription, record("画质", 2, "2/3", "1/3"),
                                    "SLGUEST 订阅 线路 保持", record("线路", 3, "2/3", "2/3"))["test_ok"])
        self.assertFalse(run_report(self.initial, self.order, record("画质", 2, "2/3", "3/3"),
                                    record("线路", 3, "2/3", "2/3"))["test_ok"])

    def test_restored_quality_keeps_actual_frames_but_is_never_a_successful_switch(self):
        for backend in ("MEDIA_CODEC", "RUST_FLV"):
            suffix = " 后端 MEDIA_CODEC 渲染 90"
            result = run_report(
                "SLGUEST 指定 画质 2 线路 0", f"SLGUEST 请求后端 {backend}",
                self.initial + f" 后端 {backend} 渲染 90", self.order,
                self.failed.replace("MEDIA_CODEC", backend), self.subscription,
                record("画质", 3, "1/3", "1/1") + suffix + " 恢复原画质 目标 2",
                quality_index=2, backend=backend,
            )
            self.assertFalse(result["test_ok"])
            self.assertFalse(result["all_switches_verified"])
            item = result["stages"][1]
            self.assertEqual(item["status"], "quality_restored" if backend == "MEDIA_CODEC" else "backend_mismatch")
            self.assertEqual((item["restored_from_quality"], item["quality"], item["source"]), (2, 1, 1))
            self.assertEqual((item["first_rendered_ms"], item["backend"]), (90, "MEDIA_CODEC"))
            self.assertEqual(result["recovery"]["画质"]["source"], 3)
        # 试播档只有一条线路时，和旧包一样无候选顺序回显。
        failed = self.failed.replace("线路 3", "线路 1")
        result = run_report(self.initial, failed, self.subscription, self.restored, end="FAILURES!!!")
        self.assertEqual(result["failure"], guest.QUALITY_RESTORED)
        self.assertEqual(result["stages"][1]["status"], "quality_restored")

    def test_restored_quality_cannot_mask_missing_or_conflicting_evidence(self):
        for lines in (
            (self.order, self.subscription, self.restored),
            (self.order, self.failed, self.restored),
            (self.order, self.failed, self.subscription, self.restored.replace("目标 2", "目标 3")),
            (self.order, self.failed, self.subscription, self.restored.replace("1/1", "2/2")),
            (self.order, self.failed, self.subscription, self.restored.replace("1/3", "2/3")),
            (self.order, self.failed, self.subscription, self.restored.replace("尝试 3", "尝试 2")),
            (self.order, self.failed.replace("换线 0", "换线 1"), self.subscription, self.restored),
        ):
            result = run_report(self.initial, *lines)
            self.assertFalse(result["test_ok"])
            self.assertEqual(len(result["stages"]), 1)


class GuestTargetTest(unittest.TestCase):
    first = record("起播", 1, "1/5", "1/2")
    quality = record("画质", 2, "5/5", "1/4")
    source = record("线路", 3, "5/5", "4/4")

    def test_custom_build_requires_both_local_apks_before_accessing_site(self):
        guest.OUT.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=guest.OUT) as tmp:
            root = guest.Path(tmp)
            output = root / "app-tv/outputs/apk"
            app = output / "debug/app-tv-debug.apk"
            runner = output / "androidTest/debug/app-tv-debug-androidTest.apk"
            for path in (app, runner):
                path.parent.mkdir(parents=True)
                path.write_bytes(path.name.encode())
            identity = dict(apk_sha256=hashlib.sha256(app.read_bytes()).hexdigest(),
                            runner_sha256=hashlib.sha256(runner.read_bytes()).hexdigest())
            argv = ["guest.py", "--serial", "box", "--site", "huya", "--check-build", tmp]
            with (patch("sys.argv", argv), patch.object(guest, "identity", return_value=identity),
                  patch.object(guest, "adb") as adb, patch.object(guest, "OUT", root),
                  patch("builtins.print")):
                adb.return_value = "\n".join(["SLGUEST 站点 huya", record("起播", 1, "1/1", "1/1"),
                                              "SLGUEST 画质 无备选", "SLGUEST 线路 无备选", "OK (1 test)"]).encode()
                guest.main()
                adb.assert_called_once()
                for path in (app, runner):
                    original = path.read_bytes()
                    path.write_bytes(b"changed")
                    with self.assertRaises(SystemExit):
                        guest.main()
                    path.write_bytes(original)
                adb.assert_called_once()
    q = "SLGUEST 订阅 画质 保持"
    s = "SLGUEST 订阅 线路 保持"
    echo = "SLGUEST 指定 画质 5 线路 4"

    def test_failure_with_player_summary_retains_only_known_reason_and_state(self):
        line = "java.lang.IllegalStateException: 房间或播放不可用 会话 0 尝试 0 IDLE null " \
               "视频解码器 false 音频解码器 false 关键帧 null 提交 0 首帧 null 最近故障 null/null"
        result = run_report(line, end="FAILURES!!!")
        self.assertFalse(result["test_ok"])
        self.assertEqual(result["failure"], "房间或播放不可用")
        self.assertEqual(result["failure_state"], {"session": 0, "attempt": 0, "phase": "IDLE", "submitted": 0})
        playing = line.replace("房间或播放不可用", "未观察到新尝试持续提交画面").replace(
            "0 尝试 0 IDLE null", "1 尝试 2 BUFFERING MEDIA3").replace("提交 0", "提交 13").replace(
                "最近故障 null/null", "最近故障 WATCHDOG/TIMEOUT")
        result = run_report(playing, end="FAILURES!!!")
        self.assertEqual(result["failure"], "未观察到新尝试持续提交画面")
        self.assertEqual(result["failure_state"], {"session": 1, "attempt": 2, "phase": "BUFFERING", "submitted": 13})
        for invalid in (line + " private-data", line.replace("IDLE", "private-data"),
                        line.replace("房间或播放不可用", "private-data"), line.replace("提交 0", "提交 -1")):
            result = run_report(invalid, end="FAILURES!!!")
            self.assertFalse(result["test_ok"])
            self.assertEqual(result["failure"], "应用检查异常")
            self.assertNotIn("failure_state", result)
            self.assertNotIn("private-data", json.dumps(result))

    def test_explicit_choices_follow_the_updated_source_list(self):
        result = run_report(self.echo, self.first, self.q, self.quality, self.s, self.source,
                            quality_index=5, source_index=4)
        self.assertTrue(result["all_switches_verified"])
        self.assertEqual(result["requested"], dict(quality=5, source=4))
        only_q = run_report("SLGUEST 指定 画质 5 线路 0", self.first, self.q, self.quality, self.s,
                            record("线路", 3, "5/5", "2/4"), quality_index=5)
        self.assertTrue(only_q["all_switches_verified"])
        only_s = run_report("SLGUEST 指定 画质 0 线路 1", record("起播", 2, "1/1", "4/4"),
                            "SLGUEST 画质 无备选", self.s, record("线路", 3, "1/1", "1/4"), source_index=1)
        self.assertTrue(only_s["test_ok"])
        self.assertFalse(only_s["all_switches_verified"])

    def test_echo_is_mandatory_exact_and_immediate_only_for_explicit_choices(self):
        tail = [self.q, self.quality, self.s, self.source]
        for start in (
            [self.first], [self.first, self.echo], [self.echo, self.echo, self.first],
            ["SLGUEST 指定 画质 4 线路 5", self.first], ["SLGUEST 指定 画质 5 线路 0", self.first],
            ["SLGUEST 指定 画质 05 线路 4", self.first], [self.echo + " private-data", self.first],
        ):
            report = run_report(*start, *tail, quality_index=5, source_index=4)
            self.assertFalse(report["test_ok"])
            self.assertNotIn("private-data", json.dumps(report))
        self.assertFalse(run_report("SLGUEST 指定 画质 0 线路 0", self.first,
                                    record("画质", 2, "2/5", "1/2"), record("线路", 3, "2/5", "2/2"))["test_ok"])

    def test_wrong_current_out_of_range_or_unavailable_target_cannot_pass(self):
        for q, s, first, quality, source in (
            (5, 4, self.first, record("画质", 2, "2/5", "1/4"), record("线路", 3, "2/5", "4/4")),
            (5, 4, self.first, self.quality, record("线路", 3, "5/5", "2/4")),
            (1, 4, self.first, record("画质", 2, "1/5", "1/4"), record("线路", 3, "1/5", "4/4")),
            (5, 1, self.first, self.quality, record("线路", 3, "5/5", "1/4")),
            (5, 4, record("起播", 1, "1/4", "1/5"), self.quality, self.source),
            (5, 4, record("起播", 1, "1/5", "1/5"), record("画质", 2, "5/5", "1/3"), self.source),
        ):
            report = run_report(f"SLGUEST 指定 画质 {q} 线路 {s}", first, self.q, quality, self.s, source,
                                quality_index=q, source_index=s)
            self.assertFalse(report["test_ok"])
        for label, args in (("画质 2 线路 0", dict(quality_index=2)), ("画质 0 线路 2", dict(source_index=2))):
            report = run_report("SLGUEST 指定 " + label, record("起播", 1, "1/1", "1/1"),
                                "SLGUEST 画质 无备选", "SLGUEST 线路 无备选", **args)
            self.assertFalse(report["test_ok"])
        for reason in ("指定画质不可选", "指定线路不可选"):
            report = run_report(self.echo, self.first, "java.lang.IllegalStateException: " + reason,
                                quality_index=5, source_index=4, end="FAILURES!!!")
            self.assertEqual(report["failure"], reason)
            self.assertFalse(report["test_ok"])

    def test_manual_source_retries_must_stay_on_target_even_after_wraparound(self):
        start = ("SLGUEST 指定 画质 0 线路 3", record("起播", 1, "1/1", "1/3"), "SLGUEST 画质 无备选")
        retry = ("SLGUEST 恢复 线路 尝试 2 线路 3 MEDIA3 OPEN NETWORK 自动 1 换线 0 "
                 "细分 network 首次 尝试 2 线路 3 MEDIA3 OPEN NETWORK network")
        self.assertTrue(run_report(*start, retry, self.s, record("线路", 3, "1/1", "3/3"),
                                   source_index=3)["test_ok"])
        rotated = ("SLGUEST 恢复 线路 尝试 4 线路 2 MEDIA3 OPEN NETWORK 自动 3 换线 3 "
                   "细分 network 首次 尝试 2 线路 3 MEDIA3 OPEN NETWORK network")
        self.assertFalse(run_report(*start, rotated, self.s, record("线路", 5, "1/1", "3/3"),
                                    source_index=3)["test_ok"])
        fallback = run_report(*start, "SLGUEST 恢复 线路 尝试 2 线路 3 MEDIA3 OPEN UNSUPPORTED 自动 1 换线 1",
                              self.s, "SLGUEST 线路回退 目标 3 实际 1 尝试 3", source_index=3)
        self.assertFalse(fallback["test_ok"])
        self.assertEqual(fallback["fallback"], dict(requested=3, actual=1, attempt=3))

    def test_index_input_is_strict_ascii_decimal(self):
        self.assertEqual([guest.option_index(str(i)) for i in range(1, 33)], list(range(1, 33)))
        for value in ("0", "01", "33", "+1", "-2", "1.0", " 2", "2 ", "２", "0x10", "1;echo", ""):
            with self.assertRaises(argparse.ArgumentTypeError):
                guest.option_index(value)
        for value in (0, -1, 33, True, "1", 1.0):
            with self.assertRaises(ValueError):
                guest.read_report("", "huya", source_index=value)

    def test_cli_sends_only_selected_options(self):
        for q, s, mute in ((None, None, False), (None, None, True), (32, None, False), (None, 4, False), (32, 4, True)):
            argv = ["guest.py", "--serial", "emulator-0000", "--site", "huya"]
            expected = []
            lines = ["SLGUEST 站点 huya"]
            if mute:
                argv.append("--mute")
                expected.extend(["-e", "guestMuted", "true"])
            if q:
                argv.extend(["--quality-index", str(q)])
                expected.extend(["-e", "qualityIndex", str(q)])
            if s:
                argv.extend(["--source-index", str(s)])
                expected.extend(["-e", "sourceIndex", str(s)])
            if q or s:
                lines.append(f"SLGUEST 指定 画质 {q or 0} 线路 {s or 0}")
            lines.extend([record("起播", 1, "1/32", "1/4"), self.q, record("画质", 2, f"{q or 2}/32", "1/4"),
                          self.s, record("线路", 3, f"{q or 2}/32", f"{s or 2}/4"), "OK (1 test)"])
            with (patch("sys.argv", argv), patch.object(guest, "identity", return_value={}),
                  patch.object(guest, "adb", return_value="\n".join(lines).encode()) as adb,
                  patch.object(guest.Path, "mkdir"), patch.object(guest.Path, "write_text") as write,
                  patch("builtins.print")):
                guest.main()
                adb.assert_called_once_with("emulator-0000", "shell", "am", "instrument", "-w",
                                            "-e", "class", guest.CASE, "-e", "publicSite", "huya",
                                            *expected, guest.RUNNER, timeout=210)
                saved = json.loads(write.call_args.args[0])
                self.assertTrue(saved["all_switches_verified"])
                self.assertEqual(saved["mute_requested"], mute)


class GuestBackendTest(unittest.TestCase):
    first = record("起播", 1, "1/2", "1/2")
    quality = record("画质", 2, "2/2", "1/2")
    source = record("线路", 3, "2/2", "2/2")
    quality_sub = "SLGUEST 订阅 画质 保持"
    source_sub = "SLGUEST 订阅 线路 保持"

    def test_automatic_rotation_retains_actual_frames_without_verifying_switch(self):
        for stage, first, picked, actual, targets in (
            ("画质", self.first, 1, 2, dict(quality_index=2)),
            ("线路", record("起播", 1, "1/1", "1/2"), 2, 1, dict(source_index=2)),
            ("线路", record("起播", 1, "1/1", "1/2"), 2, 1, {}),
        ):
            for backend in ("RUST_FLV", "MEDIA3"):
                with self.subTest(stage=stage, targets=targets, backend=backend):
                    lines = []
                    if targets:
                        lines.append(f"SLGUEST 指定 画质 {targets.get('quality_index', 0)} 线路 {targets.get('source_index', 0)}")
                    lines.extend([f"SLGUEST 请求后端 {backend}", first + f" 后端 {backend} 渲染 89"])
                    if stage == "线路":
                        lines.append("SLGUEST 画质 无备选")
                    fault = "DECODER HEVC_UNAVAILABLE" if backend == "RUST_FLV" else "DEMUX FORMAT"
                    detail = f"尝试 2 线路 {picked} {backend} {fault}"
                    lines.extend([f"SLGUEST 恢复 {stage} {detail} 自动 1 换线 1 细分 - 首次 {detail} -",
                                  f"SLGUEST 订阅 {stage} 保持"])
                    final = record(stage, 3, "2/2" if stage == "画质" else "1/1", f"{actual}/2")
                    final += " 后端 MEDIA3 渲染 101"
                    mismatch = backend != "MEDIA3"
                    reason = guest.SOURCE_FALLBACK if stage == "线路" else guest.QUALITY_FALLBACK
                    if mismatch:
                        reason = guest.BACKEND_MISMATCH
                    for end in ("OK (1 test)", "java.lang.IllegalStateException: " + reason):
                        result = run_report(*lines, final, end=end, backend=backend, **targets)
                        self.assertFalse(result["test_ok"] or result["all_switches_verified"])
                        self.assertEqual(result["failure"], reason)
                        row = result["stages"][-1]
                        self.assertEqual(row["stage"], stage)
                        self.assertEqual(row["status"], "backend_mismatch" if mismatch else "source_fallback")
                        self.assertEqual((row["backend"], row["source"], row["attempt"]), ("MEDIA3", actual, 3))
                        self.assertEqual((row["first_rendered_ms"], row["first_callback_ms"]), (101, 120))
                        expected = dict(requested=2, actual=1, attempt=3) if stage == "线路" else None
                        self.assertEqual(result["fallback"], expected)

    def test_rotation_cannot_bypass_frame_or_recovery_checks(self):
        lines = ["SLGUEST 请求后端 RUST_FLV", record("起播", 1, "1/1", "1/3") + " 后端 RUST_FLV 渲染 100",
                 "SLGUEST 画质 无备选", "SLGUEST 恢复 线路 尝试 2 线路 2 RUST_FLV DECODER HEVC_UNAVAILABLE 自动 1 换线 1",
                 self.source_sub]
        final = record("线路", 3, "1/1", "3/3") + " 后端 MEDIA3 渲染 100"
        for bad in (final.replace("3/3", "1/3"), final.replace("渲染 100", "渲染 121"),
                    final.replace("提交 19", "提交 0"), final + " private-data"):
            result = run_report(*lines, bad, backend="RUST_FLV")
            self.assertFalse(result["test_ok"])
            self.assertEqual(len(result["stages"]), 2)
            self.assertIsNone(result["fallback"])
            self.assertNotIn("private-data", json.dumps(result))

    def test_redirect_rejection_rotates_once_and_keeps_the_actual_media3_result(self):
        initial = "尝试 1 线路 1 RUST_FLV OPEN UNSUPPORTED"
        startup = run_report(
            "SLGUEST 请求后端 RUST_FLV",
            f"SLGUEST 恢复 起播 {initial} 自动 1 换线 1 细分 redirect_domain 首次 {initial} redirect_domain",
            record("起播", 2, "1/1", "2/3") + " 后端 MEDIA3 渲染 100", backend="RUST_FLV")
        self.assertEqual(startup["failure"], guest.BACKEND_MISMATCH)
        self.assertEqual(startup["stages"][0]["source"], 2)
        for backend, status in (("RUST_FLV", "backend_mismatch"), ("MEDIA3", "source_fallback")):
            fault = f"尝试 2 线路 2 {backend} OPEN UNSUPPORTED"
            result = run_report(
                f"SLGUEST 请求后端 {backend}", record("起播", 1, "1/1", "1/3") + f" 后端 {backend} 渲染 90",
                "SLGUEST 画质 无备选", f"SLGUEST 恢复 线路 {fault} 自动 1 换线 1 细分 redirect_domain 首次 {fault} redirect_domain",
                self.source_sub, record("线路", 3, "1/1", "3/3") + " 后端 MEDIA3 渲染 100", backend=backend)
            self.assertFalse(result["test_ok"] or result["all_switches_verified"])
            self.assertEqual(result["fallback"], dict(requested=2, actual=3, attempt=3))
            self.assertEqual(result["recovery"]["线路"]["first_failure"]["detail"], "redirect_domain")
            row = result["stages"][-1]
            self.assertEqual((row["status"], row["backend"], row["source"]), (status, "MEDIA3", 3))

    def test_flv_details_are_bound_to_demux_backend_and_reason_for_first_and_last_failure(self):
        def parse(fields, detail, first):
            network = ("MEDIA3 READ NETWORK" if first else "RUST_FLV READ NETWORK", "network")
            pair = [(fields, detail), network] if first else [network, (fields, detail)]
            (start, start_code), (last, last_code) = pair
            return run_report(
                "SLGUEST 请求后端 RUST_FLV",
                f"SLGUEST 恢复 起播 尝试 2 线路 1 {last} 自动 2 换线 0 细分 {last_code} 首次 尝试 1 线路 1 {start} {start_code}",
                record("起播", 3, "1/1", "1/1") + " 后端 MEDIA3 渲染 90", backend="RUST_FLV")

        malformed = ("truncated", "invalid_header", "invalid_tag", "previous_size", "size_limit", "invalid_config",
                     "missing_config", "invalid_sample", "invalid_keyframe", "timestamp_overflow")
        for first in (True, False):
            for detail in guest.AUDIO_DETAILS:
                result = parse("RUST_FLV AUDIO_OUTPUT FORMAT", detail, first)
                item = result["recovery"]["起播"]
                self.assertEqual((item["first_failure"] if first else item)["detail"], detail)
            for suffix in (*malformed, "unsupported_codec", "unsupported_config"):
                detail = "flv_" + suffix
                reason = "MALFORMED" if suffix in malformed else "UNSUPPORTED"
                result = parse("RUST_FLV DEMUX " + reason, detail, first)
                self.assertEqual(result["failure"], guest.BACKEND_MISMATCH)
                item = result["recovery"]["起播"]
                self.assertEqual((item["first_failure"] if first else item)["detail"], detail)
            for fields, detail in (
                ("RUST_FLV DEMUX MALFORMED", "flv_private-data"), ("RUST_FLV READ MALFORMED", "flv_truncated"),
                ("RUST_FLV OPEN UNSUPPORTED", "flv_unsupported_codec"), ("MEDIA3 DEMUX MALFORMED", "flv_truncated"),
                ("MEDIA_CODEC DEMUX UNSUPPORTED", "flv_unsupported_config"), ("RUST_FLV DEMUX MALFORMED", "network"),
                ("RUST_FLV DEMUX MALFORMED", "flv_unsupported_codec"), ("RUST_FLV DEMUX UNSUPPORTED", "flv_truncated"),
                ("RUST_FLV DEMUX FORMAT", "flv_invalid_tag"), ("RUST_FLV DEMUX UNSUPPORTED", "unsupported_codec"),
                ("MEDIA3 AUDIO_OUTPUT FORMAT", "audio_write"), ("RUST_FLV READ FORMAT", "audio_play"),
            ):
                with self.subTest(first=first, fields=fields, detail=detail):
                    result = parse(fields, detail, first)
                    self.assertFalse(result["test_ok"])
                    self.assertEqual(result["recovery"], {})
                    self.assertNotIn("private-data", json.dumps(result))

    def test_requested_backend_is_verified_at_every_stage_with_optional_targets(self):
        for backend in guest.BACKENDS:
            suffix = f" 后端 {backend} 渲染 95"
            result = run_report("SLGUEST 指定 画质 2 线路 0", f"SLGUEST 请求后端 {backend}",
                                self.first + suffix, self.quality_sub, self.quality + suffix,
                                self.source_sub, self.source + suffix, quality_index=2, backend=backend)
            self.assertTrue(result["all_switches_verified"])
            self.assertEqual(result["requested_backend"], backend)
            self.assertEqual([r["backend"] for r in result["stages"]], [backend] * 3)
            self.assertEqual([r["first_rendered_ms"] for r in result["stages"]], [95] * 3)
        with self.assertRaises(ValueError):
            run_report(backend="private-data")

    def test_backend_mismatch_never_passes_even_with_a_success_footer(self):
        valid = ["SLGUEST 请求后端 RUST_FLV", self.first, self.quality_sub, self.quality, self.source_sub, self.source]
        for index in (1, 3, 5):
            lines = list(valid)
            for i in (1, 3, 5):
                lines[i] += " 后端 MEDIA3 渲染 未知" if i == index else " 后端 RUST_FLV 渲染 95"
            for end in ("OK (1 test)", "java.lang.IllegalStateException: 实际播放后端与请求不符"):
                result = run_report(*lines, end=end, backend="RUST_FLV")
                self.assertFalse(result["test_ok"] or result["all_switches_verified"])
                self.assertEqual(result["failure"], guest.BACKEND_MISMATCH)
                self.assertEqual(result["stages"][-1]["backend"], "MEDIA3")
                self.assertEqual(result["stages"][-1]["status"], "backend_mismatch")
                self.assertEqual(len(result["stages"]), (index + 1) // 2)

    def test_no_unverified_backend_mixed_records_or_claims_for_non_flv(self):
        header = "SLGUEST 请求后端 RUST_FLV"
        first = record("起播", 1, "1/1", "1/1")
        tagged = first + " 后端 RUST_FLV 渲染 95"
        tail = ["SLGUEST 画质 无备选", "SLGUEST 线路 无备选"]
        self.assertTrue(run_report(header, tagged, *tail, backend="RUST_FLV")["test_ok"])
        for start in ([first], [tagged], [header, first], [header, header, tagged], [tagged, header],
                      [header, first + " 后端 private-data 渲染 95"], [header, tagged + " private-data"],
                      [header, first + " 后端 RUST_FLV"], [header, tagged.replace("渲染 95", "渲染 121")],
                      [header, tagged.replace("flv", "hls")], ["SLGUEST 请求后端 MEDIA3", tagged]):
            result = run_report(*start, *tail, backend="RUST_FLV")
            self.assertFalse(result["test_ok"])
            self.assertNotIn("private-data", json.dumps(result))
        self.assertFalse(run_report(header, tagged, *tail)["test_ok"])
        self.assertFalse(run_report(tagged, *tail)["test_ok"])
        self.assertFalse(run_report(header, self.first + " 后端 RUST_FLV 渲染 95", self.quality + " 后端 RUST_FLV 渲染 95",
                                    self.source + " 后端 RUST_FLV 渲染 95", backend="RUST_FLV")["test_ok"])

    def test_cli_forwards_explicit_backend_without_changing_default_target_choice(self):
        argv = ["guest.py", "--serial", "emulator-0000", "--site", "huya", "--backend", "MEDIA_CODEC"]
        lines = ["SLGUEST 站点 huya", "SLGUEST 请求后端 MEDIA_CODEC",
                 record("起播", 1, "1/1", "1/1") + " 后端 MEDIA_CODEC 渲染 未知",
                 "SLGUEST 画质 无备选", "SLGUEST 线路 无备选", "OK (1 test)"]
        with (patch("sys.argv", argv), patch.object(guest, "identity", return_value={}),
              patch.object(guest, "adb", return_value="\n".join(lines).encode()) as adb,
              patch.object(guest.Path, "mkdir"), patch.object(guest.Path, "write_text") as write,
              patch("builtins.print")):
            guest.main()
            adb.assert_called_once_with("emulator-0000", "shell", "am", "instrument", "-w",
                                        "-e", "class", guest.CASE, "-e", "publicSite", "huya",
                                        "-e", "guestBackend", "MEDIA_CODEC", guest.RUNNER, timeout=210)
            result = json.loads(write.call_args.args[0])
            self.assertEqual(result["requested_backend"], "MEDIA_CODEC")
            self.assertIsNone(result["stages"][0]["first_rendered_ms"])
            self.assertTrue(result["test_ok"])
            self.assertFalse(result["all_switches_verified"])


class GuestTest(unittest.TestCase):
    def test_switches_share_session_and_keep_only_controlled_fields(self):
        result = run_report(
            record("起播", 1, "1/3", "1/5"),
            "unknown diagnostic private-data",
            record("画质", 2, "2/3", "1/2"),
            record("线路", 3, "2/3", "2/2"),
        )
        self.assertTrue(result["test_ok"])
        self.assertTrue(result["all_switches_verified"])
        self.assertNotIn("private-data", json.dumps(result))
        self.assertEqual(result["stages"][2]["source"], 2)
        self.assertEqual(result["stages"][2]["decoder"], "c2.test.avc.decoder")
        self.assertEqual(result["stages"][2]["first_callback_ms"], 120)
        self.assertEqual(result["subscriptions"], {})
        self.assertEqual(result["recovery"], {})

    def test_recovery_precedes_subscription_and_success_on_a_new_attempt(self):
        result = run_report(
            "SLGUEST 恢复 起播 尝试 1 线路 1 MEDIA3 OPEN NETWORK 自动 1 换线 0",
            record("起播", 2, "1/2", "1/2"),
            "SLGUEST 恢复 画质 尝试 3 线路 1 MEDIA3 DEMUX FORMAT 自动 1 换线 1",
            "SLGUEST 订阅 画质 保持",
            record("画质", 4, "2/2", "2/3"),
            "SLGUEST 恢复 线路 尝试 5 线路 3 MEDIA3 WATCHDOG TIMEOUT 自动 1 换线 0",
            "SLGUEST 订阅 线路 未观察",
            record("线路", 6, "2/2", "3/3"),
        )
        self.assertTrue(result["test_ok"])
        self.assertTrue(result["all_switches_verified"])
        self.assertEqual(result["subscriptions"], {"画质": "保持", "线路": "未观察"})
        self.assertEqual(result["recovery"]["画质"], dict(
            attempt=3, source=1, backend="MEDIA3", stage="DEMUX", reason="FORMAT", retries=1, fallbacks=1))
        self.assertEqual(result["recovery"]["起播"]["attempt"], 1)
        self.assertEqual(result["recovery"]["线路"]["source"], 3)

    def test_recovery_distinguishes_same_source_retry_from_rotation(self):
        def report(failed_source, retries, fallbacks, final):
            return run_report(
                f"SLGUEST 恢复 起播 尝试 2 线路 {failed_source} MEDIA3 OPEN NETWORK 自动 {retries} 换线 {fallbacks}",
                record("起播", 3, "1/1", f"{final}/3"), "SLGUEST 画质 无备选",
                "SLGUEST 订阅 线路 保持", record("线路", 4, "1/1", "2/3" if final == 3 else f"{final + 1}/3"),
            )
        self.assertTrue(report(2, 2, 1, 2)["test_ok"])
        self.assertTrue(report(2, 2, 2, 3)["test_ok"])
        self.assertFalse(report(2, 2, 2, 2)["test_ok"])
        self.assertFalse(report(1, 2, 2, 3)["test_ok"])
        self.assertFalse(report(1, 1, 1, 1)["test_ok"])

    def test_first_failure_survives_later_retry_on_different_source(self):
        report = run_report(
            record("起播", 1, "1/1", "1/4"), "SLGUEST 画质 无备选",
            "SLGUEST 恢复 线路 尝试 3 线路 3 MEDIA3 OPEN TIMEOUT 自动 2 换线 1 "
            "细分 timeout 首次 尝试 2 线路 2 MEDIA3 OPEN UNSUPPORTED redirect_domain",
            "SLGUEST 订阅 线路 保持", "SLGUEST 线路回退 目标 2 实际 3 尝试 4",
            "java.lang.IllegalStateException: 所选线路未生效或已回退", end="FAILURES!!!")
        self.assertFalse(report["test_ok"])
        item = report["recovery"]["线路"]
        self.assertEqual(item["detail"], "timeout")
        self.assertEqual(item["source"], 3)
        self.assertEqual(item["first_failure"], dict(
            attempt=2, source=2, backend="MEDIA3", stage="OPEN", reason="UNSUPPORTED", detail="redirect_domain"))
        self.assertEqual(report["fallback"]["actual"], 3)

    def test_detail_is_allowlisted_and_checked_against_failure_history(self):
        line = ("SLGUEST 恢复 起播 尝试 2 线路 2 MEDIA3 READ NETWORK 自动 2 换线 1 "
                "细分 http_503 首次 尝试 1 线路 1 MEDIA3 OPEN UNSUPPORTED redirect_path")

        def parse(message):
            return run_report(message, record("起播", 3, "1/1", "2/2"), "SLGUEST 画质 无备选",
                              "SLGUEST 订阅 线路 保持", record("线路", 4, "1/1", "1/2"))

        self.assertTrue(parse(line)["test_ok"])
        for original, change in (
                ("http_503", "http_600"), ("http_503", "http_503?private-data"),
                ("redirect_path", "redirect_origin/private-data"), ("redirect_path", "redirect_host"),
                ("尝试 1", "尝试 2"), ("尝试 1", "尝试 3"), ("线路 1", "线路 2"),
                ("OPEN", "DEMO"), ("UNSUPPORTED", "DENIED"), ("READ", "OUTPUT")):
            with self.subTest(change=change):
                result = parse(line.replace(original, change))
                self.assertFalse(result["test_ok"])
                self.assertNotIn("private-data", json.dumps(result))

        no_detail = ("SLGUEST 恢复 起播 尝试 1 线路 1 MEDIA3 DEMUX FORMAT 自动 1 换线 1 "
                     "细分 - 首次 尝试 1 线路 1 MEDIA3 DEMUX FORMAT -")
        self.assertTrue(parse(no_detail)["test_ok"])
        self.assertFalse(parse(no_detail.replace("FORMAT -", "MALFORMED -"))["test_ok"])

    def test_no_alternatives_or_missing_subscription_evidence(self):
        first = record("起播", 1, "0/0", "1/2")
        result = run_report(first, "SLGUEST 画质 无备选", "SLGUEST 订阅 线路 未观察",
                            record("线路", 2, "0/0", "2/2"))
        self.assertTrue(result["test_ok"])
        self.assertFalse(result["all_switches_verified"])
        self.assertEqual(result["subscriptions"], {"线路": "未观察"})
        self.assertFalse(run_report(first, "SLGUEST 订阅 画质 保持", "SLGUEST 画质 无备选",
                                    record("线路", 2, "0/0", "2/2"))["test_ok"])
        self.assertFalse(run_report(first, "SLGUEST 恢复 画质 尝试 2 线路 1 MEDIA3 OPEN NETWORK 自动 1 换线 0",
                                    "SLGUEST 画质 无备选", record("线路", 3, "0/0", "2/2"))["test_ok"])

    def test_terminal_recovery_or_subscription_restart_cannot_be_success(self):
        first = record("起播", 1, "1/2", "1/2")
        stopped = run_report(first, "SLGUEST 恢复 画质 尝试 2 线路 1 MEDIA3 OPEN DENIED 自动 0 换线 0",
                             "java.lang.IllegalStateException: 房间或播放不可用", end="FAILURES!!!")
        self.assertFalse(stopped["test_ok"])
        self.assertEqual(stopped["failure"], "房间或播放不可用")
        self.assertEqual(stopped["recovery"]["画质"]["retries"], 0)
        self.assertEqual(len(stopped["stages"]), 1)
        restarted = run_report(first, "SLGUEST 订阅 画质 重建",
                               "java.lang.IllegalStateException: 同房切换意外重建弹幕订阅",
                               record("画质", 2, "2/2", "1/2"), "SLGUEST 订阅 线路 保持",
                               record("线路", 3, "2/2", "2/2"))
        self.assertFalse(restarted["test_ok"])
        self.assertEqual(restarted["failure"], "同房切换意外重建弹幕订阅")
        self.assertEqual(restarted["subscriptions"], {"画质": "重建"})
        self.assertEqual(len(restarted["stages"]), 1)

    def test_recovery_whitelist_and_attempt_budget(self):
        recovery = "SLGUEST 恢复 画质 尝试 2 线路 1 MEDIA3 READ NETWORK 自动 1 换线 0"
        for original, bad in (
            ("MEDIA3", "OTHER"), ("READ", "SNIFF"), ("NETWORK", "private-data"),
            ("NETWORK", "DENIED"), ("NETWORK", "LIMITED"), ("READ", "DEMO"),
            ("尝试 2", "尝试 1"), ("尝试 2", "尝试 3"), ("尝试 2", "尝试 123456789"),
            ("线路 1", "线路 0"), ("线路 1", "线路 3"), ("线路 1", "线路 2"),
            ("自动 1", "自动 0"), ("自动 1", "自动 2"), ("换线 0", "换线 2"),
            ("换线 0", "换线 0 ?private-data"), ("画质", "线路"),
        ):
            with self.subTest(bad=bad):
                report = run_report(record("起播", 1, "1/2", "1/2"), recovery.replace(original, bad),
                                    "SLGUEST 订阅 画质 保持", record("画质", 3, "2/2", "1/2"),
                                    "SLGUEST 订阅 线路 保持", record("线路", 4, "2/2", "2/2"))
                self.assertFalse(report["test_ok"])
                self.assertFalse(report["all_switches_verified"])
                self.assertNotIn("private-data", json.dumps(report))

    def test_out_of_order_duplicate_partial_and_unknown_metadata_never_pass(self):
        first = record("起播", 1, "1/2", "1/2")
        quality = record("画质", 3, "2/2", "1/2")
        source = record("线路", 4, "2/2", "2/2")
        recovery = "SLGUEST 恢复 画质 尝试 2 线路 1 MEDIA3 READ NETWORK 自动 1 换线 0"
        q, s = "SLGUEST 订阅 画质 保持", "SLGUEST 订阅 线路 保持"
        for stages in (
            (q, first, quality, s, source),
            (first, recovery, recovery, q, quality, s, source),
            (first, q, recovery, quality, s, source),
            (first, q, q, quality, s, source),
            (first, q, quality, source),
            (first, quality, s, source),
            (first, q, quality, "SLGUEST 订阅 线路 private-data", source),
            (first, q, quality, s, source, "OK (1 test)"),
            (first, q, quality, s, source, "SLGUEST 订阅 线路 保持"),
            (first, q, quality, s, source, "SLGUEST 站点 douyu"),
        ):
            with self.subTest(stages=stages):
                report = run_report(*stages)
                self.assertFalse(report["test_ok"])
                self.assertNotIn("private-data", json.dumps(report))
        with self.assertRaises(ValueError):
            guest.read_report("", "private-data")

    def test_line_fallback_with_recovery_keeps_only_coherent_evidence(self):
        stages = [record("起播", 1, "1/1", "1/2"), "SLGUEST 画质 无备选",
                  "SLGUEST 恢复 线路 尝试 2 线路 2 MEDIA3 DECODER DECODER_INIT 自动 1 换线 1",
                  "SLGUEST 订阅 线路 保持"]
        fallback = "SLGUEST 线路回退 目标 2 实际 1 尝试 3"
        result = run_report(*stages, fallback)
        self.assertFalse(result["test_ok"])
        self.assertEqual(result["fallback"], dict(requested=2, actual=1, attempt=3))
        for bad in ("目标 1 实际 1 尝试 3", "目标 2 实际 3 尝试 3", "目标 2 实际 1 尝试 2"):
            rejected = run_report(*stages, "SLGUEST 线路回退 " + bad)
            self.assertFalse(rejected["test_ok"])
            self.assertIsNone(rejected["fallback"])

    def test_unavailable_options_are_not_counted_as_verified(self):
        for stages in (
            [record("起播", 1, "0/0", "1/1"), "SLGUEST 画质 无备选", "SLGUEST 线路 无备选"],
            [record("起播", 1, "1/1", "1/2"), "SLGUEST 画质 无备选", record("线路", 2, "1/1", "2/2")],
            [record("起播", 2, "1/2", "2/3"), record("画质", 3, "2/2", "1/1"), "SLGUEST 线路 无备选"],
        ):
            report = run_report(*stages)
            self.assertTrue(report["test_ok"])
            self.assertFalse(report["all_switches_verified"])

    def test_legacy_container_and_remote_direction(self):
        first = record("起播", 1, "2/3", "1/2").replace(" flv ", " ts ")
        line = record("线路", 3, "3/3", "2/3")
        success = run_report(first, record("画质", 2, "3/3", "3/3"), line)
        self.assertTrue(success["test_ok"])
        self.assertEqual(success["stages"][0]["container"], "ts")
        wrong_direction = run_report(first, record("画质", 2, "1/3", "1/2"), record("线路", 3, "1/3", "2/2"))
        self.assertFalse(wrong_direction["test_ok"])

    def test_rejects_false_positive_and_retains_only_completed_stages(self):
        first = record("起播", 1, "1/3", "1/2")
        quality = record("画质", 2, "2/3", "1/2")
        source = record("线路", 3, "2/3", "2/2")
        for stages in (
            (first, "SLGUEST 画质 无备选", source),
            (first, quality, "SLGUEST 线路 无备选"),
            (first, quality, source, source),
            (first, quality, source, "FAILURES!!!"),
            (first, quality, source.replace("decoder", "decoder?private-data")),
            (first, quality, record("线路", 2, "2/3", "2/2")),
            (first, quality, record("线路", 3, "2/3", "1/2")),
            (first, quality, record("线路", 3, "2/3", "2/2", session=2)),
            (first, quality, record("线路", 3, "2/3", "2/2", submitted=0)),
            (first, record("画质", 2, "3/3", "1/2"), source),
            (first, record("画质", 2, "2/2", "1/2"), record("线路", 3, "2/2", "2/2")),
            (first, quality, record("线路", 3, "1/3", "2/2")),
            (first, source, quality),
        ):
            with self.subTest(stages=stages):
                report = run_report(*stages)
                self.assertFalse(report["test_ok"])
                self.assertNotIn("private-data", json.dumps(report))
        partial = run_report(first, quality, end="FAILURES!!!")
        self.assertFalse(partial["test_ok"])
        self.assertEqual(len(partial["stages"]), 2)
        self.assertFalse(guest.read_report("OK (1 test)", "huya")["test_ok"])

    def test_fallback_is_not_a_success_and_unknown_errors_are_never_exported(self):
        report = run_report(record("起播", 1, "1/1", "1/2").replace(" flv ", " mpegts "),
                            "SLGUEST 画质 无备选", "SLGUEST 线路回退 目标 2 实际 1 尝试 3",
                            "java.lang.IllegalStateException: 所选线路未生效或已回退", end="FAILURES!!!")
        self.assertFalse(report["test_ok"])
        self.assertEqual("mpegts", report["stages"][0]["container"])
        self.assertEqual(1, report["fallback"]["actual"])
        self.assertEqual("所选线路未生效或已回退", report["failure"])
        unsafe = run_report("java.lang.IllegalStateException: private-data")
        self.assertNotIn("private-data", json.dumps(unsafe))

    def test_app_and_runner_hashes_match_without_recording_package_paths(self):
        for api in (23, 24, 34):
            def fake(serial, *cmd, **kwargs):
                if "getprop" in cmd:
                    return str(api).encode()
                if "dumpsys" in cmd:
                    return b"\n primaryCpuAbi=x86\r\n"
                if "pm" in cmd:
                    return f"package:/data/app/{cmd[-1]}-private-data/base.apk\r\n".encode()
                content = b"PK\x03\x04" + (b"test" if ".test-" in cmd[-1] else b"app")
                self.assertEqual("run-as" in cmd, api <= 24)
                if "run-as" in cmd:
                    return content
                return hashlib.sha256(content).hexdigest().encode() + b"  /private-data\n"

            with patch.object(guest, "adb", side_effect=fake):
                identity = guest.identity("emulator-0000")
                self.assertNotIn("private-data", json.dumps(identity))
                self.assertNotEqual(identity["apk_sha256"], identity["runner_sha256"])
                self.assertEqual(identity["api"], api)


if __name__ == "__main__":
    unittest.main()
