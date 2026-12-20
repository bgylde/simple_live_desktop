"""安装体积的离线契约。只使用内存 APK 和模拟的命令响应。"""
import hashlib
import io
import json
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch
import zipfile

import install_size as size


SERIAL = "emulator-5588"
ABI = "arm64-v8a"
APK = Path("private-name.apk")
SIZE_LINE = "SLSIZE appBytes=4294967296 dataBytes=32 cacheBytes=16"
SUCCESS = f"\r\norg.simplelive.bridge.InstalledSizeDeviceTest:\r\n{SIZE_LINE}\r\n.\r\nTime: 0.2\r\n\r\nOK (1 test)\r\n"


def fixture(mobile=False, extra=None):
    names = ["libsimple_live_ffi.so", "libjnidispatch.so"]
    if mobile:
        names.append("libandroidx.graphics.path.so")
    buf = io.BytesIO()
    with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as archive:
        for name in names:
            archive.writestr(f"lib/{ABI}/{name}", b"x" * 512)
        if extra:
            archive.writestr(extra, b"x")
    return buf.getvalue()


class InstallSizeTest(unittest.TestCase):
    def setUp(self):
        self.blob = fixture()
        self.package = size.PACKAGES["app-tv"]
        self.responses = {}
        self.commands = []
        self.use_directory("/data/app/~~opaque==/" + self.package + "-hidden_123==")
        self.enterContext(patch.object(Path, "open", side_effect=lambda *_: io.BytesIO(self.blob)))
        self.enterContext(patch.object(size, "shell", side_effect=self.fake_shell))

    def use_directory(self, directory):
        self.directory = directory
        self.path = directory + "/base.apk"

    def fake_shell(self, serial, *args):
        self.assertEqual(serial, SERIAL)
        self.commands.append(args)
        digest = hashlib.sha256(self.blob).hexdigest()
        replies = {
            ("getprop", "ro.build.version.sdk"): "33",
            ("pm", "path", self.package): "package:" + self.path,
            ("dumpsys", "package", self.package): (
                f"Packages:\n  Package [{self.package}] (abc):\n    primaryCpuAbi={ABI}\n"
                "    dataDir=/data/user/0/private-name\n  Package [other] (def):\n    primaryCpuAbi=x86"),
            ("sha256sum", self.path): f"{digest}  {self.path}",
            ("du", "-sk", self.path): "4\t" + self.path,
            ("du", "-sk", self.directory): "20\t" + self.directory,
            ("find", self.directory, "-type", "f", "-exec", "stat", "-c", "%s", "{}", "+"):
                f"0\n{len(self.blob)}\n8000",
            ("am", "instrument", "-w", "-e", "class", "org.simplelive.bridge.InstalledSizeDeviceTest",
             "-e", "sizePackage", self.package, "org.simplelive.bridge.test/androidx.test.runner.AndroidJUnitRunner"):
                SUCCESS,
        }
        self.assertIn(args, replies)
        return self.responses.get(args[0], replies[args])

    def measure(self, **overrides):
        args = dict(serial=SERIAL, app="app-tv", apk=APK, abi=ABI, debug=False)
        return size.measure(**{**args, **overrides})

    def test_separate_logical_and_allocated_sizes_without_paths(self):
        report = self.measure()
        self.assertNotIn("storage_stats", report)
        self.assertNotIn("am", [args[0] for args in self.commands])
        self.assertEqual(report["signed_apk_bytes"], len(self.blob))
        self.assertEqual(report["api"], 33)
        self.assertEqual(report["abi"], ABI)
        self.assertEqual(report["apk_sha256"], hashlib.sha256(self.blob).hexdigest())
        self.assertEqual(report["base_apk"], dict(file_bytes=len(self.blob), allocated_kib=4))
        self.assertEqual(report["code_directory"], dict(file_bytes=len(self.blob) + 8000, allocated_kib=20))
        self.assertEqual(set(report["libraries"]), {"libsimple_live_ffi.so", "libjnidispatch.so"})
        for item in report["libraries"].values():
            self.assertEqual(item["bytes"], 512)
            self.assertLess(item["compressed_bytes"], item["bytes"])
        for private in (SERIAL, "/", "private-name", "hidden_123", "opaque", self.package):
            self.assertNotIn(private, json.dumps(report))

    def test_debug_mobile_legacy_directory(self):
        self.blob = fixture(mobile=True)
        self.package = size.PACKAGES["app-mobile"] + ".debug"
        self.use_directory(f"/data/app/{self.package}-1")
        report = self.measure(app="app-mobile", debug=True)
        self.assertIn("libandroidx.graphics.path.so", report["libraries"])

    def test_storage_stats_only_after_abi_and_digest_for_each_release(self):
        for app in ("app-tv", "app-mobile"):
            self.commands.clear()
            self.blob = fixture(mobile=app == "app-mobile")
            self.package = size.PACKAGES[app]
            self.use_directory(f"/data/app/~~opaque==/{self.package}-opaque==")
            self.responses = {"find": None, "du": None}
            report = self.measure(app=app, storage_stats=True)
            self.assertEqual(report["storage_stats"], dict(appBytes=4294967296, dataBytes=32, cacheBytes=16))
            self.assertIsNone(report["code_directory"]["allocated_kib"])
            names = [command[0] for command in self.commands]
            self.assertEqual(names.count("am"), 1)
            self.assertLess(names.index("dumpsys"), names.index("sha256sum"))
            self.assertLess(names.index("sha256sum"), names.index("am"))
            self.assertEqual(names[-1], "pm")
            self.assertNotIn("InstalledSizeDeviceTest", json.dumps(report))

    def test_storage_stats_unavailable_preserves_other_measurements(self):
        for response in (None, "", "Permission denied private-name", "OK (1 test)", SIZE_LINE,
                         SUCCESS + "FAILURES!!!", "INSTRUMENTATION_ABORTED: private-name\n" + SUCCESS):
            self.commands.clear()
            self.responses = {"am": response}
            report = self.measure(storage_stats=True)
            self.assertEqual(sum(args[0] == "am" for args in self.commands), 1)
            self.assertIsNone(report["storage_stats"])
            self.assertEqual(report["base_apk"]["allocated_kib"], 4)
            self.assertEqual(report["code_directory"]["file_bytes"], len(self.blob) + 8000)
            self.assertNotIn("private-name", json.dumps(report))

    def test_storage_stats_never_launches_on_debug_bad_identity_or_old_api(self):
        with self.assertRaises(size.Invalid):
            self.measure(storage_stats=True, debug=True)
        self.assertEqual(self.commands, [])
        for bad in ({"pm": None}, {"dumpsys": None}, {"sha256sum": "0" * 64 + "  " + self.path}):
            self.responses = bad
            with self.assertRaises(size.Invalid):
                self.measure(storage_stats=True)
        self.responses = {"getprop": "28"}
        self.assertIsNone(self.measure(storage_stats=True)["storage_stats"])
        self.assertNotIn("am", [args[0] for args in self.commands])

    def test_partial_denied_or_empty_measurements_are_unknown(self):
        for incomplete in (None, "", "0", "Permission denied", "4096\nPermission denied", "100\n100"):
            with self.subTest(incomplete=incomplete):
                self.responses = {"find": incomplete, "du": incomplete}
                report = self.measure()
                self.assertEqual(report["code_directory"], dict(file_bytes=None, allocated_kib=None))
                self.assertIsNone(report["base_apk"]["allocated_kib"])
                self.assertEqual(report["base_apk"]["file_bytes"], len(self.blob))
        for invalid in ("0", "-1", "1.5", "100\n2"):
            self.assertIsNone(size.allocated(invalid + "\t" + self.path, self.path))
        self.responses = {"find": None}
        self.assertEqual(self.measure()["code_directory"], dict(file_bytes=None, allocated_kib=20))

    def test_rejects_other_packages_split_packages_and_unsafe_paths_before_queries(self):
        for bad in (
            self.path.replace(self.package, self.package + ".debug"), self.path + "\npackage:" + self.path,
            self.path.replace("base.apk", "split.apk"), self.path.replace("/app/", "/user/0/"),
            self.path.replace("opaque", "../other"), self.path.replace("hidden", "unsafe;id"),
            self.path.replace("hidden", "hidden/../data"), self.path.replace("base.apk", "base.apk/.."),
        ):
            with self.subTest(bad=bad):
                self.commands.clear()
                self.responses = {"pm": "package:" + bad}
                with self.assertRaises(size.Invalid):
                    self.measure()
                self.assertEqual(self.commands[-1][0], "pm")

    def test_must_verify_device_identity_before_disk_queries(self):
        for bad in ({"getprop": "unknown"}, {"pm": None}, {"dumpsys": "primaryCpuAbi=arm64-v8a"},
                    {"dumpsys": f"Package [{self.package}] (aa):\n primaryCpuAbi=x86_64"},
                    {"sha256sum": None}, {"sha256sum": "0" * 64 + "  " + self.path},
                    {"sha256sum": hashlib.sha256(self.blob).hexdigest() + "  /data/private"}):
            self.responses = bad
            with self.assertRaises(size.Invalid):
                self.measure()
        self.assertFalse(any(c[0] in ("du", "find") for c in self.commands))

    def test_reject_invalid_local_targets_without_adb(self):
        for invalid in ({"serial": "localhost:5555"}, {"serial": "emulator-5588;id"},
                        {"serial": "emulator-90000"}, {"abi": "other"}, {"app": "other"},
                        {"app": "app-mobile"}, {"apk": Path("other.zip")}, {"abi": "x86"}):
            with self.assertRaises(size.Invalid):
                self.measure(**invalid)
        self.blob = fixture(extra="lib/x86/libsimple_live_ffi.so")
        with self.assertRaises(size.Invalid):
            self.measure()
        self.assertEqual(self.commands, [])


