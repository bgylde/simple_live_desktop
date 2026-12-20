"""运行单个受控直播回放，只在确认的设备播放窗口统计进程 PSS。"""
import argparse
import datetime
import json
import math
from pathlib import Path
import re
import statistics
import subprocess
import sys
import threading
import time

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = "org.simplelive.player.test"
CASE = "org.simplelive.player.PlayerContinuityTest#uninterruptedPlayback"
LABELS = {"total": "TOTAL(?: PSS)?", "java": "Java Heap", "native": "Native Heap", "graphics": "Graphics"}
PROFILES = {"720p": (1280, 720, 30), "1080p30": (1920, 1080, 30),
            "1080p60": (1920, 1080, 60), "4k": (3840, 2160, 30)}
BACKENDS = ("MEDIA3", "MEDIA_CODEC", "RUST_FLV")
FAILURE_KINDS = {
    "稳态播放被打断，BUFFERING ": "buffering",
    "稳态播放被打断，RECOVERING ": "recovery",
    "播放失败，": "playback_failed",
    "等待播放状态超时，": "state_timeout",
    "连续播放不再出帧": "frames_stalled",
}


def memory(output):
    """API 24 使用 TOTAL，较新系统使用 TOTAL PSS。缺失项保留空值。"""
    result = {}
    for key, label in LABELS.items():
        m = re.search(r"^\s*" + label + r":\s*(\d+)\b", output, re.MULTILINE)
        result[key] = int(m[1]) if m else None
    return result if result["total"] is not None else None


def timed_memory(output, utc):
    """设备 /proc/uptime 与 elapsedRealtime 均含休眠，百分之一秒精度按保守上界处理。"""
    stamps = re.findall(r"^(\d+)\.(\d{2})\s+\d+\.\d+\s*$", output, re.MULTILINE)
    row = memory(output)
    if len(stamps) != 2 or not row:
        return None
    begin, end = (int(s) * 1000 + int(cs) * 10 for s, cs in stamps)
    if end < begin:
        return None
    return {"begin_ms": begin, "end_ms": end + 10, "utc": utc, **row}


def window_samples(rows, start_ms, end_ms):
    """只留整个采集区间落在正式窗口内的读数。文件不保存设备开机时刻。"""
    return [{"utc": row["utc"], "elapsed_s": (row["begin_ms"] - start_ms) / 1000,
             "capture_ms": row["end_ms"] - row["begin_ms"], **{k: row[k] for k in LABELS}}
            for row in rows if start_ms <= row["begin_ms"] and row["end_ms"] <= end_ms]


def first_delay(seconds, interval):
    # 大间隔长测按半个间隔开始，否则使用允许的最大间隔时只采得到两点。
    return interval / 2 if seconds >= 60 and interval * 4 > seconds else interval


