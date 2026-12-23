"""Synthetic AVC/AAC FLV & MPEG-TS fixtures for iOS debug builds only."""
import hashlib
from pathlib import Path
import subprocess

ROOT = Path(__file__).resolve().parents[2]
OUT = ROOT / "target" / "ios" / "demo"
OUT.mkdir(parents=True, exist_ok=True)


def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-nostdin", "-loglevel", "error", "-y", *args],
                   cwd=ROOT, check=True)


ffmpeg("-f", "lavfi", "-i", "testsrc2=size=640x360:rate=25:duration=24",
       "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration=24",
       "-af", "volume=0.25", "-c:a", "aac", "-b:a", "64k", "-ac", "2",
       "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1", "-crf", "26",
       "-g", "50", "-bf", "0", "-sc_threshold", "0", "-preset", "veryfast",
       "-flags", "+bitexact", "-fflags", "+bitexact", "-f", "flv", OUT / "demo.flv")

ffmpeg("-i", OUT / "demo.flv", "-c", "copy", "-f", "mpegts", OUT / "demo.ts")

(OUT.parent / "demo.sha256").write_text(
    "".join(f"{hashlib.sha256(f.read_bytes()).hexdigest()}  {f.name}\n" for f in sorted(OUT.glob("demo.*"))),
    encoding="ascii",
)
print(f"已生成 iOS 调试样片：{OUT}")
