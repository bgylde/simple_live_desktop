"""合成的 AndroidJUnitRunner 原始协议，测试无需设备和现有日志。"""
from contextlib import redirect_stdout
import io
import json
import unittest
from unittest.mock import patch

import device_results as results


CLASS = "org.simplelive.tv.OfflineTest"
SECRET = "PRIVATE_DIAGNOSTIC_NEVER_OUTPUT"


def event(index, total, code, method=None):
    stack = f"INSTRUMENTATION_STATUS: stack={SECRET}\n  at {SECRET}\n" if code in (-4, -2, -1) else ""
    return (f"INSTRUMENTATION_STATUS: class={CLASS}\n"
            f"INSTRUMENTATION_STATUS: current={index}\n"
            "INSTRUMENTATION_STATUS: id=AndroidJUnitRunner\n"
            f"INSTRUMENTATION_STATUS: numtests={total}\n"
            f"{stack}INSTRUMENTATION_STATUS: stream=\n{SECRET}\n"
            f"INSTRUMENTATION_STATUS: test={method or f'case{index}'}\n"
            f"INSTRUMENTATION_STATUS_CODE: {code}\n")


def log(*codes):
    content = "".join(event(i, len(codes), 1) + event(i, len(codes), code)
                      for i, code in enumerate(codes, 1))
    run = len(codes) - codes.count(-3)
    failures = codes.count(-1) + codes.count(-2)
    summary = (f"FAILURES!!!\nTests run: {run},  Failures: {failures}" if failures
               else f"OK ({run} {'test' if run == 1 else 'tests'})")
    return (f"{content}INSTRUMENTATION_RESULT: stream=\n\nTime: 0.01\n{SECRET}\n"
            f"{summary}\n\nINSTRUMENTATION_CODE: -1\n")


def parse(text):
    return results.parse(io.StringIO(text))


