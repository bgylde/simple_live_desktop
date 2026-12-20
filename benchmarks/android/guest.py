"""对一个指定站点运行一次 Android TV 访客抽测，仅输出固定字段。"""
import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "target/android"
APP = "com.xycz.simple_live_tv.debug"
RUNNER = APP + ".test/androidx.test.runner.AndroidJUnitRunner"
CASE = "org.simplelive.tv.TvGuestPlaybackTest"
SITES = ("huya", "douyu", "bilibili", "douyin")
STAGES = ("起播", "画质", "线路")
BACKENDS = ("MEDIA3", "MEDIA_CODEC", "RUST_FLV")
BACKEND = "(" + "|".join(BACKENDS) + ")"
BACKEND_MISMATCH = "实际播放后端与请求不符"
SOURCE_FALLBACK = "所选线路未生效或已回退"
QUALITY_FALLBACK = "指定画质阶段发生自动换线"
QUALITY_RESTORED = "所选画质未出画，已恢复原画质"
SOURCE_ORDER = re.compile(
    r"SLGUEST 选线 (起播|画质|线路) 总数 ([1-9][0-9]{0,4}) 顺序 ([1-9][0-9]{0,4}(?:,[1-9][0-9]{0,4}){0,3})"
)
RECORD = re.compile(
    r"SLGUEST (起播|画质|线路) 会话 ([0-9]+) 尝试 ([0-9]+) 画质 ([0-9]+)/([0-9]+) 线路 ([0-9]+)/([0-9]+) "
    r"(flv|hls|mpegts|ts|fmp4|其他) (AVC|HEVC|AV1|其他) ([0-9]+)×([0-9]+) "
    r"([a-zA-Z0-9_.-]{1,128}|未知) 首帧回调 ([0-9]+)ms 提交 ([0-9]+)"
    + r"(?: 后端 " + BACKEND + r" 渲染 ([0-9]{1,10}|未知))?"
    + r"(?: 恢复原画质 目标 ([1-9][0-9]{0,4}))?"
)
FAILURES = (
    "访客受限", "需要验证", "请求限流", "房间离线", "没有可用线路", "取票网络错误", "取票格式异常",
    BACKEND_MISMATCH,
    "同房切换意外重建弹幕订阅",
    "指定画质不可选", "指定线路不可选",
    "窗口未就绪", "播放窗口已离开前台", "隔离存储不可用", "房间或播放不可用", "控制栏未打开",
    "未观察到新尝试持续提交画面", "切换时更换了房间会话", "目标按钮未获得焦点", "选项未展示",
    "当前选项未聚焦", "方向键未切至相邻选项", "操作时原线路已变化，不能作为切换对照",
    "选择窗口未关闭", "选择结果未返回", "未取得所选画质的新票据", "切换线路时票据已刷新",
    "房间或票据已变化", SOURCE_FALLBACK, QUALITY_FALLBACK, QUALITY_RESTORED, "推荐页无可用公开直播，停止该站本轮检查",
    "分类页无可用公开直播，停止该站本轮检查", "需要独立访客会话", "请使用独立的调试包",
)
FAILURE_STAGE = r"(OPEN|READ|DEMUX|DECODER|VIDEO_OUTPUT|AUDIO_OUTPUT|OUTPUT_START|OUTPUT|WATCHDOG|END_OF_INPUT|DEMO)"
FAILURE_REASON = (
    r"(NETWORK|TIMEOUT|END_OF_INPUT|UNSEEKABLE|FORMAT|UNSUPPORTED|MALFORMED|INVALID_INPUT|DECODER_INIT|"
    r"DECODING|HEVC_UNAVAILABLE|FROZEN|NO_AUDIO|EXPIRED|DENIED|LIMITED|OFFLINE|CANCELLED)"
)
FAILURE_FIELDS = r"尝试 ([0-9]{1,8}) 线路 ([0-9]{1,5}) " + " ".join((BACKEND, FAILURE_STAGE, FAILURE_REASON))
# PlaybackChecks.progressSummary 追加到固定错误分类后。不导出异常原文、未知后缀或组件名。
PROGRESS = re.compile(
    r"会话 (?P<session>[0-9]{1,10}) 尝试 (?P<attempt>[0-9]{1,8}) "
    r"(?P<phase>IDLE|PREPARING|PLAYING|BUFFERING|PAUSED|RECOVERING|FAILED|SUSPENDED) (?:null|" + BACKEND + r") "
    r"视频解码器 (?:true|false) 音频解码器 (?:true|false) 关键帧 (?:[0-9]{1,10}|null) "
    r"提交 (?P<submitted>[0-9]{1,12}) 首帧 (?:[0-9]{1,10}|null) "
    r"最近故障 (?:null/null|" + FAILURE_STAGE + "/" + FAILURE_REASON + ")"
)
AUDIO_DETAILS = ("audio_decode", "audio_input", "audio_enqueue", "audio_output", "audio_oversize",
                 "audio_dequeue", "audio_buffer", "audio_release",
                 "audio_track", "audio_changed", "audio_write", "audio_play")
