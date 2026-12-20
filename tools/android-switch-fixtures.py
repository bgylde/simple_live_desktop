"""仅为 TV 仪器包生成有独立颜色标记和音调的合成频道。"""
from pathlib import Path
import subprocess


ROOT = Path(__file__).resolve().parents[1]


def generate(out):
    out.mkdir(parents=True, exist_ok=True)
    for index, color in enumerate(("ff0000", "00ff00", "0000ff")):
        subprocess.run([
            "ffmpeg", "-nostdin", "-loglevel", "error", "-y",
            "-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=12",
            "-f", "lavfi", "-i", f"sine=frequency={330 + index * 110}:sample_rate=48000:duration=12",
            "-vf", f"drawbox=x=96:y=54:w=128:h=72:color=0x{color}:t=fill",
            "-af", "volume=0.15", "-c:a", "aac", "-b:a", "64k", "-ac", "2",
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-threads", "1", "-crf", "26",
            "-g", "25", "-bf", "0", "-sc_threshold", "0", "-preset", "veryfast",
            "-flags", "+bitexact", "-fflags", "+bitexact", "-f", "flv", out / f"switch-{index}.flv",
        ], cwd=ROOT, check=True)


if __name__ == "__main__":
    generate(ROOT / "target/android/tv-switch-fixtures")