class CommandTest(unittest.TestCase):
    def test_instrumentation_rejects_malformed_inconsistent_duplicate_or_failed_output(self):
        for malformed in (
            "appBytes=1 dataBytes=2", "appBytes=0 dataBytes=0 cacheBytes=0",
            "appBytes=123 dataBytes=-1 cacheBytes=0", "appBytes=1 dataBytes=1 cacheBytes=-1",
            "appBytes=1 dataBytes=10 cacheBytes=11", "appBytes=9223372036854775808 dataBytes=0 cacheBytes=0",
            "appBytes=1 dataBytes=9223372036854775808 cacheBytes=0", "appBytes=1 dataBytes=1 cacheBytes=1 extra",
        ):
            self.assertIsNone(size.parse_storage_stats(f"SLSIZE {malformed}\nOK (1 test)"))
        for reply in (
            SIZE_LINE + SUCCESS, SUCCESS + SIZE_LINE, SUCCESS + "OK (1 test)",
            "OK (1 test)\n" + SIZE_LINE, "FAILURES!!!" + SUCCESS, "INSTRUMENTATION_FAILED: error" + SUCCESS,
            "java.lang.IllegalStateException: private-name" + SUCCESS, "SLSIZE invalid" + SUCCESS,
            SIZE_LINE + "\nOK (2 tests)", SIZE_LINE + "\nOK (1 test)\nprivate-name",
        ):
            self.assertIsNone(size.parse_storage_stats(reply))
        self.assertEqual(size.parse_storage_stats("SLSIZE appBytes=123 dataBytes=0 cacheBytes=0\nOK (1 test)"),
                         dict(appBytes=123, dataBytes=0, cacheBytes=0))

    def test_reject_partial_output_even_on_exit_zero(self):
        for code, warning in [(1, b""), (0, b"permission denied")]:
            response = subprocess.CompletedProcess([], code, b"1024\tprivate-name", warning)
            with patch.object(subprocess, "run", return_value=response):
                self.assertIsNone(size.shell(SERIAL, "du", "-sk", "mock"))
        with patch.object(subprocess, "run", side_effect=subprocess.TimeoutExpired([], 30)):
            self.assertIsNone(size.shell(SERIAL, "du", "-sk", "mock"))


if __name__ == "__main__":
    unittest.main()
