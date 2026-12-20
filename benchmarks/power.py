"""按一次固定设备和输入的实验汇总实测功率。无测量时所有功率和降幅均为空。"""
import argparse
import json
import math
from pathlib import Path
import statistics
import sys

CASES = ("B0", "B1-video", "B1-overlay", "B2", "B3", "B4", "B5", "B6", "B7")
PAIRS = {
    "video": ("B1-video", "B3"),
    "overlay": ("B1-overlay", "B5"),
    "drawing": ("B4", "B5"),
    "interaction": ("B3", "B6"),
    "variant": ("B5", "B7"),
}
DEVICE = ("unit", "model", "os", "abi", "display", "refresh_hz")
CONDITIONS = ("brightness", "volume", "display_mode", "network", "power_source")
MEDIA = ("fixture_id", "codec", "container", "resolution", "fps", "route")
BUILD = ("commit", "mode", "dependencies")
REASONS = ("interrupted", "decoder_changed", "thermal", "meter_failed", "different_conditions", "other")


def template():
    def blank(fields):
        return dict.fromkeys(fields)

    return {
        "device": blank(DEVICE),
        "conditions": blank(CONDITIONS),
        "input": blank(MEDIA),
        "meter": blank(("kind", "point", "calibration", "absolute_error_w")),
        "builds": {"old": blank(BUILD), "new": blank(BUILD)},
        "sample": {"warmup_s": 180, "duration_s": 600, "repetitions": 3},
        "scenarios": {
            name: blank(("backend", "decoder", "decode_mode", "density_per_s", "seed", "overlay_fps",
                         "messages", "filter", "renderer"))
            for name in CASES
        },
        "runs": [
            {"run_id": name + "-" + str(i), "round": i, "scenario": name, "status": "unverified",
             "thermal_start": None, "thermal_end": None, "average_power_w": None,
             "evidence_id": None, "reason": None}
            for i in (1, 2, 3) for name in (CASES if i % 2 else CASES[::-1])
        ],
    }


def require(ok, message):
    if not ok:
        raise ValueError(message)


def number(value):
    return type(value) in (int, float) and math.isfinite(value)


def present(value):
    return bool(value.strip()) if isinstance(value, str) else number(value)


def fields(obj, keys):
    return all(present(obj.get(k)) for k in keys)


def conditions_ok(doc):
    meter = doc["meter"]
    sample = doc["sample"]
    return (
        fields(doc["device"], DEVICE) and fields(doc["conditions"], CONDITIONS) and
        meter.get("kind") in ("external", "calibrated") and meter.get("point") in ("box", "device") and
        present(meter.get("calibration")) and number(meter.get("absolute_error_w")) and
        meter["absolute_error_w"] >= 0 and number(sample.get("warmup_s")) and sample["warmup_s"] >= 180 and
        number(sample.get("duration_s")) and sample["duration_s"] >= 600
    )


def scenario_ok(doc, case):
    config = doc["scenarios"][case]
    if case == "B0":
        return all(value is None or (number(value) and value == 0) for value in config.values())
    build = doc["builds"]["old" if case.startswith("B1-") else "new"]
    if not fields(build, BUILD) or build["mode"] not in ("release", "optimized"):
        return False
    if not fields(doc["input"], MEDIA) or not fields(config, ("backend", "decoder", "decode_mode")):
        return False
    density = config.get("density_per_s")
    if not number(density) or density < 0:
        return False
    fps = config.get("overlay_fps")
    no_draw = (fps is None or (number(fps) and fps == 0)) and config.get("renderer") is None
    if case in ("B1-video", "B2", "B3"):
        return density == 0 and no_draw
    if not fields(config, ("messages", "filter", "seed")) or density == 0:
        return False
    if case == "B4":
        return no_draw
    return number(fps) and fps > 0 and present(config.get("renderer"))


def comparable(doc, runs, pair, left, right):
    a, b = doc["scenarios"][left], doc["scenarios"][right]
    # 纯播放及同密度新旧对照隔离实际解码路径；额外的硬解兼容模式单独成组。
    keys = ["decoder", "decode_mode"]
    if pair not in ("video", "overlay"):
        keys.append("backend")
    if pair in ("overlay", "drawing", "variant"):
        keys += ["messages", "filter", "seed"]
    if pair in ("overlay", "drawing"):
        keys.append("density_per_s")
    if pair == "overlay":
        keys.append("overlay_fps")
    if pair == "variant":
        changes = sum(a[k] != b[k] for k in ("overlay_fps", "density_per_s", "renderer"))
        if changes != 1:
            return False
    if any(a[k] != b[k] for k in keys):
        return False
    tags = {r["thermal_start"] for r in runs if r["scenario"] in (left, right)}
    return len(tags) == 1