class DeviceResultsTest(unittest.TestCase):
    def test_stream_only_messages_inside_active_method_are_not_passes(self):
        diagnostic = f"INSTRUMENTATION_STATUS: stream=\n{SECRET}\nINSTRUMENTATION_STATUS_CODE: 0\n"
        data = log(0).replace(event(1, 1, 1), event(1, 1, 1) + diagnostic * 2)
        report = parse(data)
        self.assertTrue(report["complete"])
        self.assertEqual(report["passed"], 1)
        self.assertEqual(report["executed"], 1)
        self.assertFalse(parse(diagnostic + data)["complete"])
        self.assertFalse(parse(data.replace(event(1, 1, 0), ""))["complete"])

    def test_counts_include_assumptions_only_in_junit_run(self):
        report = parse(log(0, -4, -2, -1, -3))
        self.assertEqual(report, dict(expected=5, started=5, run=4, executed=3, passed=1, failed=1,
                                      errors=1, skipped=2, complete=True, failed_tests=[CLASS + "#case3"],
                                      error_tests=[CLASS + "#case4"],
                                      skipped_tests=[CLASS + "#case2", CLASS + "#case5"]))
        self.assertNotIn(SECRET, json.dumps(report))

    def test_skips_are_never_counted_as_passes(self):
        report = parse(log(-3, -4))
        self.assertTrue(report["complete"])
        self.assertEqual(report["run"], 1)
        self.assertEqual(report["skipped"], 2)
        self.assertEqual(report["passed"], 0)
        self.assertEqual(report["executed"], 0)
        code, combined = self.cli(log(-3, -4).encode(), log(0).encode())
        self.assertNotEqual(code, 0)
        self.assertTrue(combined["total"]["complete"])

    def test_unpaired_duplicate_or_inconsistent_records_are_incomplete(self):
        data = log(0, 0)
        for bad in (
            data.replace(event(1, 2, 1), ""),
            data.replace(event(1, 2, 0), ""),
            data.replace(event(1, 2, 0), event(2, 2, 0)),
            data.replace(event(1, 2, 0), event(1, 2, 0, "different")),
            data.replace("case2", "case1"),
            data.replace("current=2", "current=1"),
            data.replace("current=2", "current=3"),
            data.replace("numtests=2", "numtests=3"),
            data.replace("numtests=2", "numtests=1", 1),
            data.replace("numtests=2", "numtests=2\nINSTRUMENTATION_STATUS: numtests=2", 1),
            data.replace("STATUS_CODE: 0", "STATUS_CODE: -7", 1),
            data.replace("STATUS_CODE: 0", "STATUS_CODE: 1", 1),
            data.replace("STATUS_CODE: 0", "STATUS_CODE: 0\nINSTRUMENTATION_STATUS_CODE: 0", 1),
        ):
            self.assertFalse(parse(bad)["complete"])

    def test_missing_or_inconsistent_summary_and_abort_cannot_succeed(self):
        data = log(0)
        for bad in (
            "", log(), event(1, 1, 1), data + data,
            data.replace("INSTRUMENTATION_RESULT: stream=", ""),
            data.replace("OK (1 test)", ""), data.replace("OK (1 test)", "OK (2 tests)"),
            data.replace("INSTRUMENTATION_CODE: -1", ""),
            data.replace("INSTRUMENTATION_CODE: -1", "INSTRUMENTATION_CODE: 0"),
            data + "INSTRUMENTATION_ABORTED: " + SECRET,
            data.replace("Time:", "INSTRUMENTATION_FAILED: "),
            data.replace("Time:", "INSTRUMENTATION_RESULT: shortMsg="),
            data.replace("Time:", "Process crashed. "),
            data.replace("Time:", "Tests run: malformed "),
            log(-2).replace("Failures: 1", "Failures: 2"),
            log(-1).replace("FAILURES!!!\nTests run: 1,  Failures: 1", "OK (1 test)"),
        ):
            self.assertFalse(parse(bad)["complete"])

    def test_method_identifiers_are_bounded_and_project_scoped(self):
        for invalid in (CLASS + "/path", "other.package.OfflineTest", "case1?token=" + SECRET,
                        SECRET + "@example.invalid", "x" * 129, "case1#other", "1case"):
            field = CLASS if invalid.endswith("Test") or "/path" in invalid else "case1"
            report = parse(log(-2).replace(field, invalid))
            self.assertFalse(report["complete"])
            self.assertNotIn(SECRET, json.dumps(report))
            self.assertEqual(report["failed_tests"], [])

    def cli(self, *payloads):
        streams = [io.BufferedReader(io.BytesIO(data)) if data is not None else FileNotFoundError(SECRET)
                   for data in payloads]
        capture = io.StringIO()
        with patch.object(results.Path, "open", side_effect=streams), redirect_stdout(capture):
            code = results.main([SECRET + ".log"] * len(payloads))
        self.assertNotIn(SECRET, capture.getvalue())
        return code, json.loads(capture.getvalue())

    def test_multiple_files_with_bom_and_windows_line_endings(self):
        code, report = self.cli(log(0, -4).replace("\n", "\r\n").encode("utf-16"),
                                log(-3, 0).encode("utf-8-sig"))
        self.assertEqual(code, 0)
        self.assertEqual(report["total"], dict(expected=4, started=4, run=3, executed=2, passed=2,
                                               failed=0, errors=0, skipped=2, complete=True))
        self.assertEqual([row["run"] for row in report["logs"]], [2, 1])

    def test_failure_error_or_unavailable_log_changes_exit_status(self):
        for payload in (log(-2).encode(), log(-1).encode(), b"\x80", b"", None, event(1, 2, 1).encode()):
            code, report = self.cli(payload, log(0).encode())
            self.assertNotEqual(code, 0)
            self.assertEqual(report["total"]["passed"], 1)
            self.assertTrue(report["logs"][1]["complete"])


if __name__ == "__main__":
    unittest.main()
