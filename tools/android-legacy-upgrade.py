"""在全新、独立的 Android TV 模拟器上验证同调试签名升级和开发包并存。"""
import argparse
import base64
import json
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/android"
BASE = ROOT / "target/flutter-baseline/dart_simple_live-613574f161cc248c97f25c529400c21a8da500fc"
OLD = BASE / "simple_live_tv_app/build/app/outputs/flutter-apk/app-debug.apk"
UPGRADE = OUT / "legacy-upgrade/app-tv/outputs/apk"
NEW = UPGRADE / "debug/app-tv-debug.apk"
TEST = UPGRADE / "androidTest/debug/app-tv-debug-androidTest.apk"
DEV = OUT / "build/app-tv/outputs/apk/debug/app-tv-debug.apk"
PACKAGE = "com.xycz.simple_live_tv"
DEV_PACKAGE = "com.simple_live.tv.debug"
FIXTURE = ROOT / "apps/android/app-tv/src/androidTest/assets/legacy-tv.json"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def apk_identity(apk, package, version):
    sdk = Path(os.environ["ANDROID_HOME"]) / "build-tools/36.0.0"
    aapt = sdk / ("aapt.exe" if os.name == "nt" else "aapt")
    info = subprocess.check_output([aapt, "dump", "badging", apk]).decode("utf-8", "replace")
    require(f"name='{package}' versionCode='{version}'" in info.splitlines()[0]
            and "application-debuggable" in info, "必须使用指定版本、包名和调试构建")
    verify = subprocess.check_output(["java", "-jar", sdk / "lib/apksigner.jar",
                                      "verify", "--print-certs", apk], stderr=subprocess.DEVNULL)
    certs = re.findall(rb"certificate SHA-256 digest: ([0-9a-fA-F]+)", verify)
    require(len(certs) == 1, "调试签名异常")
    return certs[0]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--serial", required=True)
    serial = parser.parse_args().serial
    require(re.fullmatch(r"emulator-[0-9]+", serial), "只支持本机测试模拟器")

    def adb(*args, data=None):
        return subprocess.run(["adb", "-s", serial, *args], input=data, capture_output=True, check=True,
                              timeout=150).stdout

    def shell(*args):
        return adb("shell", *args).decode("utf-8", "replace").strip()

    def uid(package):
        value = shell("run-as", package, "id", "-u")
        require(value.isdecimal() and int(value) >= 10000, "非应用身份")
        return value

    def install(apk, upgrade=False):
        result = adb("install", "--no-streaming", *(["-r"] if upgrade else []), str(apk))
        require(b"Success" in result, "安装未成功")

    name = adb("emu", "avd", "name").decode().splitlines()[0]
    avd = Path(adb("emu", "avd", "path").decode().splitlines()[0]).resolve(strict=True)
    require(re.fullmatch("SimpleLiveTVMigration[0-9]*", name)
            and avd == (OUT / "avd").resolve(strict=True) / (name + ".avd"), "仅可使用 target 下的专用 AVD")
    require(shell("getprop", "sys.boot_completed") == "1"
            and "android.software.leanback" in shell("pm", "list", "features"), "请等待电视模拟器完成启动")
    for name in (PACKAGE, DEV_PACKAGE):
        require(not shell("pm", "list", "packages", "-u", name), "请使用全新 AVD，不允许覆盖已有安装")
    old = apk_identity(OLD, PACKAGE, 10605)
    require(apk_identity(NEW, PACKAGE, 10606) == old, "升级包须与旧版基线使用同一测试签名")
    properties = (ROOT / "apps/android/gradle.properties").read_text(encoding="utf-8")
    code = re.search(r"^simpleLiveVersionCode=(\d+)$", properties, re.MULTILINE)
    require(code is not None, "缺少 Android 应用版本码")
    apk_identity(DEV, DEV_PACKAGE, int(code.group(1)))
    require(TEST.is_file(), "缺少升级仪器测试包")
    sample = json.loads(FIXTURE.read_text(encoding="utf-8"))
    boxes = {}
    for filename in ("tvfollowuser.hive", "tvhostiry.hive", "tvdanmushield.hive"):
        blob = (OUT / "legacy-tv-fixture/boxes" / filename).read_bytes()
        require(blob == base64.b64decode(sample[filename], validate=True), "请先生成 Dart 合成样本")
        boxes[filename] = blob

    def verify_source():
        for filename, blob in boxes.items():
            require(adb("exec-out", "run-as", PACKAGE, "cat", "app_flutter/" + filename) == blob, "旧文件有变化")

    install(OLD)
    old_uid = uid(PACKAGE)
    shell("run-as", PACKAGE, "mkdir", "app_flutter")
    for filename, blob in boxes.items():
        adb("shell", "-T", "run-as", PACKAGE, "tee", "app_flutter/" + filename, data=blob)
    verify_source()
    print("旧版 10605 已安装，合成 Hive 三份逐字节一致", flush=True)
    install(DEV)
    dev_uid = uid(DEV_PACKAGE)
    require(old_uid != dev_uid, "开发版与旧包身份没有隔离")
    shell("run-as", DEV_PACKAGE, "test", "!", "-r",
          f"/data/data/{PACKAGE}/app_flutter/tvfollowuser.hive")
    print("开发版与旧包并存且私有目录隔离", flush=True)
    install(NEW, upgrade=True)
    require(uid(PACKAGE) == old_uid and uid(DEV_PACKAGE) == dev_uid, "覆盖后应用身份错误")
    verify_source()
    print("10605 → 10606 同调试签名升级后 UID 及三份源文件不变", flush=True)
    install(TEST)
    result = shell("am", "instrument", "-w", "-e", "legacyUpgrade", "true", "-e", "class",
                   "org.simplelive.tv.LegacyTvDeviceTest#upgradeFromFlutterDebugOnDisposableTv",
                   PACKAGE + ".test/androidx.test.runner.AndroidJUnitRunner")
    # 只输出测试计数和断言位置，禁止把 UI、数据库或错误原文写到日志。
    if "OK (1 test)" not in result:
        print(re.findall(r"LegacyTvDeviceTest.kt:[0-9]+", result)[:5])
        raise RuntimeError("升级仪器测试未通过")
    verify_source()
    print("遥控器预览、取消、确认、重复检查、撤销、再次合并及旧文件校验通过")


if __name__ == "__main__":
    main()
