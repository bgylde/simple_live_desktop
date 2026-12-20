"""测量 Android 模拟器上已安装的单 ABI 签名包。未知项为 JSON null。"""
import argparse
import datetime as dt
import hashlib
import json
from pathlib import Path
import re
import subprocess
import sys
import zipfile

OUT = Path(__file__).resolve().parents[2] / "target/android/size"
PACKAGES = {"app-tv": "com.xycz.simple_live_tv", "app-mobile": "com.xycz.simple_live"}
ABIS = ("arm64-v8a", "armeabi-v7a", "x86", "x86_64")
SIZE_CASE = "org.simplelive.bridge.InstalledSizeDeviceTest"
RUNNER = "org.simplelive.bridge.test/androidx.test.runner.AndroidJUnitRunner"
SIZE_LINE = re.compile(r"SLSIZE appBytes=([0-9]{1,19}) dataBytes=([0-9]{1,19}) cacheBytes=([0-9]{1,19})")


class Invalid(Exception):
    """错误信息只使用固定字符串。"""


def shell(serial, *args):
    try:
        result = subprocess.run(["adb", "-s", serial, "shell", *args], capture_output=True, timeout=30)
    except (OSError, subprocess.SubprocessError):
        return None
    # du 可能同时报告小计和子目录不可读，任何诊断都不能当作完整统计。
    if result.returncode or result.stderr.strip():
        return None
    return result.stdout.decode("utf-8", "replace").rstrip("\r\n")


def local_info(apk, app, abi):
    expected = {"libsimple_live_ffi.so", "libjnidispatch.so"}
    if app == "app-mobile":
        expected.add("libandroidx.graphics.path.so")
    libraries = {}
    with apk.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
        size = stream.seek(0, 2)
        with zipfile.ZipFile(stream) as archive:
            for entry in archive.infolist():
                if not entry.filename.startswith("lib/") or entry.is_dir():
                    continue
                name = entry.filename.removeprefix(f"lib/{abi}/")
                if name not in expected or name in libraries or not entry.file_size:
                    raise Invalid("请提供与应用及目标 ABI 对应的完整单 ABI 包")
                libraries[name] = dict(bytes=entry.file_size, compressed_bytes=entry.compress_size)
    if expected != libraries.keys():
        raise Invalid("APK 中的原生库不完整")
    return dict(signed_apk_bytes=size, apk_sha256=digest, libraries=libraries)


def base_path(reply, package):
    # 同时接受旧版包名-序号和新版带随机父目录的布局。拒绝拆分包、相邻包和路径跳转。
    token = r"[A-Za-z0-9_+-]{1,128}={0,2}"
    match = re.fullmatch(rf"package:(/data/app/(?:~~{token}/)?{re.escape(package)}-{token}/base\.apk)",
                         reply or "")
    if not match:
        raise Invalid("未找到唯一且属于目标应用的 base.apk")
    return match[1]


def primary_abi(reply, package):
    current = False
    values = []
    for line in (reply or "").splitlines():
        if line.lstrip().startswith("Package ["):
            current = line.lstrip().startswith(f"Package [{package}]")
        if current and (match := re.fullmatch(r"\s*primaryCpuAbi=(\S+)\s*", line)):
            values.append(match[1])
    if len(values) != 1 or values[0] not in ABIS:
        raise Invalid("无法核对目标应用的主 ABI")
    return values[0]


def allocated(reply, path):
    match = re.fullmatch(r"([1-9][0-9]{0,17})[ \t]+" + re.escape(path), reply or "")
    return int(match[1]) if match else None


def file_bytes(reply, base_size):
    # 只统计实际文件的逻辑长度。目录项和文件系统分配粒度由 du 单独反映。
    rows = (reply or "").splitlines()
    if not rows or any(not re.fullmatch(r"[0-9]{1,18}", row) for row in rows):
        return None
    sizes = [int(row) for row in rows]
    return sum(sizes) if base_size in sizes else None


def parse_storage_stats(reply):
    """只接受单项仪器测试的完整成功输出。异常、重复和残缺结果全部丢弃。"""
    stats = None
    finished = False
    for raw in (reply or "").splitlines():
        line = raw.strip()
        if not line:
            continue
        if finished:
            return None
        if line == "OK (1 test)":
            if stats is None:
                return None
            finished = True
        elif match := SIZE_LINE.fullmatch(line):
            if stats is not None:
                return None
            app, data, cache = map(int, match.groups())
            if not (0 < app < 2**63 and 0 <= cache <= data < 2**63):
                return None
            stats = dict(appBytes=app, dataBytes=data, cacheBytes=cache)
        elif line not in (SIZE_CASE + ":", SIZE_CASE + ":.", ".") and not re.fullmatch(
                r"Time: [0-9]+(?:[.,][0-9]+)?", line):
            return None
    return stats if finished else None


