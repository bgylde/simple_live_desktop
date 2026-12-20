"""在指定模拟器上交错测量 TV 首页首个输入响应与遥控确认本地频道到首帧的耗时。"""
import argparse
import datetime as dt
import hashlib
import json
import math
from pathlib import Path
import re
import statistics
import subprocess
import sys
import zipfile

import guest
import startup


CASE = "org.simplelive.tv.TvInputTimingTest"
MODES = ("home", "enter")
HOME = re.compile(
    r"SLTVTIME (home|enter) ([0-9]{1,18}) ([0-9]{1,18}) ([0-9]{1,18}) ([0-9]{1,18}) ([0-9]{1,18}) "
    r"([0-9]{1,5})x([0-9]{1,5})@([0-9]{1,6})")
FRAME = re.compile(
    r"SLTVFRAME ([0-9]{1,18}) ([0-9]{1,18}) (-|[0-9]{1,12}) (-|[0-9]{1,12}) ([0-9]{1,12}) "
    r"(MEDIA3|MEDIA_CODEC|RUST_FLV) ([A-Za-z0-9_.-]{1,128})")
FAILED = re.compile(r"SLTVFAIL (launch|home_focus|home_input|home_content|navigation|enter|playback|restarted|pixels)")
HOME_TIMES = ("process_to_activity_ms", "process_to_content_ms", "process_to_focus_ms",
              "activity_to_content_ms", "activity_to_key_ms", "activity_to_focus_ms", "key_to_focus_ms")
ENTER_TIMES = ("confirm_to_attempt_ms", "attempt_to_submit_ms", "attempt_to_render_ms", "attempt_to_callback_ms",
               "confirm_to_render_ms", "confirm_to_callback_ms")
METHOD = {
    "home": "Process.getStartElapsedRealtime 起点含测试进程启动、仪器和 JUnit 初始化。"
            "Activity 起点为同进程首次 startActivitySync 调用前。content 为第一张合成卡片预绘制。"
            "focus 为首页首个遥控右键从推荐移至分类的焦点回调。主口径取 home 组。",
    "enter": "enter 组同样启动首页，再用遥控选择离线频道 1。confirm 为发送确认键前，"
             "attempt 为播放器 Metrics.startMs。render 为播放器提供的呈现时间代理，callback 为首帧回调。"
             "PixelCopy 只在回调后验证合成画面，不计入耗时，不保留像素。",
    "limits": "调试包、模拟器、本地 FLV，包含测试框架开销。缺少线上取票、网络及物理屏幕测量。"
              "不据此判定发行版、硬解或真实电视达标。",
    "statistics": "每个样本独立停止并启动测试进程，奇偶轮交替顺序。P50 为中位数，P95 用向上取整秩。"
                  "无预热丢弃或慢值裁剪。失败逐条记录且不计入耗时分位数，缺测单列。",
}


def schedule(rounds):
    for number in range(1, rounds + 1):
        for mode in (MODES if number % 2 else MODES[::-1]):
            yield number, mode


def parse(output, mode, last_start=0):
    """只保留受控测量字段。开机时钟只在内存中用于核验每次进程启动。"""
    events = []
    ended = False
    for raw in output.splitlines():
        line = raw.strip()
        if line.startswith("SLTV"):
            if ended or len(line) > 320:
                return {"failure": "invalid_report"}, last_start
            if failure := FAILED.fullmatch(line):
                return {"failure": failure[1]}, last_start
            events.append(line)
        elif line == "OK (1 test)" and not ended:
            ended = True
        elif line.startswith(("OK (", "FAILURES", "INSTRUMENTATION_FAILED", "INSTRUMENTATION_ABORTED",
                              "java.lang.", "Process crashed")):
            return {"failure": "instrumentation"}, last_start
    if not ended or mode not in MODES or len(events) != (1 if mode == "home" else 2):
        return {"failure": "incomplete_report"}, last_start
    first = HOME.fullmatch(events[0])
    if not first or first[1] != mode:
        return {"failure": "invalid_report"}, last_start
    process, launch, content, key, focus, width, height, mhz = map(int, first.groups()[1:])
    if process <= last_start:
        return {"failure": "process_not_fresh"}, last_start
    if not process <= launch <= key <= focus or content < launch or min(width, height, mhz) <= 0:
        return {"failure": "invalid_clock"}, last_start
    row = dict(failure=None, width=width, height=height, refresh_millihz=mhz,
               process_to_activity_ms=launch - process, process_to_content_ms=content - process,
               process_to_focus_ms=focus - process, activity_to_content_ms=content - launch,
               activity_to_key_ms=key - launch, activity_to_focus_ms=focus - launch, key_to_focus_ms=focus - key)
    if mode == "enter":
        frame = FRAME.fullmatch(events[1])
        if not frame:
            return {"failure": "invalid_frame"}, process
        confirm, start, submitted, rendered, callback = (int(v) if v != "-" else None for v in frame.groups()[:5])
        if not max(content, focus) <= confirm <= start or (rendered is not None and rendered > callback):
            return {"failure": "invalid_clock"}, process
        offset = start - confirm
        row.update(backend=frame[6], decoder=frame[7], confirm_to_attempt_ms=offset,
                   attempt_to_submit_ms=submitted, attempt_to_render_ms=rendered, attempt_to_callback_ms=callback,
                   confirm_to_render_ms=None if rendered is None else offset + rendered,
                   confirm_to_callback_ms=offset + callback)
    return row, process


