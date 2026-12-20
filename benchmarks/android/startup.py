"""仅在指定设备的 TV debug 包上交错冷启本地频道与本地 FLV，或离线自测。"""
import argparse
import datetime
import hashlib
import io
import json
import math
from pathlib import Path
import re
import statistics
import subprocess
import time
import unittest
from unittest.mock import patch
import xml.etree.ElementTree as ET
import zipfile

ROOT = Path(__file__).resolve().parents[2]
PACKAGE = "com.xycz.simple_live_tv.debug"
ACTIVITY = PACKAGE + "/org.simplelive.tv.MainActivity"
DEMOS = ("channels", "flv")
TIMES = ("ttid_ms", "wait_ms", "start_host_ms", "verify_host_ms")
FRAMES = ("submitted_ms", "render_proxy_ms", "callback_ms")
HEADER = re.compile(r"会话\s+(\d+)\s+·\s+尝试\s+(\d+)\s+(Media3|MediaCodec|RustFLV)\s+(?:flv|FLV)\b")
VALUE = r"\s+(?:(\d+)ms|—)"
FIRST = re.compile("首帧提交" + VALUE + r"\s+呈现" + VALUE + r"\s+回调" + VALUE)


class Invalid(Exception):
    """只传递固定的错误代码，设备原始输出不得外发。"""


def launch_times(text):
    fields = dict(re.findall(r"^(\w+):[ \t]*(.*)$", text.replace("\r", ""), re.MULTILINE))
    if fields.get("Status") != "ok" or fields.get("Activity") != ACTIVITY or "Warning:" in text:
        raise Invalid("start_failed")
    # API 24 的 am 不打印 LaunchState，所有版本均以 -S 强制冷启。
    if fields.get("LaunchState", "COLD") != "COLD":
        raise Invalid("not_cold")
    if not fields.get("TotalTime", "").isdigit() or int(fields["TotalTime"]) <= 0:
        raise Invalid("missing_ttid")
    wait = fields.get("WaitTime", "")
    return {"ttid_ms": int(fields["TotalTime"]), "wait_ms": int(wait) if wait.isdigit() else None,
            "cold_reported": "LaunchState" in fields}


def screen(raw, demo):
    begin = raw.find(b"<hierarchy")
    end = raw.rfind(b"</hierarchy>")
    if begin < 0 or end < begin:
        raise Invalid("no_hierarchy")
    try:
        tree = ET.fromstring(raw[begin:end + len(b"</hierarchy>")])
    except ET.ParseError:
        raise Invalid("invalid_hierarchy") from None
    for node in tree.iter("node"):
        if node.get("package") != PACKAGE:
            continue
        text = node.get("text", "")
        if demo == "channels":
            if text == "本地频道 1":
                return {}
            continue
        header = HEADER.match(text)
        frames = FIRST.search(text)
        if header and frames:
            result = {"session": int(header[1]), "attempt": int(header[2]), "backend": header[3]}
            result.update({key: int(v) if v else None for key, v in zip(FRAMES, frames.groups())})
            return result
    raise Invalid("demo_unverified")


def apk_info(blob):
    # 读实际安装包，避免并行构建时误把本地最新产物当成被测版本。
    with zipfile.ZipFile(io.BytesIO(blob)) as apk:
        digest = hashlib.sha256(apk.read("assets/demo.flv")).hexdigest()
        expected = Path(__file__).with_name("media.sha256").read_text("utf-8").splitlines()
        if not any(line.split() == [digest, "demo.flv"] for line in expected):
            raise Invalid("unexpected_fixture")
        markers = {b"channels\0", "本地频道".encode(), b"demo.flv\0", "首帧提交".encode()}
        for name in apk.namelist():
            if re.fullmatch(r"classes\d*\.dex", name):
                dex = apk.read(name)
                markers = {value for value in markers if value not in dex}
        if markers:
            raise Invalid("missing_demo")
    return {"apk_sha256": hashlib.sha256(blob).hexdigest(), "fixture_sha256": digest}