FLV_REASONS = {
    "flv_truncated": "MALFORMED",
    "flv_invalid_header": "MALFORMED",
    "flv_invalid_tag": "MALFORMED",
    "flv_previous_size": "MALFORMED",
    "flv_size_limit": "MALFORMED",
    "flv_unsupported_codec": "UNSUPPORTED",
    "flv_unsupported_config": "UNSUPPORTED",
    "flv_invalid_config": "MALFORMED",
    "flv_missing_config": "MALFORMED",
    "flv_invalid_sample": "MALFORMED",
    "flv_invalid_keyframe": "MALFORMED",
    "flv_timestamp_overflow": "MALFORMED",
}
DETAIL = (r"(-|redirect_(?:format|protocol|origin|domain|port|path|limit)|http_[1-5][0-9]{2}|"
          r"invalid_input|unsupported_codec|tls|network|timeout|expired|" + "|".join((*AUDIO_DETAILS, *FLV_REASONS)) + ")")
RECOVERY = re.compile(
    r"SLGUEST 恢复 (起播|画质|线路) " + FAILURE_FIELDS + r" 自动 ([0-9]{1,8}) 换线 ([0-9]{1,8})"
    + r"(?: 细分 " + DETAIL + " 首次 " + FAILURE_FIELDS + " " + DETAIL + ")?"
)
SUBSCRIPTION = re.compile(r"SLGUEST 订阅 (画质|线路) (保持|重建|未观察)")
FALLBACK = re.compile(r"SLGUEST 线路回退 目标 ([0-9]{1,5}) 实际 ([0-9]{1,5}) 尝试 ([0-9]{1,8})")
# 读取句柄已释放时也可能报告 CANCELLED，并按网络中断执行恢复。
TERMINAL_REASONS = {"NO_AUDIO", "EXPIRED", "DENIED", "LIMITED", "OFFLINE"}


def adb(serial, *args, timeout=20):
    return subprocess.run(["adb", "-s", serial, *args], capture_output=True, timeout=timeout, check=True).stdout


def identity(serial):
    """只有预先安装好的调试包可以运行。核对两个 APK 后再对站点发起请求。"""
    api = adb(serial, "shell", "getprop", "ro.build.version.sdk").strip()
    arch = re.search(rb"^\s*primaryCpuAbi=(\S+)\s*$", adb(serial, "shell", "dumpsys", "package", APP), re.M)
    if not re.fullmatch(rb"[0-9]{2}", api) or not arch or arch[1] not in (
            b"x86", b"x86_64", b"armeabi-v7a", b"arm64-v8a"):
        raise ValueError("设备版本或应用 ABI 不可用")
    result = dict(api=int(api), abi=arch[1].decode("ascii"))
    for package, key in ((APP, "apk_sha256"), (APP + ".test", "runner_sha256")):
        path = adb(serial, "shell", "pm", "path", package).decode("utf-8", "replace").strip()
        if not re.fullmatch(r"package:/data/app/[A-Za-z0-9_./~+=-]+/base\.apk", path):
            raise ValueError("请先安装完整的 TV 调试包和仪器测试包")
        src = path.removeprefix("package:")
        if result["api"] in (23, 24):
            # 旧盒子可能没有 sha256sum，用主机校验调试 APK，兼容慢速网络调试。
            blob = adb(serial, "exec-out", "run-as", APP, "cat", src, timeout=120)
            if not blob.startswith(b"PK\x03\x04"):
                raise ValueError("无法校验测试包")
            digest = hashlib.sha256(blob).hexdigest()
        else:
            digest = adb(serial, "shell", "sha256sum", src, timeout=60).decode("ascii").split(" ", 1)[0]
            if not re.fullmatch(r"[0-9a-f]{64}", digest):
                raise ValueError("无法读取测试包摘要")
        result[key] = digest
    return result


def adjacent(current, count):
    """与遥控器测试一致，优先向下，仅在末项时向上。"""
    if count < 2:
        return None
    return current + 1 if current < count else current - 1


