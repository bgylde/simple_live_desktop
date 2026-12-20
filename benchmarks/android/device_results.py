"""离线核验 AndroidJUnitRunner 的 am instrument -w -r 日志。

按参数顺序输出每份日志和合计。run 沿用 JUnit 口径，executed 只含通过、失败和错误。
complete 仅表示日志自洽且完整。失败、错误、缺失、中断或任一文件全部跳过都会返回非零。
"""
import io
import json
from pathlib import Path
import re
import sys


CLASS = re.compile(r"org\.simplelive\.(?:tv|bridge|player|danmaku|mobile)\.[A-Z][A-Za-z0-9_]{0,95}Test")
METHOD = re.compile(r"[A-Za-z_][A-Za-z0-9_]{0,127}")
NUMBER = re.compile(r"[1-9][0-9]{0,4}")
STATUS = "INSTRUMENTATION_STATUS: "
RESULT = "INSTRUMENTATION_RESULT: stream="
COUNTS = ("expected", "started", "run", "executed", "passed", "failed", "errors", "skipped")
OUTCOMES = {"0": "passed", "-1": "errors", "-2": "failed", "-3": "skipped", "-4": "skipped"}


def empty():
    return dict.fromkeys(COUNTS, 0) | dict(complete=False, failed_tests=[], error_tests=[], skipped_tests=[])


class Invalid(Exception):
    pass


def require(condition):
    if not condition:
        raise Invalid


def parse(lines):
    """消费一份日志。中途解析失败时只保留已验证的计数和方法标识。"""
    out = empty()
    fields = {}
    seen = set()
    active = None
    footer = failure_banner = ended = False
    summary = None
    try:
        for raw in lines:
            line = raw.strip()
            if not line:
                continue
            require(not ended)
            if line.startswith(STATUS):
                key, sep, value = line[len(STATUS):].partition("=")
                require(not footer and sep and key not in fields)
                require(key in ("class", "current", "id", "numtests", "test", "stack", "stream"))
                fields[key] = None if key in ("stack", "stream") else value
                continue
            if code := re.fullmatch(r"INSTRUMENTATION_STATUS_CODE: (1|0|-[1-4])", line):
                require(not footer)
                status = code[1]
                # sendStatus(0, stream) 只是进行中的附加诊断，不能计成通过。
                if fields.keys() == {"stream"}:
                    require(active is not None and status == "0")
                    fields.clear()
                    continue
                require(CLASS.fullmatch(fields.get("class", "")) and METHOD.fullmatch(fields.get("test", "")))
                require(fields.get("id", "AndroidJUnitRunner") == "AndroidJUnitRunner")
                require(NUMBER.fullmatch(fields.get("numtests", "")) and NUMBER.fullmatch(fields.get("current", "")))
                total, current = int(fields["numtests"]), int(fields["current"])
                require(out["expected"] in (0, total) and current <= total)
                require("stack" not in fields or status in ("-1", "-2", "-4"))
                name = fields["class"] + "#" + fields["test"]
                if status == "1":
                    require(active is None and current == out["started"] + 1 and name not in seen)
                    out["expected"] = total
                    out["started"] += 1
                    active = (current, name)
                    seen.add(name)
                else:
                    require(active == (current, name))
                    active = None
                    outcome = OUTCOMES[status]
                    out[outcome] += 1
                    # JUnit 计入假设不成立的 -4，不计 @Ignore 的 -3。
                    out["run"] += int(status != "-3")
                    out["executed"] += int(outcome != "skipped")
                    if outcome != "passed":
                        key = "error_tests" if outcome == "errors" else outcome + "_tests"
                        out[key].append(name)
                fields.clear()
                continue
            if line.startswith(RESULT):
                require(not footer and not fields and active is None)
                require(out["started"] == out["expected"] > 0)
                footer = True
                line = line[len(RESULT):].strip()
                if not line:
                    continue
            if line == "INSTRUMENTATION_CODE: -1":
                require(footer and summary == (out["run"], out["failed"] + out["errors"]))
                ended = True
                continue
            require(not line.startswith(("INSTRUMENTATION_", "Process crashed", "Process died")) and summary is None)
            if line == "FAILURES!!!":
                require(footer and not failure_banner)
                failure_banner = True
            elif ok := re.fullmatch(r"OK \(([0-9]{1,5}) tests?\)", line):
                require(footer and not failure_banner)
                summary = (int(ok[1]), 0)
            elif fail := re.fullmatch(r"Tests run: ([0-9]{1,5}), +Failures: ([1-9][0-9]{0,4})", line):
                require(failure_banner)
                summary = (int(fail[1]), int(fail[2]))
            else:
                # 只忽略流式诊断、堆栈和 JUnit 的附加描述，不回显任何原文。
                require(not line.startswith(("OK (", "Tests run:", "FAILURES!!!")))
                require(footer or "stream" in fields or "stack" in fields)
        out["complete"] = ended
    except (Invalid, UnicodeError, OSError):
        pass
    return out


def read(path):
    try:
        with Path(path).open("rb") as raw:
            encoding = "utf-16" if raw.peek(2)[:2] in (b"\xff\xfe", b"\xfe\xff") else "utf-8-sig"
            with io.TextIOWrapper(raw, encoding=encoding) as lines:
                return parse(lines)
    except (OSError, ValueError):
        return empty()


def main(paths):
    if not paths or paths == ["--help"]:
        print("python -B benchmarks/android/device_results.py LOG [LOG ...]")
        return 0 if paths else 2
    logs = [read(path) for path in paths]
    total = {key: sum(item[key] for item in logs) for key in COUNTS}
    total["complete"] = all(item["complete"] for item in logs)
    print(json.dumps(dict(logs=logs, total=total), indent=2))
    return int(not total["complete"] or total["failed"] > 0 or total["errors"] > 0
               or any(item["executed"] == 0 for item in logs))


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