def inspect_device(adb):
    flags = adb("shell", "dumpsys", "package", PACKAGE)
    if not re.search(rb"(?im)^\s*(?:pkg)?flags=\[[^]]*\bDEBUGGABLE\b", flags):
        raise Invalid("missing_debug_package")
    path = adb("shell", "pm", "path", PACKAGE).strip()
    match = re.fullmatch(rb"package:(/data/app/[A-Za-z0-9._~/+=-]+/base\.apk)", path)
    if not match or PACKAGE.encode() not in path:
        raise Invalid("expected_single_debug_apk")
    info = apk_info(adb("exec-out", "cat", match[1].decode("ascii")))
    info["api"] = int(adb("shell", "getprop", "ro.build.version.sdk").strip())
    info["abi"] = adb("shell", "getprop", "ro.product.cpu.abi").decode("ascii").strip()
    return info


def elapsed(start):
    return round((time.monotonic() - start) * 1000)


def sample(adb, number, demo):
    row = {"round": number, "demo": demo, "failure": None}
    start = time.monotonic()
    try:
        output = adb("shell", "am", "start", "-S", "-W", "-n", ACTIVITY, "--es", "demo", demo)
        row.update(launch_times(output.decode("utf-8", "replace")))
        row["start_host_ms"] = elapsed(start)
        verify = time.monotonic()
        try:
            # 先让播放器收到首帧。使用管道传回 XML，设备与主机都不落盘。
            if demo == "flv":
                time.sleep(1)
            for index in range(3):
                try:
                    raw = adb("shell", "uiautomator dump /proc/self/fd/1 | cat")
                    row.update(screen(raw, demo))
                except Invalid:
                    if index == 2:
                        raise
                    continue
                if demo == "channels":
                    break
                if row["session"] != 1 or row["attempt"] != 1:
                    raise Invalid("restarted_player")
                if row["callback_ms"] is not None:
                    break
            else:
                raise Invalid("missing_callback")
        finally:
            row["verify_host_ms"] = elapsed(verify)
    except Invalid as exc:
        row["failure"] = str(exc)
    return row


def summarize(rows):
    def stats(key):
        times = sorted(row[key] for row in rows if row.get(key) is not None and not row["failure"])
        return {"n": len(times), "excluded": len(rows) - len(times),
                "median": statistics.median(times) if times else None,
                "p95": times[math.ceil(len(times) * .95) - 1] if times else None}

    metrics = TIMES + FRAMES if rows and rows[0]["demo"] == "flv" else TIMES
    return {"attempts": len(rows), "failures": sum(bool(row["failure"]) for row in rows),
            **{key: stats(key) for key in metrics}}


def run(args):
    def adb(*cmd):
        try:
            return subprocess.run([args.adb, "-s", args.serial, *cmd], capture_output=True,
                                  check=True, timeout=40).stdout
        except subprocess.TimeoutExpired:
            raise Invalid("adb_timeout") from None
        except (OSError, subprocess.CalledProcessError):
            raise Invalid("adb_failed") from None

    now = datetime.datetime.now(datetime.timezone.utc)
    device = inspect_device(adb)
    dest = ROOT / "target/android/startup" / f"{now:%Y%m%dT%H%M%S%fZ}-api{device['api']}.json"
    dest.parent.mkdir(parents=True, exist_ok=True)
    print(dest.relative_to(ROOT), flush=True)
    rows = []
    report = {"utc": now.isoformat(), **device, "activity": ACTIVITY, "rounds": args.rounds, "samples": rows}
    try:
        for i in range(1, args.rounds + 1):
            for demo in (DEMOS if i % 2 else DEMOS[::-1]):
                row = sample(adb, i, demo)
                rows.append(row)
                report["summary"] = {k: summarize([r for r in rows if r["demo"] == k]) for k in DEMOS}
                dest.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
                print(i, demo, row["failure"] or "ok", "ttid", row.get("ttid_ms"),
                      "callback", row.get("callback_ms"), flush=True)
    finally:
        adb("shell", "am", "force-stop", PACKAGE)
    print(json.dumps(report["summary"], indent=2))
    return int(any(row["failure"] for row in rows))


