"""核对一次同页连续切台的原始 AndroidJUnitRunner 日志。仅输出计数和受控后端名。"""
import argparse
import json
from pathlib import Path
import re
import sys

import device_results

CASE = "org.simplelive.tv.TvContinuousSwitchTest"
METHOD = "continuousSwitchesKeepOnlyCurrentChannel"
BACKENDS = {"Media3": "MEDIA3", "MediaCodec": "MEDIA_CODEC", "RustFLV": "RUST_FLV"}
STEP = re.compile(r"TVSWITCH (\d{1,3}) (\w+) 频道 ([123]) 会话 (\d{1,3}) 已释放解码器 (\d{1,5})")
END = re.compile(r"TVSWITCH 结束，切台 (\d{1,3}) 次，归还 (\d{1,3}) 份票据，释放 (\d{1,5}) 个解码器")


def verify(lines, backend, count):
    def require(ok):
        if not ok:
            raise ValueError("切台报告不完整或与请求不符")

    require(backend in BACKENDS and 1 <= count <= 100)
    result = device_results.parse(lines)
    require(result["complete"] and result["expected"] == result["passed"] == 1)
    for key, value in (("class", CASE), ("test", METHOD)):
        require(lines.count(f"INSTRUMENTATION_STATUS: {key}={value}") == 2)
    events = []
    for i, line in enumerate(lines):
        if line.startswith("TVSWITCH"):
            require(i > 0 and lines[i - 1] == "INSTRUMENTATION_STATUS: stream=")
            require(i + 1 < len(lines) and lines[i + 1] == "INSTRUMENTATION_STATUS_CODE: 0")
            events.append(line)
    points = [*range(0, count, 10), count]
    require(len(events) == len(points) + 1)
    previous = released = 0
    for n, line in zip(points, events[:-1], strict=True):
        step = STEP.fullmatch(line)
        require(step and step[2] == BACKENDS[backend])
        # 每五次换方向，10 次回到第一台。独立计算三频道环绕结果。
        channel = 1 + min(n % 10, 10 - n % 10) % 3
        require((int(step[1]), int(step[3]), int(step[4])) == (n, channel, n + 1))
        total = int(step[5])
        require(total >= released + 2 * (n - previous) and (n > 0 or total == 0))
        previous, released = n, total
    end = END.fullmatch(events[-1])
    require(end and int(end[1]) == count and int(end[2]) == count + 1 and int(end[3]) >= released + 2)
    return dict(backend=backend, switches=count, sessions=count + 1, returned_tickets=int(end[2]),
                released_decoders=int(end[3]), checkpoints=len(points))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path)
    parser.add_argument("--backend", choices=BACKENDS, required=True)
    parser.add_argument("--switches", type=int, default=100)
    args = parser.parse_args()
    try:
        raw = args.log.read_bytes()
        text = raw.decode("utf-16" if raw.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8-sig")
        report = verify([s.strip() for s in text.splitlines() if s.strip()], args.backend, args.switches)
    except (ValueError, OSError):
        sys.exit("未能核实切台轮数、后端、会话顺序或资源回收。请检查完整的 -w -r 专项日志。")
    print(json.dumps(report, indent=2))


if __name__ == "__main__":
    main()
