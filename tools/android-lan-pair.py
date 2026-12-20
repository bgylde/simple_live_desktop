"""用两台独立的本地 TV 模拟器检查原生列表交换，经 ADB 仅转发 TCP。"""
import argparse
from concurrent.futures import ThreadPoolExecutor
from ipaddress import ip_address
import os
from pathlib import Path
import re
import subprocess
import time

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/android"
TEST = "org.simplelive.bridge.test"
PORT = "tcp:23234"
CLASS = "org.simplelive.bridge.LanPairDeviceTest"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def adb(device, *args, timeout=30):
    return subprocess.run(["adb", "-s", device, *args], capture_output=True, check=True,
                          timeout=timeout).stdout.decode("utf-8", "replace").strip()


def check_tv(device):
    require(re.fullmatch("emulator-[0-9]+", device), "只支持本机测试模拟器")
    name = adb(device, "emu", "avd", "name").splitlines()[0]
    path = Path(adb(device, "emu", "avd", "path").splitlines()[0]).resolve(strict=True)
    require(re.fullmatch("SimpleLiveTV[0-9]*", name)
            and path == (OUT / "avd").resolve(strict=True) / (name + ".avd"), "请使用 target 下的专用电视模拟器")
    require(adb(device, "shell", "getprop", "sys.boot_completed") == "1", "等待系统就绪")
    require(adb(device, "shell", "pm", "path", TEST).startswith("package:"), "请先安装 core-bridge 测试包")
    return path


def check_listener():
    # ADB 服务器可能以非默认的监听方式运行。启动接收端前核对转发仅绑定宿主回环。
    if os.name == "nt":
        rows = subprocess.check_output(["powershell.exe", "-NoProfile", "-NonInteractive", "-Command",
            "(Get-NetTCPConnection -State Listen -LocalPort 23234 -ErrorAction Stop).LocalAddress"],
            creationflags=subprocess.CREATE_NO_WINDOW, timeout=30).decode("ascii").splitlines()
    else:
        sockets = subprocess.check_output(["lsof", "-nP", "-iTCP:23234", "-sTCP:LISTEN", "-Fn"],
                                          timeout=10).decode().splitlines()
        rows = [line[1:].rsplit(":", 1)[0].strip("[]") for line in sockets if line.startswith("n")]
    require(rows and all(ip_address(address).is_loopback for address in rows), "转发必须仅监听回环")


def transfer(device, role):
    report = adb(device, "shell", "am", "instrument", "-w", "-e", "class", CLASS + "#transfer",
                 "-e", "lanPair", role, TEST + "/androidx.test.runner.AndroidJUnitRunner", timeout=130)
    if "OK (1 test)" not in report or (role == "receiver" and "SLLAN READY" not in report):
        lines = re.findall(r"LanPairDeviceTest.kt:[0-9]+", report)[:5]
        raise RuntimeError(f"{role} 未通过，断言位置 {lines}")
    print(f"{role} 通过", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--receiver", required=True)
    parser.add_argument("--sender", required=True)
    args = parser.parse_args()
    require(check_tv(args.receiver) != check_tv(args.sender), "必须指定两台不同的模拟器")
    # 保留其他会话的映射。这里不转发 UDP 发现，也不主动改动设备网络。
    adb(args.receiver, "forward", "--no-rebind", PORT, PORT)
    try:
        check_listener()
        with ThreadPoolExecutor(max_workers=1) as pool:
            result = pool.submit(transfer, args.receiver, "receiver")
            time.sleep(3)
            if result.done():
                result.result()
            try:
                transfer(args.sender, "sender")
            except (RuntimeError, subprocess.SubprocessError):
                if not result.done():
                    adb(args.receiver, "shell", "am", "force-stop", TEST)
                raise
            result.result()
    finally:
        if f"{args.receiver} {PORT} {PORT}" in adb(args.receiver, "forward", "--list").splitlines():
            adb(args.receiver, "forward", "--remove", PORT)


if __name__ == "__main__":
    main()
