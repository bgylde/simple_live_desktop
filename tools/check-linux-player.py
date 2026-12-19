"""在 X11 或 Xvfb 中用同一段合成视频检查两个 Linux 成品，完全离线。"""
import json
import os
from pathlib import Path
import subprocess
import tempfile
import time
import tomllib

from Xlib import X, display, protocol


def wait_for(proc, description, check):
    deadline = time.monotonic() + 20
    while time.monotonic() < deadline:
        if proc.poll() is not None:
            raise RuntimeError(f"等待{description}时程序退出，退出码 {proc.returncode}")
        if result := check():
            return result
        time.sleep(0.1)
    raise TimeoutError(f"等待{description}超时")


def xdo(*args, check=True):
    return subprocess.run(
        ["xdotool", *args], check=check, timeout=5, stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, text=True,
    ).stdout.strip()


def close_window(window):
    # 和窗口管理器一样请求程序自行关闭，避免关闭期间仍有按键事件发往该窗口。
    connection = display.Display()
    try:
        target = connection.create_resource_object("window", int(window))
        target.send_event(protocol.event.ClientMessage(
            window=target,
            client_type=connection.intern_atom("WM_PROTOCOLS"),
            data=(32, [connection.intern_atom("WM_DELETE_WINDOW"), X.CurrentTime, 0, 0, 0]),
        ))
        connection.sync()
    finally:
        connection.close()


def check_app(exe, clip, work):
    work.mkdir()
    stats = work / "metrics.json"
    log = work / "client.log"
    env = dict(os.environ)
    for key in ("LD_LIBRARY_PATH", "FFMPEG_DIR", "WAYLAND_DISPLAY", "WAYLAND_SOCKET", "GPUI_HEADLESS"):
        env.pop(key, None)
    env.update(SIMPLE_LIVE_DESKTOP_CHECK_CATALOG="1", SIMPLE_LIVE_DESKTOP_CHECK_VIDEO=str(clip))
    with log.open("wb") as output:
        proc = subprocess.Popen(
            [exe, "--offline", "--muted", "--data-dir", work, "--metrics", stats],
            env=env, stdout=output, stderr=subprocess.STDOUT,
        )
        try:
            window = wait_for(proc, "客户端窗口", lambda: xdo(
                "search", "--onlyvisible", "--pid", str(proc.pid), check=False,
            )).splitlines()[0]
            wait_for(proc, "合成目录", lambda: "rows=32" in log.read_text())
            if xdo("getwindowpid", window) != str(proc.pid):
                raise RuntimeError("测试窗口与客户端进程不匹配")

            def key(name):
                xdo("key", "--window", window, name)
                time.sleep(0.3)

            key("Home")
            key("Return")
            wait_for(proc, "播放窗口", lambda: "本地播放" in xdo("getwindowname", window))
            time.sleep(1.5)
            for name in ("space", "space", "i", "Escape", "Escape"):
                key(name)
            wait_for(proc, "返回目录", lambda: stats.exists() and stats.stat().st_size)
            result = json.loads(stats.read_text())
            if (result["failed"] or result["renderer"] != "wgpu"
                    or not 0 < result["submitted_frames"] <= result["decoded_frames"]):
                raise RuntimeError(f"未交付有效视频帧 {result}")
            close_window(window)
            if proc.wait(timeout=10) != 0:
                raise RuntimeError(f"关闭客户端失败，退出码 {proc.returncode}")
            print(work.name, result)
        except BaseException:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            print(log.read_text(errors="replace")[-1200:])
            raise


def main():
    if not os.environ.get("DISPLAY"):
        raise RuntimeError("请在 X11 桌面或 xvfb-run 下运行")
    version = tomllib.loads(Path("Cargo.toml").read_text())["workspace"]["package"]["version"]
    package = f"target/packages/simple_live_desktop-{version}-linux-x64"
    target = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
    target.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="linux-player-", dir=target) as folder:
        root = Path(folder)
        clip = root / "本地 样本.mp4"
        subprocess.run([
            "ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i", "testsrc2=size=640x360:rate=30",
            "-f", "lavfi", "-i", "anullsrc=r=48000:cl=stereo", "-t", "8",
            "-c:v", "libx264", "-preset", "ultrafast", "-threads", "2", "-c:a", "aac", clip,
        ], check=True, timeout=60, env={k: v for k, v in os.environ.items() if k != "LD_LIBRARY_PATH"})
        subprocess.run(["tar", "-xzf", package + ".tar.gz", "-C", root], check=True)
        subprocess.run(["dpkg-deb", "-x", package + ".deb", root / "deb"], check=True)
        check_app(root / "simple_live_desktop/simple_live_desktop", clip, root / "portable-profile")
        check_app(root / "deb/usr/bin/simple_live_desktop", clip, root / "deb-profile")


if __name__ == "__main__":
    main()