def paired(runs, *cases):
    # 遵循记录顺序，允许各轮正序、倒序，拒绝错轮配对或只挑部分有效数据。
    rounds = [r["round"] for r in runs if r["scenario"] in cases]
    return rounds == [n for n in sorted(set(rounds)) for _ in cases]


def comparison(doc, runs, summaries, name):
    left, right = PAIRS[name]
    a, b = summaries[left], summaries[right]
    out = dict(baseline=left, candidate=right, status="unverified", delta_w=None, reduction_pct=None,
               idle_adjusted_reduction_pct=None)
    if a["average_w"] is None or b["average_w"] is None:
        return out
    if not comparable(doc, runs, name, left, right):
        out["status"] = "different_conditions"
        return out
    if not paired(runs, left, right):
        out["status"] = "not_interleaved"
        return out
    old, new = a["average_w"], b["average_w"]
    out["delta_w"] = round(new - old, 6)
    error = doc["meter"]["absolute_error_w"]
    overlap = a["min_w"] - error <= b["max_w"] + error and b["min_w"] - error <= a["max_w"] + error
    if overlap or abs(new - old) <= max(a["max_w"] - a["min_w"], b["max_w"] - b["min_w"]):
        out["status"] = "no_clear_difference"
        return out
    out["status"] = "lower" if new < old else "higher"
    if name in ("video", "overlay"):
        out["reduction_pct"] = round(100 * (old - new) / old, 3)
        idle = summaries["B0"]["average_w"]
        thermal = {r["thermal_start"] for r in runs if r["scenario"] in ("B0", left, right)}
        if (idle is not None and len(thermal) == 1 and paired(runs, "B0", left, right)
                and min(a["min_w"], b["min_w"]) > summaries["B0"]["max_w"] + 2 * error):
            out["idle_adjusted_reduction_pct"] = round(100 * (old - new) / (old - idle), 3)
    return out


def summarize(doc):
    repetitions = doc["sample"]["repetitions"]
    require(type(repetitions) is int and repetitions >= 3, "每组至少三轮")
    ready = conditions_ok(doc)
    values = {name: [] for name in CASES}
    seen, evidence, windows = set(), set(), set()
    accepted, excluded = [], []
    for index, run in enumerate(doc["runs"], start=1):
        case, status = run["scenario"], run["status"]
        require(case in CASES and status in ("unverified", "verified", "failed", "excluded"), "未知场景或状态")
        name = run.get("run_id")
        require(isinstance(name, str) and name.strip() and name.strip() not in seen, "记录编号缺失或重复")
        seen.add(name.strip())
        require(type(run.get("round")) is int and run["round"] > 0, "轮次须为正整数")
        watts = run.get("average_power_w")
        reason = run.get("reason")
        if status in ("failed", "excluded"):
            require(reason in REASONS, "失败或排除的记录须注明原因")
        elif status == "unverified":
            reason = "unverified"
        elif not ready or not scenario_ok(doc, case):
            reason = "incomplete_conditions"
        elif not number(watts) or watts <= 0 or not fields(run, ("thermal_start", "thermal_end", "evidence_id")):
            reason = "missing_measurement"
        else:
            require(reason is None, "已验证记录不应有排除原因")
            source = run["evidence_id"]
            require(isinstance(source, str) and source.strip() not in evidence, "一份采样证据不能计入多个窗口")
            evidence.add(source.strip())
            window = (case, run["round"])
            require(window not in windows, "同一轮的同一场景只能有一个有效窗口")
            windows.add(window)
            values[case].append(watts)
            accepted.append(run)
            continue
        excluded.append(dict(index=index, scenario=case, status=status, reason=reason))

    summaries = {}
    for case, series in values.items():
        usable = len(series) >= repetitions
        summaries[case] = dict(samples=len(series), average_w=statistics.fmean(series) if usable else None,
                               min_w=min(series) if usable else None, max_w=max(series) if usable else None)
    return dict(scenarios=summaries, comparisons={
        name: comparison(doc, accepted, summaries, name) for name in PAIRS
    }, excluded=excluded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--template", action="store_true", help="打印未测模板")
    source.add_argument("--input", type=Path, help="只读本地 JSON 实验记录")
    args = parser.parse_args()
    if args.template:
        data = template()
    else:
        try:
            data = summarize(json.loads(args.input.read_text(encoding="utf-8-sig")))
        except (OSError, ValueError, TypeError, KeyError, AttributeError, OverflowError):
            sys.exit("实验记录格式错误，请核对编号、窗口、场景、采样证据和排除理由。")
    print(json.dumps(data, ensure_ascii=False, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