def measure(serial, app, apk, abi, debug=False, storage_stats=False):
    if not re.fullmatch(r"emulator-[1-9][0-9]{3,4}", serial) or int(serial.split("-")[1]) > 65535:
        raise Invalid("仅允许明确指定的本机模拟器")
    if app not in PACKAGES or abi not in ABIS or apk.suffix.lower() != ".apk":
        raise Invalid("应用、ABI 或 APK 类型不匹配")
    if storage_stats and debug:
        raise Invalid("系统存储统计仅允许两个正式包")
    info = local_info(apk, app, abi)
    package = PACKAGES[app] + (".debug" if debug else "")

    def query(*args):
        return shell(serial, *args)

    api = query("getprop", "ro.build.version.sdk")
    if not re.fullmatch(r"[0-9]{2}", api or "") or int(api) < 24:
        raise Invalid("无法核对 Android API 级别")
    path = base_path(query("pm", "path", package), package)
    if primary_abi(query("dumpsys", "package", package), package) != abi:
        raise Invalid("目标应用的安装 ABI 不匹配")
    digest = query("sha256sum", path)
    if not re.fullmatch(info["apk_sha256"] + r"[ \t]+\*?" + re.escape(path), digest or ""):
        raise Invalid("已安装 APK 摘要无法验证或与本地不一致")
    directory = path.rsplit("/", 1)[0]
    base_kib = allocated(query("du", "-sk", path), path)
    code_kib = allocated(query("du", "-sk", directory), directory)
    if code_kib is not None and base_kib is not None and code_kib < base_kib:
        code_kib = None
    # find 默认不跟随链接。设备只返回长度，不传输文件名或任何文件内容。
    sizes = query("find", directory, "-type", "f", "-exec", "stat", "-c", "%s", "{}", "+")
    size = info["signed_apk_bytes"]
    if storage_stats:
        # 仅在安装身份核对后执行一次，权限由测试进程在查询期间临时采用。
        reply = query("am", "instrument", "-w", "-e", "class", SIZE_CASE,
                      "-e", "sizePackage", package, RUNNER) if int(api) >= 29 else None
        info["storage_stats"] = parse_storage_stats(reply)
    if base_path(query("pm", "path", package), package) != path:
        raise Invalid("测量期间安装位置发生变化")
    return dict(api=int(api), abi=abi, **info,
                base_apk=dict(file_bytes=size, allocated_kib=base_kib),
                code_directory=dict(file_bytes=file_bytes(sizes, size), allocated_kib=code_kib))


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--serial", required=True)
    cli.add_argument("--app", required=True, choices=PACKAGES)
    cli.add_argument("--apk", required=True, type=Path)
    cli.add_argument("--abi", required=True, choices=ABIS)
    cli.add_argument("--debug", action="store_true", help="仅测量带 .debug 后缀的独立安装包")
    cli.add_argument("--storage-stats", action="store_true",
                     help="仅正式包，使用已安装的 core-bridge 仪器测试查询系统存储统计（API 29+）")
    args = cli.parse_args()
    result = measure(**vars(args))
    stamp = dt.datetime.now(dt.timezone.utc).strftime("%Y%m%dT%H%M%S%fZ")
    name = f"{stamp}-{args.app}{'-debug' if args.debug else ''}-{args.abi}.json"
    OUT.mkdir(parents=True, exist_ok=True)
    (OUT / name).write_text(json.dumps(result, indent=2, sort_keys=True) + "\n", encoding="utf-8")
    print(name)
    print(f"API {result['api']}  ABI {args.abi}  签名 APK {result['signed_apk_bytes']} 字节")
    for key, label in (("base_apk", "base.apk"), ("code_directory", "安装代码目录（含 base.apk）")):
        item = result[key]
        print(f"{label}　文件 {item['file_bytes'] or '未知'} 字节　磁盘分配 {item['allocated_kib'] or '未知'} KiB")
    if args.storage_stats:
        stats = result["storage_stats"]
        if stats is None:
            print("StorageStatsManager 统计未知")
        else:
            print(f"StorageStatsManager appBytes={stats['appBytes']} dataBytes={stats['dataBytes']} "
                  f"cacheBytes={stats['cacheBytes']}（已计入 dataBytes）")


if __name__ == "__main__":
    try:
        main()
    except Invalid as error:
        sys.exit(str(error))
    except (OSError, ValueError, zipfile.BadZipFile, NotImplementedError):
        sys.exit("无法处理本地 APK 或写入测量报告")
