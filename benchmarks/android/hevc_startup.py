"""汇总 HEVC-FLV 起播与恢复。默认每份日志包含两种样本，--isolated 将相邻的两份单测日志配对。"""
import argparse
import json
from math import ceil
from pathlib import Path
import re
from statistics import median
import sys

LINE = re.compile(
    r"SLHEVC hevc(-legacy)?\.flv HEVC attempt=([12]) source=0 [^ \t]+ (HARDWARE|SOFTWARE|UNVERIFIED) "
    r"first=(\d+)ms frames=(\d+) drops=(\d+) gate=(\d+) audio=(\d+/\d+/\d+) "
    r"video=(\d+(?:/\d+){12}) skewUs=(-?\d+|null) earlyDrops=(\d+) render=(\d+|null)"
)
VIDEO = ("open", "packet", "keyframe", "requested", "creating", "created", "configured",
         "started", "input", "output", "submit", "release", "callback")
CASES = {(kind, op) for kind in ("enhanced", "legacy") for op in ("open", "resume")}
HEADER = "org.simplelive.player.HevcDeviceTest:"


def require(ok):
    if not ok:
        raise ValueError("首帧记录不完整或时间顺序不符")


def parse(text, *, isolated=False):
    lines = [s.strip() for s in text.splitlines() if s.strip()]
    footer = "OK (1 test)" if isolated else "OK (2 tests)"
    require(lines and lines[-1] == footer and sum(s.startswith("OK (") for s in lines) == 1)
    require(lines.count(HEADER) == 1 and not any(s.startswith("SLHEVC") for s in lines[:lines.index(HEADER)]))
    require(not any(s.startswith(("FAILURES!!!", "Tests run:", "INSTRUMENTATION_", "Error in ")) for s in lines))
    rows = {}
    for line in lines:
        if not line.startswith("SLHEVC"):
            continue
        match = LINE.fullmatch(line)
        require(match is not None)
        legacy, attempt, kind, first, frames, drops, gate, audio, video, skew, early, render = match.groups()
        key = ("legacy" if legacy else "enhanced", "open" if attempt == "1" else "resume")
        require(key not in rows and (attempt == "1" or (key[0], "open") in rows))
        v = dict(zip(VIDEO, map(int, video.split("/")), strict=True))
        require(sorted(v.values()) == list(v.values()) and v["callback"] == int(first))
        audio_start, pcm, play = map(int, audio.split("/"))
        require(int(gate) <= audio_start <= pcm <= play and int(gate) <= v["requested"])
        require(int(frames) >= 30 and int(early) <= int(drops))
        rendered = None if render == "null" else int(render)
        require(rendered is None or v["submit"] <= rendered <= v["callback"])
        rows[key] = dict(**v, gate=int(gate), audio_start=audio_start, pcm=pcm, play=play,
                         render=rendered, decoder=kind, skew_us=None if skew == "null" else int(skew),
                         input_to_output=v["output"] - v["input"], create_to_start=v["started"] - v["creating"],
                         created_to_start=v["started"] - v["created"],
                         schedule=v["submit"] - v["output"], submitted_frames=int(frames),
                         early_drops=int(early), drops=int(drops))
    if isolated:
        require(len(rows) == 2 and len({kind for kind, _ in rows}) == 1)
    else:
        require(rows.keys() == CASES)
    return rows


def load_runs(paths, *, isolated=False):
    width = 2 if isolated else 1
    require(paths and len(paths) % width == 0)
    require(len({p.resolve() for p in paths}) == len(paths))
    runs = []
    for i in range(0, len(paths), width):
        run = {}
        for path in paths[i:i + width]:
            raw = path.read_bytes()
            text = raw.decode("utf-16" if raw.startswith((b"\xff\xfe", b"\xfe\xff")) else "utf-8-sig")
            # 每个独立进程都要有完整的一次起播和恢复，不能以另一份日志补缺。
            rows = parse(text, isolated=isolated)
            require(run.keys().isdisjoint(rows))
            run.update(rows)
        require(run.keys() == CASES)
        runs.append(run)
    return runs


def summary(rows):
    def distribution(name):
        values = sorted(r[name] for r in rows if r[name] is not None)
        if not values:
            return None
        return {"n": len(values), "median": median(values), "p95": values[ceil(len(values) * 0.95) - 1],
                "max": max(values)}

    return {"count": len(rows), "decoder_kinds": sorted({r["decoder"] for r in rows}),
            "ms": {name: distribution(name) for name in (*VIDEO, "gate", "audio_start", "pcm", "play",
                                                         "input_to_output", "create_to_start", "created_to_start",
                                                         "schedule", "render")},
            "first_skew_us": distribution("skew_us"),
            # 首帧验证后的观察时长各不相同，只累计提交量和发生过丢帧的尝试次数。
            "submitted_frames": sum(r["submitted_frames"] for r in rows),
            "attempts_with_drops": sum(r["drops"] > 0 for r in rows),
            "early_drops": sum(r["early_drops"] for r in rows), "drops": sum(r["drops"] for r in rows),
            "render_within_1s": sum(r["render"] is not None and r["render"] <= 1000 for r in rows)}


def report(runs):
    require(runs and all(run.keys() == CASES for run in runs))
    return {"all": summary([row for run in runs for row in run.values()]),
            "operations": {op: summary([row for run in runs for (_, phase), row in run.items() if phase == op])
                           for op in ("open", "resume")},
            "cases": {f"{kind}_{op}": summary([run[kind, op] for run in runs]) for kind, op in runs[0]}}


def paired_render_deltas(baseline, candidate):
    """两组 load_runs(..., isolated=True) 按同一轮次顺序传入。差值为候选减基线，负值表示更快。"""
    require(baseline and len(baseline) == len(candidate))
    deltas = {"open": [], "resume": []}
    for before, after in zip(baseline, candidate, strict=True):
        require(before.keys() == after.keys() == CASES)
        for key in CASES:
            old, new = before[key].get("render"), after[key].get("render")
            require(old is not None and new is not None)
            deltas[key[1]].append(new - old)
    return {op: {"n": len(values), "median_delta_ms": median(values),
                 "faster": sum(ms < 0 for ms in values), "tied": values.count(0),
                 "slower": sum(ms > 0 for ms in values)}
            for op, values in deltas.items()}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--isolated", action="store_true", help="每份只跑一个样本，每两份须各有一种样本，顺序不限")
    parser.add_argument("logs", nargs="+", type=Path)
    args = parser.parse_args()
    try:
        runs = load_runs(args.logs, isolated=args.isolated)
        mode = "isolated" if args.isolated else "paired"
        print(json.dumps({"mode": mode, **report(runs)}, indent=2))
    except (OSError, ValueError):
        sys.exit("无法核实两种 HEVC 样本各自的起播和恢复。请检查文件、日志完整性和配对模式。")


if __name__ == "__main__":
    main()