def summarize(rows, mode):
    group = [row for row in rows if row["mode"] == mode]
    valid = [row for row in group if row["failure"] is None]
    summary = {"attempts": len(group), "failures": len(group) - len(valid)}
    for metric in HOME_TIMES + (ENTER_TIMES if mode == "enter" else ()):
        values = sorted(row[metric] for row in valid if row.get(metric) is not None)
        n = len(values)
        summary[metric] = dict(n=n, missing=len(valid) - n,
                               p50=statistics.median(values) if n else None,
                               p95=values[math.ceil(n * .95) - 1] if n else None)
    return summary


def sample(serial, mode, last_start):
    try:
        guest.adb(serial, "shell", "am", "force-stop", guest.APP)
        raw = guest.adb(serial, "shell", "am", "instrument", "-w", "-e", "class", CASE,
                        "-e", "tvInputTiming", mode, guest.RUNNER, timeout=120)
    except subprocess.TimeoutExpired:
        return {"failure": "adb_timeout"}, last_start
    except (OSError, subprocess.SubprocessError):
        return {"failure": "adb_failed"}, last_start
    return parse(raw.decode("utf-8", "replace"), mode, last_start)


def run(serial, rounds, check_build):
    if not re.fullmatch(r"emulator-[1-9][0-9]{3,4}", serial) or not 1 <= rounds <= 20:
        raise ValueError("需指定本机模拟器和 1 至 20 轮")
    identity = guest.identity(serial)
    if identity["api"] < 24:
        raise ValueError("API 过低")
    if check_build:
        root = guest.OUT / "build/app-tv/outputs/apk"
        verified = startup.apk_info((root / "debug/app-tv-debug.apk").read_bytes())
        runner = root / "androidTest/debug/app-tv-debug-androidTest.apk"
        with runner.open("rb") as stream:
            if (verified["apk_sha256"] != identity["apk_sha256"]
                    or hashlib.file_digest(stream, "sha256").hexdigest() != identity["runner_sha256"]):
                raise ValueError("需要一致的本机测试构建")
        identity.update(verified)
    now = dt.datetime.now(dt.timezone.utc)
    path = guest.OUT / "tv-input" / f"{now:%Y%m%dT%H%M%S%fZ}-api{identity['api']}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    print(path.relative_to(guest.ROOT), flush=True)
    rows = []
    report = dict(utc=now.isoformat(), **identity, rounds=rounds, method=METHOD, samples=rows)
    last_start = 0
    try:
        for number, mode in schedule(rounds):
            row, last_start = sample(serial, mode, last_start)
            rows.append(dict(round=number, mode=mode, **row))
            report["summary"] = {kind: summarize(rows, kind) for kind in MODES}
            path.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
            metric = "process_to_focus_ms" if mode == "home" else "confirm_to_callback_ms"
            print(number, mode, row["failure"] or f"{metric}={row[metric]}", flush=True)
    finally:
        guest.adb(serial, "shell", "am", "force-stop", guest.APP)
    print(json.dumps(report["summary"], indent=2))
    return int(any(row["failure"] for row in rows))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True, help="专用模拟器，已安装 TV Debug 和仪器测试 APK")
    parser.add_argument("--rounds", type=int, default=20, help="每轮首页、进房各一次，默认 20 轮")
    parser.add_argument("--check-build", action="store_true", help="同时核对本机 APK 和离线素材摘要")
    args = parser.parse_args()
    try:
        sys.exit(run(args.serial, args.rounds, args.check_build))
    except (startup.Invalid, ValueError, OSError, subprocess.SubprocessError, zipfile.BadZipFile):
        sys.exit("请检查模拟器、TV 调试包与测试包、轮数和报告目录")
