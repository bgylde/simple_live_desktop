"""仅本地合成的 AAC 恢复短测。先设置好 FFmpeg SDK 并在 PATH 中提供 ffmpeg 命令。

python -I -B -X utf8 tools/check-aac-resume.py
"""
from pathlib import Path
import os
import subprocess
import tempfile


ROOT = Path(__file__).resolve().parents[1]


def ffmpeg(directory, *args):
    subprocess.run(["ffmpeg", "-nostdin", "-hide_banner", "-loglevel", "error", "-n",
                    "-filter_threads", "1", *args], cwd=directory, check=True, timeout=15)


def synth(directory, name, rate, *options):
    # 两声道扫频方向不同，能检出错轨、读到相邻帧以及亚毫秒的采样偏移。
    signal = ("aevalsrc=0.24*sin(2*PI*(331*t+91*t*t))|"
              f"0.19*sin(2*PI*(1770*t-103*t*t)):s={rate}:d=4")
    ffmpeg(directory, "-f", "lavfi", "-i", signal, "-threads:a", "1",
           "-c:a", "aac", "-b:a", "192k", *options, name)


def fixtures(directory):
    synth(directory, "mux.ts", 48_000, "-f", "mpegts")
    for name, pns in (("fragments", "1"), ("no-pns", "0")):
        synth(directory, name + ".mp4", 44_100, "-aac_pns", pns, "-movflags",
              "+empty_moov+default_base_moof", "-frag_duration", "500000", "-f", "mp4")
    # 在真实 AAC 包上制造正向时间戳间隙。22 ms 接近但不等于 48 kHz 的一帧。
    for name, shift in (("gap", 1056), ("aligned-gap", 1024)):
        synth(directory, name + ".ts", 48_000, "-af", f"asetpts=PTS+gte(T\\,1.2)*{shift}",
              "-muxdelay", "0", "-pes_payload_size", "1", "-f", "mpegts")
    for name, profile in (("lc", "aac_low"), ("main", "aac_main")):
        synth(directory, name + ".aac", 48_000, "-profile:a", profile, "-f", "adts")
        # 只编码 4 秒，重复完整 ADTS 帧使跳转位置超过原预卷预算，不做等时长播放。
        repeat = directory / (name + "-repeat.aac")
        repeat.write_bytes((directory / (name + ".aac")).read_bytes() * 48)
        for prefix in ("", "-repeat"):
            ffmpeg(directory, "-protocol_whitelist", "file", "-f", "aac",
                   "-i", name + prefix + ".aac", "-c:a", "copy", "-bsf:a", "aac_adtstoasc",
                   name + prefix + ".m4a")
    ffmpeg(directory, "-protocol_whitelist", "file", "-f", "aac", "-i", "lc-repeat.aac",
           "-c:a", "copy", "-f", "mpegts", "lc-repeat.ts")


def main():
    local = ROOT / "target/fixtures"
    local.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=local, prefix="resume-") as folder:
        directory = Path(folder)
        fixtures(directory)
        command = ["cargo", "test", "--release",
                   "--locked", "--offline", "-p", "player-ffmpeg", "--lib",
                   "audio::tests::variants::fixture_resume_containers", "--", "--exact",
                   "--ignored", "--nocapture", "--test-threads=1"]
        result = subprocess.run(command, cwd=ROOT, env=dict(os.environ, SIMPLE_LIVE_DESKTOP_AAC_DIR=folder),
                                stdout=subprocess.PIPE)
        print(result.stdout.decode("utf-8", errors="replace"))
        if result.returncode or b"test result: ok. 1 passed" not in result.stdout:
            raise SystemExit("AAC 恢复样本验证未通过或未运行")


if __name__ == "__main__":
    main()