def pss_coverage(times, elapsed_ms, seconds, interval):
    """按设备正式窗口分段，覆盖检查含窗口起点到首点和末点到终点的空白。"""
    long_run = seconds >= 60
    sections = [0] * (3 if long_run else 2)
    planned = math.ceil((seconds - first_delay(seconds, interval)) / interval)
    minimum = max(3, math.ceil(planned * 0.75)) if long_run else 2
    limit = min(2500 * interval, elapsed_ms * (0.4 if long_run else 0.6))
    stamps = [round(t * 1000) for t in times]
    for ms in stamps:
        if 0 <= ms < elapsed_ms:
            sections[ms * len(sections) // elapsed_ms] += 1
    gaps = [b - a for a, b in zip([0, *stamps], [*stamps, elapsed_ms])]
    widest = max(gaps)
    valid = (len(stamps) >= minimum and all(sections) and sum(sections) == len(stamps)
             and all(gap > 0 for gap in gaps[1:]) and widest <= limit)
    return {"ok": valid, "planned": planned, "minimum": minimum, "section_samples": sections,
            "max_gap_s": widest / 1000, "gap_limit_s": round(limit / 1000, 4)}


def summarize(rows, *, elapsed_ms=None, seconds=None, interval=None):
    result = {}
    for key in LABELS:
        points = [(row["elapsed_s"], row[key]) for row in rows if row[key] is not None]
        values = [value for _, value in points]
        if values:
            times = [t for t, _ in points]
            # 每项分别检查，不能把总计的覆盖程度用于缺失的分项。无窗口上下文时只给描述统计。
            coverage = None
            if elapsed_ms is not None and seconds is not None and interval is not None:
                coverage = pss_coverage(times, elapsed_ms, seconds, interval)
            # 用设备时间做线性拟合，跳过缺失项，允许不等间隔。
            slope = None
            if coverage and coverage["ok"] and len(points) >= 3:
                slope = round(statistics.linear_regression(times, values).slope * 60, 2)
            result[key] = {"median": statistics.median(values), "peak": max(values),
                           "first": values[0], "last": values[-1], "samples": len(values),
                           "coverage": coverage, "slope_kib_per_min": slope}
    return result


def check_metrics(raw, profile, backend, seconds, warmup, start_ms):
    """核对设备端统计及释放证据，输出字段采用白名单。"""
    def require(condition):
        if not condition:
            raise ValueError("回放统计不完整或与采样参数不符")

    def number(key, *, integer=True, nullable=False):
        value = raw[key]
        if nullable and value is None:
            return None
        require(type(value) is int or (not integer and type(value) is float))
        require(math.isfinite(value) and value >= 0)
        return value

    width, height, fps = PROFILES[profile]
    require(isinstance(raw, dict) and backend in BACKENDS)
    version = number("version")
    require(version in (1, 2))
    expected = {"profile": profile, "backend": backend, "session": 1, "attempt": 1,
                "source_index": 0, "width": width, "height": height, "opened": 1, "released": 1}
    for key, value in expected.items():
        require(type(raw[key]) is type(value) and raw[key] == value)
    result = {"version": version, **expected}
    for key in ("video_decoder", "audio_decoder"):
        require(re.fullmatch(r"[A-Za-z0-9_.-]{1,128}", raw[key]))
        result[key] = raw[key]
    require(re.fullmatch(r"[a-f0-9]{64}", raw["input_sha256"]))
    result["input_sha256"] = raw["input_sha256"]
    for key in ("first_keyframe_ms", "first_submit_ms", "first_callback_ms",
                "warmup_ms", "elapsed_ms", "samples", "submitted"):
        result[key] = number(key)
    result["first_render_ms"] = number("first_render_ms", nullable=True)
    for key in ("first_keyframe_ms", "first_submit_ms", "first_render_ms"):
        require(result[key] is None or result[key] <= result["first_callback_ms"])
    result["packet_fps"] = number("packet_fps", integer=False)
    require(abs(result["packet_fps"] - fps) <= 0.1)
    require(number("start_ms") == start_ms and number("end_ms") - start_ms == result["elapsed_ms"])
    require(result["warmup_ms"] >= warmup * 1000 and result["elapsed_ms"] >= seconds * 1000)
    require(result["submitted"] > 0 and result["samples"] > 0)
    rate = result["submitted"] * 1000 / result["elapsed_ms"]
    require(math.isclose(number("submitted_per_s", integer=False), rate))
    result["submitted_per_s"] = rate
    reference = backend == "MEDIA3"
    result["max_abs_skew_ms"] = number("max_abs_skew_ms", nullable=reference)
    dropped = number("late_drops", nullable=reference)
    result["late_drops"] = dropped
    result["decoder_drops"] = number("decoder_drops", nullable=not reference)
    ratio = number("late_drop_ratio", integer=False, nullable=reference)
    if reference:
        require(dropped is None and ratio is None and result["max_abs_skew_ms"] is None)
    else:
        require(result["decoder_drops"] is None)
        require(math.isclose(ratio, dropped / (result["submitted"] + dropped)))
    result["late_drop_ratio"] = ratio
    if version == 1:
        return result

    # v2 由仪器按输入视频包的实际 PTS 确定窗口两端的帧号。Media3 不提供同口径的边界。
    fields = ("cycle_ms", "frames_per_cycle", "start_pts_us", "end_pts_us",
              "start_frame_index", "end_frame_index", "expected_frames", "late_drop_expected_ratio")
    if reference:
        for key in fields:
            require(raw[key] is None)
            result[key] = None
        result["unaccounted_frames"] = None
        return result

    for key in fields:
        result[key] = number(key, integer=key != "late_drop_expected_ratio")
    require(result["cycle_ms"] == 12_032 and result["frames_per_cycle"] == fps * 12)

    def position(edge):
        cycle, pts = divmod(result[f"{edge}_pts_us"], result["cycle_ms"] * 1000)
        frame_cycle, index = divmod(result[f"{edge}_frame_index"], result["frames_per_cycle"])
        require(cycle == frame_cycle and (pts == 0) == (index == 0))
        return pts, index

    # 同一段样本逐轮平移，轮内相对顺序必须一致。不能用墙钟时长乘标称帧率。
    t0, i0 = position("start")
    t1, i1 = position("end")
    require((i0 == i1 and t0 == t1) or (i1 - i0) * (t1 - t0) > 0)
    require(result["start_pts_us"] < result["end_pts_us"])
    count = result["expected_frames"]
    require(count == result["end_frame_index"] - result["start_frame_index"] > 0)
    require(count >= result["submitted"] + dropped)
    require(math.isclose(result["late_drop_expected_ratio"], dropped / count))
    result["unaccounted_frames"] = count - result["submitted"] - dropped
    return result


class PlaybackReport:
    """只保留受控测试标记。仪器输出的其它行不落盘。"""
    def __init__(self, backend):
        self.window = threading.Event()
        self.backend = backend
        self.starts = []
        self.results = []
        self.playback = []
        self.success = False
        self.failure = None

    def read(self, pipe):
        summary = re.compile(rf"SLPLAY {self.backend} \d+ms 采样 \d+ 提交 \d+ 丢帧 \d+ 调度差绝对峰值 (?:\d+ms|未知)")
        for data in pipe:
            line = data.decode("utf-8", "replace").strip()
            start = re.fullmatch(rf"SLPLAY WINDOW {self.backend} (\d{{1,16}})", line)
            if start:
                self.starts.append(int(start[1]))
                self.window.set()
            elif line.startswith("SLPLAY METRICS "):
                self.results.append(line.removeprefix("SLPLAY METRICS "))
            elif summary.fullmatch(line):
                self.playback.append(line)
            elif line == "OK (1 test)":
                self.success = True
            elif self.failure is None and line.startswith("java.lang.IllegalStateException: "):
                message = line.removeprefix("java.lang.IllegalStateException: ")
                self.failure = next((kind for prefix, kind in FAILURE_KINDS.items()
                                     if message.startswith(prefix)), None)

    def verified(self, args):
        if self.failure or not self.success or len(self.starts) != 1 or len(self.results) != 1 or not self.playback:
            return None
        try:
            raw = json.loads(self.results[0])
            metrics = check_metrics(raw, args.profile, args.backend, args.seconds, args.warmup, self.starts[0])
            # 只比较最后一个窗口边界，前面可能已有多条按分钟累计的进度。
            drops = metrics["decoder_drops" if args.backend == "MEDIA3" else "late_drops"]
            skew = metrics["max_abs_skew_ms"]
            peak = "未知" if skew is None else f"{skew}ms"
            summary = (f"SLPLAY {args.backend} {metrics['elapsed_ms']}ms 采样 {metrics['samples']} "
                       f"提交 {metrics['submitted']} 丢帧 {drops} 调度差绝对峰值 {peak}")
            return metrics if self.playback[-1] == summary else None
        except (TypeError, KeyError, ValueError, OverflowError, RecursionError):
            return None


def stop_instrumentation(job, adb):
    """保留本轮中止原因。设备已断开时，清理失败不能盖掉原有错误。"""
    try:
        job.terminate()
    except OSError:
        pass
    try:
        subprocess.run(adb + ["am", "force-stop", PACKAGE], capture_output=True, timeout=10)
    except (OSError, subprocess.SubprocessError):
        pass


def main():
    cli = argparse.ArgumentParser()
    cli.add_argument("--serial", required=True)
    cli.add_argument("--profile", required=True, choices=PROFILES)
    cli.add_argument("--backend", required=True, choices=BACKENDS)
    cli.add_argument("--seconds", type=int, default=300, help="正式采样秒数，不含预热")
    cli.add_argument("--warmup", type=int, default=0, help="确认出画后预热秒数")
    cli.add_argument("--interval", type=int, default=10)
    args = cli.parse_args()
    if not (25 <= args.seconds <= 43200 and 0 <= args.warmup <= 43200 and 3 <= args.interval <= args.seconds // 3):
        cli.error("采样时长须为 25 到 43200 秒，预热 0 到 43200 秒，间隔至少 3 秒且不超过采样时长的三分之一")
    target = ROOT / "target/android/continuity"
    target.mkdir(parents=True, exist_ok=True)
    adb = ["adb", "-s", args.serial, "shell"]

    def shell(*cmd):
        return subprocess.run(adb + list(cmd), check=True, capture_output=True, timeout=15).stdout.decode(
            "utf-8", "replace").strip()

    sdk = int(shell("getprop", "ro.build.version.sdk"))
    if not shell("pm", "path", PACKAGE).startswith("package:"):
        sys.exit("请先安装对应分辨率的 core-player 仪器测试 APK")
    setup = ["am", "instrument", "-w", "-e", "class", CASE, "-e", "matrixSeconds", str(args.seconds),
             "-e", "matrixWarmup", str(args.warmup), "-e", "matrixProfile", args.profile,
             "-e", "matrixBackend", args.backend, PACKAGE + "/androidx.test.runner.AndroidJUnitRunner"]
    utc = datetime.timezone.utc
    now = datetime.datetime.now(utc)
    report = PlaybackReport(args.backend)
    rows = []
    failure = None
    timeout = time.monotonic() + args.warmup + args.seconds + 100
    with subprocess.Popen(adb + setup, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL) as job:
        reader = threading.Thread(target=report.read, args=(job.stdout,), daemon=True)
        reader.start()
        try:
            while not report.window.wait(0.25):
                if job.poll() is not None:
                    break
                if time.monotonic() > timeout:
                    raise TimeoutError("等待正式采样窗口超时")
            start = time.monotonic()
            due = start + first_delay(args.seconds, args.interval)
            while job.poll() is None:
                if time.monotonic() > timeout:
                    raise TimeoutError("等待仪器测试超时")
                try:
                    job.wait(timeout=max(0, min(due, timeout) - time.monotonic()))
                    break
                except subprocess.TimeoutExpired:
                    pass
                if due >= start + args.seconds or time.monotonic() >= timeout:
                    due = timeout
                    continue
                stamp = datetime.datetime.now(utc).isoformat()
                try:
                    data = shell(f"cat /proc/uptime && dumpsys meminfo {PACKAGE} && cat /proc/uptime")
                    row = timed_memory(data, stamp)
                except (subprocess.TimeoutExpired, subprocess.CalledProcessError):
                    # 单次内存采集失败只留下缺口。已取得的有效读数仍可保留。
                    row = None
                if row:
                    rows.append(row)
                due += args.interval
                while due <= time.monotonic():
                    due += args.interval
            reader.join(timeout=5)
        except (TimeoutError, KeyboardInterrupt) as reason:
            failure = "interrupted" if isinstance(reason, KeyboardInterrupt) else "host_timeout"
            stop_instrumentation(job, adb)
        except BaseException:
            stop_instrumentation(job, adb)
            raise
    if job.returncode != 0 and failure is None:
        failure = report.failure or "instrument_exit"
    metrics = report.verified(args) if failure is None and not reader.is_alive() else None
    samples = []
    pss = {}
    if metrics:
        start_ms = report.starts[0]
        samples = window_samples(rows, start_ms, start_ms + metrics["elapsed_ms"])
        pss = summarize(samples, elapsed_ms=metrics["elapsed_ms"], seconds=args.seconds, interval=args.interval)
    pss_ok = "total" in pss and pss["total"]["coverage"]["ok"]
    if not metrics:
        failure = failure or report.failure or "incomplete_playback"
    elif not pss_ok:
        failure = "insufficient_pss"
    result = {"utc": now.isoformat(), "api": sdk, "backend": args.backend, "profile": args.profile,
              "requested_s": args.seconds, "warmup_s": args.warmup, "interval_s": args.interval,
              "playback_ok": bool(metrics), "pss_ok": pss_ok,
              "playback": report.playback, "metrics": metrics, "failure": failure,
              "pss_kib": pss, "samples_kib": samples}
    stem = f"{now:%Y%m%dT%H%M%S%fZ}-api{sdk}-{args.profile}-{args.backend}"
    path = target / (stem + ".json")
    path.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(path.relative_to(ROOT))
    print(report.playback[-1] if report.playback else "缺少完整播放记录")
    print("PSS KiB", result["pss_kib"].get("total"))
    if failure == "interrupted":
        raise KeyboardInterrupt
    if failure:
        sys.exit(f"回放或内存采样未完成（{failure}），请检查测试 APK 与参数并单独复现该仪器用例")


if __name__ == "__main__":
    main()
