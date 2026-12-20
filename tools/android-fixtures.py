"""Synthetic AVC/AAC pair for debug builds. No upstream media or account required."""
from pathlib import Path
import hashlib
import subprocess

root = Path(__file__).resolve().parents[1]
out = root / "target" / "android" / "demo"
out.mkdir(parents=True, exist_ok=True)


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-nostdin", "-loglevel", "error", "-y", *args],
                   cwd=root, check=True)


ffmpeg("-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=24",
       "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=24",
       "-af", "volume=0.25", "-c:a", "aac", "-b:a", "64k", "-ac", "2",
       "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1", "-crf", "26",
       "-g", "50", "-bf", "0", "-sc_threshold", "0", "-preset", "veryfast",
       "-flags", "+bitexact", "-fflags", "+bitexact", "-f", "flv", out / "demo.flv")
ffmpeg("-i", out / "demo.flv", "-c", "copy", "-f", "hls", "-hls_time", "2",
       "-hls_list_size", "0", "-hls_segment_filename", out / "demo%02d.ts", out / "demo.m3u8")
(out.parent / "demo.sha256").write_text("".join(
    f"{hashlib.sha256(file.read_bytes()).hexdigest()}  {file.name}\n"
    for file in sorted(out.glob("demo*"))), encoding="ascii")