def recovered(last, attempt, source, count, selected, order=None):
    """批准重试不等于已经出画。终止故障只可作为失败诊断。"""
    if not last:
        return not order or source == selected
    if (not selected or count < 1 or last["attempt"] >= attempt or last["source"] > count or not last["retries"]
            or last["reason"] in TERMINAL_REASONS or last["stage"] == "DEMO"):
        return False
    switches = last["fallbacks"]
    if order:
        # 新测试包回显按设备和近期失败排过序的原菜单序号。重试不消耗下一条候选。
        if switches >= len(order) or source != order[switches]:
            return False
        if source == last["source"]:
            return last["retries"] > switches
        return switches > 0 and last["source"] == order[switches - 1]
    # 旧包没有候选顺序，只会按菜单序号向后轮转。
    if (switches and count == 1) or source != (selected - 1 + switches) % count + 1:
        return False
    # 发生过换线后，最后一次动作可能是原线路重试，也可能是轮转到下一条。
    if source == last["source"]:
        return last["retries"] > switches
    return switches > 0 and source == last["source"] % count + 1


def restored_quality(last, attempt, order):
    """恢复使用旧票据。失败序号只属于试播档位，不能用原画质的线路数校验。"""
    if not last or "first_failure" not in last or last["attempt"] + 1 != attempt:
        return False
    switches = last["fallbacks"]
    trial = order or [1]
    return (last["reason"] not in TERMINAL_REASONS and last["retries"] > switches
            and switches < len(trial) and last["source"] == trial[switches])


def recovery_item(match, prior_attempt, selected):
    """新测试包成对报告首末失败，旧版仅有末次。两种格式均不接受附加自由文本。"""
    def failure(offset):
        return dict(attempt=int(match[offset]), source=int(match[offset + 1]),
                    backend=match[offset + 2], stage=match[offset + 3], reason=match[offset + 4])

    last = failure(2)
    retries, fallbacks = int(match[7]), int(match[8])
    if (last["source"] < 1 or last["attempt"] <= prior_attempt
            or not fallbacks <= retries <= last["attempt"] - prior_attempt):
        return None
    if match[9] is not None:
        first = failure(10)
        for entry, detail in ((last, match[9]), (first, match[15])):
            if detail in FLV_REASONS:
                if (entry["backend"] != "RUST_FLV" or entry["stage"] != "DEMUX"
                        or entry["reason"] != FLV_REASONS[detail]):
                    return None
            elif detail in AUDIO_DETAILS:
                if (entry["backend"] == "MEDIA3" or entry["stage"] != "AUDIO_OUTPUT"
                        or entry["reason"] != "FORMAT"):
                    return None
            elif detail != "-" and entry["stage"] not in ("OPEN", "READ"):
                return None
            entry["detail"] = None if detail == "-" else detail
        if (first["source"] != selected or not prior_attempt < first["attempt"] <= last["attempt"]
                or first["stage"] == "DEMO" or retries > last["attempt"] - first["attempt"] + 1):
            return None
        if first["attempt"] == last["attempt"]:
            if first != last:
                return None
        elif not retries or first["reason"] in TERMINAL_REASONS:
            return None
        last["first_failure"] = first
    return dict(last, retries=retries, fallbacks=fallbacks)


def option_index(value):
    if not re.fullmatch(r"[1-9]|[12][0-9]|3[0-2]", value):
        raise argparse.ArgumentTypeError("请使用 1 至 32 的十进制序号")
    return int(value)