class OfflineTests(unittest.TestCase):
    launch = f"Status: ok\r\nActivity: {ACTIVITY}\r\nTotalTime: 512\r\nWaitTime: 633\r\n"
    report = "会话 1 · 尝试 1   RustFLV flv AVC&#10;首帧提交 93ms   呈现 —   回调 147ms&#10;提交间隔 40ms"

    @staticmethod
    def xml(text, package=PACKAGE):
        return f'<hierarchy><node package="{package}" text="{text}"/></hierarchy>\r\nok'.encode()

    def test_cold(self):
        self.assertEqual(launch_times(self.launch), {"ttid_ms": 512, "wait_ms": 633, "cold_reported": False})
        self.assertTrue(launch_times(self.launch + "LaunchState: COLD\n")["cold_reported"])
        for bad in ("LaunchState: WARM", "Warning: Activity not started", "TotalTime: -1", "Status: timeout"):
            with self.assertRaises(Invalid):
                launch_times(self.launch + bad)

    def test_screen(self):
        self.assertEqual(screen(self.xml("本地频道 1"), "channels"), {})
        self.assertEqual(screen(self.xml(self.report), "flv"), {
            "backend": "RustFLV", "session": 1, "attempt": 1,
            "submitted_ms": 93, "render_proxy_ms": None, "callback_ms": 147})
        media3 = self.report.replace("RustFLV flv", "Media3 FLV").replace("—", "125ms")
        self.assertEqual(screen(self.xml(media3), "flv")["render_proxy_ms"], 125)
        for raw in (self.xml("本地频道 10"), self.xml("本地频道 1", "other"), b""):
            with self.assertRaises(Invalid):
                screen(raw, "channels")
        with self.assertRaises(Invalid):
            screen(self.xml(self.report.replace("flv", "HLS")), "flv")

    @patch("time.sleep")
    def test_first_attempt_only(self, _sleep):
        def play(report):
            def fake(*cmd):
                if cmd[1] == "am":
                    self.assertEqual(cmd, ("shell", "am", "start", "-S", "-W", "-n", ACTIVITY,
                                           "--es", "demo", "flv"))
                    return self.launch.encode()
                return self.xml(report)

            return sample(fake, 1, "flv")

        self.assertIsNone(play(self.report)["failure"])
        self.assertEqual(play(self.report.replace("尝试 1", "尝试 2"))["failure"], "restarted_player")
        self.assertEqual(play(self.report.replace("147ms", "—"))["failure"], "missing_callback")
        self.assertEqual(play("不应写入原始内容")["failure"], "demo_unverified")

    def test_summary(self):
        rows = [{"demo": "flv", "failure": None, "callback_ms": x} for x in range(1, 21)]
        rows.append({"demo": "flv", "failure": "restarted_player", "callback_ms": 1234})
        result = summarize(rows)
        self.assertEqual(result["failures"], 1)
        self.assertEqual(result["callback_ms"], {"n": 20, "excluded": 1, "median": 10.5, "p95": 19})
        self.assertIsNone(result["render_proxy_ms"]["median"])


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--self-test", action="store_true")
    mode.add_argument("--serial", type=str)
    parser.add_argument("--rounds", type=int, default=20)
    parser.add_argument("--adb", default="adb")
    options = parser.parse_args()
    if options.self_test:
        unittest.main(argv=["startup.py"])
    if not options.serial.strip() or not 1 <= options.rounds <= 20:
        parser.error("请显式指定设备序列号，轮数为 1 至 20")
    try:
        raise SystemExit(run(options))
    except Invalid as error:
        raise SystemExit(str(error)) from None
    except (OSError, KeyError, ValueError, zipfile.BadZipFile):
        raise SystemExit("无法核验已安装的单包调试 APK 或写入结果") from None