def read_report(output, site, quality_index=None, source_index=None, backend=None, room_index=None,
                category_index=None):
    """丢弃原始输出、异常、窗口文本和未知行。保留失败前已完成的阶段。"""
    if site not in SITES:
        raise ValueError("未知站点")
    if backend is not None and backend not in BACKENDS:
        raise ValueError("指定后端无效")
    awaiting_backend = backend is not None
    if room_index is not None and (type(room_index) is not int or not 1 <= room_index <= 32):
        raise ValueError("推荐序号无效")
    if category_index is not None and (type(category_index) is not int or not 1 <= category_index <= 32):
        raise ValueError("分类序号无效")
    expected_site = f"SLGUEST 站点 {site}"
    if category_index is not None:
        expected_site += f" 分类序号 {category_index} 房间序号 {room_index or 1}"
    elif room_index is not None:
        expected_site += f" 推荐序号 {room_index}"
    requested = {"画质": quality_index, "线路": source_index}
    if any(i is not None and (type(i) is not int or not 1 <= i <= 32) for i in requested.values()):
        raise ValueError("指定序号无效")
    explicit = any(requested.values())
    awaiting_targets = explicit
    records = []
    orders = {}
    recovery = {}
    subscriptions = {}
    failure = fallback = failure_state = None
    started = finished = invalid = False
    for line in output.splitlines():
        line = line.strip()
        if line.startswith("java.lang.IllegalStateException: "):
            message = line.removeprefix("java.lang.IllegalStateException: ")
            if failure is None:
                failure = message if message in FAILURES else "应用检查异常"
                reason, _, state = message.partition(" ")
                if reason in FAILURES and (progress := PROGRESS.fullmatch(state)):
                    failure = reason
                    failure_state = dict(session=int(progress["session"]), attempt=int(progress["attempt"]),
                                         phase=progress["phase"], submitted=int(progress["submitted"]))
            invalid = True
        if invalid:
            continue
        if line == "OK (1 test)":
            invalid = finished or not started or len(records) != len(STAGES)
            finished = True
            continue
        if line.startswith(("FAILURES", "INSTRUMENTATION_FAILED", "INSTRUMENTATION_ABORTED", "OK (")):
            invalid = True
            continue
        if not line.startswith("SLGUEST"):
            continue
        if line == expected_site:
            invalid = started or finished
            started = True
            continue
        if not started or finished or len(records) >= len(STAGES) or len(line) > 320:
            invalid = True
            continue
        # 回显必须是站点之后的首条记录。旧包忽略参数、参数错位或重复回显均不能通过。
        if awaiting_targets:
            invalid = line != f"SLGUEST 指定 画质 {quality_index or 0} 线路 {source_index or 0}"
            awaiting_targets = False
            continue
        if awaiting_backend:
            invalid = line != f"SLGUEST 请求后端 {backend}"
            awaiting_backend = False
            continue

        stage = STAGES[len(records)]
        previous = next((r for r in reversed(records) if r["status"] == "ok"), None)
        prior_attempt = previous["attempt"] if previous else 0
        # 切画质后线路列表可能改变，必须以实际完成的前一阶段为基准。
        target = requested.get(stage)
        if target is not None:
            item = "quality" if stage == "画质" else "source"
            count = "qualities" if stage == "画质" else "sources"
            if target == previous[item] or target > previous[count]:
                invalid = True
                continue
        selected = (target or adjacent(previous["source"], previous["sources"])) if stage == "线路" else 1
        if m := SOURCE_ORDER.fullmatch(line):
            total, order = int(m[2]), list(map(int, m[3].split(",")))
            if (m[1] != stage or stage in orders or stage in recovery or stage in subscriptions
                    or len(order) != min(total, 4) or len(set(order)) != len(order) or max(order) > total
                    or (stage == "线路" and (order[0] != selected or total != previous["sources"]))):
                invalid = True
                continue
            orders[stage] = (total, order)
            continue
        total, order = orders.get(stage, (None, None))
        if order:
            selected = order[0]
        if m := RECOVERY.fullmatch(line):
            entry = recovery_item(m, prior_attempt, selected)
            if (m[1] != stage or stage in recovery or stage in subscriptions or not entry
                    or (order and (entry["source"] not in order or "first_failure" not in entry))
                    or (stage == "线路" and entry["source"] > previous["sources"])):
                invalid = True
                continue
            recovery[stage] = entry
        elif m := SUBSCRIPTION.fullmatch(line):
            if m[1] != stage or stage in subscriptions:
                invalid = True
                continue
            subscriptions[stage] = m[2]
            invalid = m[2] == "重建"
        elif match := FALLBACK.fullmatch(line):
            # 旧测试包在回退时没有输出该阶段的出画记录。
            chosen, actual, attempt = map(int, match.groups())
            if (stage == "线路" and chosen == selected
                    and chosen != actual and 1 <= actual <= previous["sources"] and attempt > prior_attempt
                    and recovered(recovery.get(stage), attempt, actual, previous["sources"], chosen, order)):
                fallback = dict(requested=chosen, actual=actual, attempt=attempt)
            invalid = True
        else:
            if previous and line == f"SLGUEST {stage} 无备选":
                count = previous["qualities" if stage == "画质" else "sources"]
                invalid = target is not None or count >= 2 or stage in subscriptions or stage in recovery or bool(order)
                if not invalid:
                    records.append(dict(stage=stage, status="unavailable"))
                continue
            row = RECORD.fullmatch(line)
            if not row or row[1] != stage or (row[15] is None) != (backend is None):
                invalid = True
                continue
            session, attempt, q, nq, src, ns = map(int, row.groups()[1:7])
            valid = (session > 0 and attempt > 0 and (q == nq == 0 or 1 <= q <= nq) and
                     1 <= src <= ns and min(int(row[10]), int(row[11])) > 0 and int(row[14]) >= 3)
            restored = int(row[17]) if row[17] else None
            if restored:
                valid &= (stage == "画质" and restored == (target or adjacent(previous["quality"], previous["qualities"]))
                          and q == previous["quality"] and src == previous["source"] and ns == previous["sources"]
                          and stage in subscriptions and restored_quality(recovery.get(stage), attempt, order))
            else:
                valid &= (total is None or total == ns) and recovered(recovery.get(stage), attempt, src, ns, selected, order)
            rotated = stage in recovery and recovery[stage]["fallbacks"] > 0
            if previous:
                valid &= session == previous["session"] and attempt > previous["attempt"]
                if stage == "画质":
                    if not restored:
                        valid &= q == (target or adjacent(previous["quality"], previous["qualities"]))
                    valid &= nq == previous["qualities"]
                else:
                    # 仅在恢复记录能解释实际线路时接受非目标线路的测量数据。
                    valid &= (src == selected or rotated) and q == previous["quality"]
                    valid &= ns == previous["sources"] and nq == previous["qualities"]
            if not valid:
                invalid = True
                continue
            entry = dict(stage=stage, status="ok", session=session, attempt=attempt,
                         quality=q, qualities=nq, source=src, sources=ns, container=row[8], codec=row[9],
                         width=int(row[10]), height=int(row[11]), decoder=row[12],
                         first_callback_ms=int(row[13]), submitted=int(row[14]))
            if order:
                entry["source_order"] = order
                entry["candidate_count"] = total
            if backend is not None:
                actual = row[15]
                rendered = None if row[16] == "未知" else int(row[16])
                if ((actual != "MEDIA3" and entry["container"] != "flv")
                        or (rendered is not None and rendered > entry["first_callback_ms"])):
                    invalid = True
                    continue
                entry["backend"] = actual
                entry["first_rendered_ms"] = rendered
                if actual != backend:
                    # 保留真正出画的后端。即使旧测试包报告 OK，也不能用参考后端证明自研路径。
                    entry["status"] = "backend_mismatch"
                    failure = BACKEND_MISMATCH
                    invalid = True
            if restored:
                entry["restored_from_quality"] = restored
                if entry["status"] == "ok":
                    entry["status"] = "quality_restored"
                    failure = QUALITY_RESTORED
                invalid = True
            elif rotated and (stage == "线路" or target is not None):
                # 保留回退后的首帧和后端。即使轮转后回到目标，也不能视为直接成功。
                if stage == "线路" and src != selected:
                    fallback = dict(requested=selected, actual=src, attempt=attempt)
                if entry["status"] == "ok":
                    entry["status"] = "source_fallback"
                    failure = SOURCE_FALLBACK if stage == "线路" else QUALITY_FALLBACK
                invalid = True
            records.append(entry)

    # 旧测试没有这两类附加记录。新测试每次实际切换都报告订阅，不能混用或漏掉一段。
    if explicit or backend is not None or subscriptions or recovery or orders:
        switched = {row["stage"] for row in records[1:] if row["status"] == "ok"}
        invalid |= switched != subscriptions.keys()
    ok = started and finished and not invalid and len(records) == len(STAGES)
    complete = ok and all(row["status"] == "ok" for row in records)
    result = dict(site=site, stages=records, test_ok=ok, all_switches_verified=complete,
                  recovery=recovery, subscriptions=subscriptions,
                  failure=None if ok else failure or "未完成检查", fallback=fallback)
    if explicit:
        result["requested"] = dict(quality=quality_index, source=source_index)
    if backend is not None:
        result["requested_backend"] = backend
    if room_index is not None:
        result["room_index"] = room_index
    if category_index is not None:
        result["category_index"] = category_index
    if failure_state is not None:
        result["failure_state"] = failure_state
    return result


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--serial", required=True, help="已安装 TV Debug 和测试 APK 的专用设备")
    cli.add_argument("--site", required=True, choices=SITES)
    cli.add_argument("--backend", choices=BACKENDS, help="逐阶段核对实际播放后端，默认沿用 Media3 测试")
    cli.add_argument("--mute", action="store_true", help="只静音本轮播放器，保留音频解码和设备音量")
    cli.add_argument("--quality-index", type=option_index, help="指定画质序号（1 至 32），默认选相邻项")
    cli.add_argument("--room-index", type=option_index, help="单独指定首页正在直播的第几个公开房间（1 至 32），不自动遍历")
    cli.add_argument("--category-index", type=option_index, help="改用公开分类列表中指定分类的首页（1 至 32），默认用推荐页")
    cli.add_argument("--source-index", type=option_index, help="指定换画质后的线路序号（1 至 32），默认选相邻项")
    cli.add_argument("--check-build", nargs="?", type=Path, const=OUT / "build", metavar="目录",
                     help="核对已装应用和测试包，默认使用 target/android/build，可指定单架构构建根目录")
    args = cli.parse_args()
    info = identity(args.serial)
    if args.check_build:
        root = args.check_build / "app-tv/outputs/apk"
        for key, name in (("apk_sha256", "debug/app-tv-debug.apk"),
                          ("runner_sha256", "androidTest/debug/app-tv-debug-androidTest.apk")):
            with (root / name).open("rb") as stream:
                if hashlib.file_digest(stream, "sha256").hexdigest() != info[key]:
                    sys.exit("已安装 TV 包或测试包与本机构建不同，本次未联网。")
    now = dt.datetime.now(dt.timezone.utc)
    extras = ["-e", "guestMuted", "true"] if args.mute else []
    for key, value in (("roomIndex", args.room_index), ("categoryIndex", args.category_index),
                       ("qualityIndex", args.quality_index), ("sourceIndex", args.source_index),
                       ("guestBackend", args.backend)):
        if value is not None:
            extras.extend(("-e", key, str(value)))
    try:
        result = adb(args.serial, "shell", "am", "instrument", "-w", "-e", "class", CASE,
                     "-e", "publicSite", args.site, *extras, RUNNER, timeout=210)
    except (KeyboardInterrupt, subprocess.TimeoutExpired):
        adb(args.serial, "shell", "am", "force-stop", APP)
        raise
    report = {**info, "utc": now.isoformat(), "mute_requested": args.mute,
              **read_report(result.decode("utf-8", "replace"), args.site, args.quality_index, args.source_index,
                            args.backend, args.room_index, args.category_index)}
    path = OUT / "guest" / f"{now:%Y%m%dT%H%M%S%fZ}-{args.site}.json"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(path.relative_to(ROOT))
    if args.backend is not None:
        print("请求后端", args.backend)
    for row in report["stages"]:
        actual = ""
        if "backend" in row:
            rendered = row["first_rendered_ms"]
            timing = "未知" if rendered is None else f"{rendered}ms"
            actual = f"实际后端 {row['backend']} 首帧渲染 {timing} "
        print(row["stage"], "无备选" if row["status"] == "unavailable" else
              f"{actual}尝试 {row['attempt']} {row['container']} {row['codec']} {row['width']}×{row['height']} "
              f"首帧回调 {row['first_callback_ms']}ms")
    for stage, item in report["recovery"].items():
        if (first := item.get("first_failure")) and first["attempt"] != item["attempt"]:
            print(f"{stage}阶段首次失败在尝试 {first['attempt']}、线路 {first['source']} "
                  f"{first['stage']} {first['reason']} {first['detail'] or ''}".rstrip())
        detail = f" {item['detail']}" if item.get('detail') else ""
        print(f"{stage}阶段最近一次失败在尝试 {item['attempt']}、线路 {item['source']} "
              f"{item['stage']} {item['reason']}{detail}，自动重试 {item['retries']} 次，其中换线 {item['fallbacks']} 次")
    for stage, observed in report["subscriptions"].items():
        print(f"{stage}切换时弹幕订阅 {observed}")
    if not report["test_ok"]:
        if state := report.get("failure_state"):
            print(f"停止时会话 {state['session']} 尝试 {state['attempt']} {state['phase']} 提交 {state['submitted']}")
        if report["fallback"]:
            fallback = report["fallback"]
            print(f"选中线路 {fallback['requested']}，实际线路 {fallback['actual']}，尝试 {fallback['attempt']}")
        sys.exit(f"本轮已停止（{report['failure']}）")
    if not report["all_switches_verified"]:
        print("该房间缺少备选项，未验证全部切换操作。")


if __name__ == "__main__":
    try:
        main()
    except (ValueError, OSError, subprocess.SubprocessError):
        sys.exit("请检查设备连接、包安装状态和测试超时。")
