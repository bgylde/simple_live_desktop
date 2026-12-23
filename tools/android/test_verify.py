"""APK 来源核对的离线合成用例。运行 python -B tools/android/test_verify.py。"""
import hashlib
from io import BytesIO
import json
from pathlib import Path
import runpy
import subprocess
import unittest
from unittest.mock import patch
from zipfile import ZipFile

verify = runpy.run_path(str(Path(__file__).with_name("verify.py")))
LOCK = b'[[package]]\nname="simple_live_ffi"\nversion="2.1.3"\n[[package]]\nname="uniffi"\nversion="0.30.0"\n'
SHA = b"a" * 40
STATUS = b"# branch.oid " + SHA + b"\0# branch.head main\0"
RECORD = dict(schema=1, git_sha=SHA.decode(), git_dirty=True, core_api_version=1,
              cargo_lock_sha256=hashlib.sha256(LOCK).hexdigest())
STAMP = b'repositories {\n system: GIT\n local_root_path: "$PROJECT_DIR"\n revision: "' + b"b" * 40 + b'"\n}\n'


class VerifyBadging(unittest.TestCase):
    abis = ["x86_64", "arm64-v8a"]
    touch = "  uses-feature-not-required: name='android.hardware.touchscreen'"
    leanback = "  uses-feature-not-required: name='android.software.leanback'"
    box_entry = "launchable-activity: name='org.simplelive.tv.MainActivity'  label='' icon=''"
    tv_entry = "leanback-launchable-activity: name='org.simplelive.tv.MainActivity'  label='' icon='' banner=''"
    phone_entry = "launchable-activity: name='org.simplelive.mobile.MainActivity'  label='' icon=''"

    def fixture(self, app, debug):
        tv = app == "app-tv"
        package = ("com.simple_live.tv" if tv else "com.simple_live.app") + (".debug" if debug else "")
        lines = [
            f"package: name='{package}' versionCode='12' versionName='0.1.0' compileSdkVersion='36'",
            f"minSdkVersion:'{23 if tv else 24}'", "targetSdkVersion:'36'", "application-label:'Simple Live'",
            "application-icon-160:'res/No.png'",
            "application: label='Simple Live' icon='res/No.png'" + (" banner='res/7y.xml'" if tv else ""),
        ]
        if debug:
            lines.append("application-debuggable")
        lines.extend([self.box_entry, self.tv_entry] if tv else [self.phone_entry])
        lines.append("feature-group: label=''")
        lines.extend([self.touch, self.leanback] if tv else ["  uses-feature: name='android.hardware.faketouch'"])
        lines.append("native-code: 'arm64-v8a' 'x86_64'")
        return "\r\n".join(lines) + "\r\n"

    def test_identity_entrance_and_debug_flag_match_each_variant(self):
        for app, base, activity in (("app-tv", "com.simple_live.tv", "org.simplelive.tv.MainActivity"),
                                    ("app-mobile", "com.simple_live.app", "org.simplelive.mobile.MainActivity")):
            for debug in (False, True):
                with self.subTest(app=app, debug=debug):
                    text = self.fixture(app, debug)
                    info = verify["check_badging"](text, app, debug, self.abis)
                    self.assertEqual(info["package"], base + (".debug" if debug else ""))
                    self.assertIs(type(info["version_code"]), int)
                    self.assertEqual((info["version_code"], info["version_name"]), (12, "0.1.0"))
                    self.assertEqual((info["min_sdk"], info["target_sdk"]), (23 if app == "app-tv" else 24, 36))
                    self.assertIs(info["debuggable"], debug)
                    self.assertEqual(info["activity"], activity)
                    wrong = text.replace("application-debuggable", "") if debug else text + "application-debuggable\n"
                    with self.assertRaises(ValueError):
                        verify["check_badging"](wrong, app, debug, self.abis)

    def test_wrong_identity_version_sdk_brand_or_abi_is_rejected(self):
        for app in ("app-tv", "app-mobile"):
            text = self.fixture(app, True)
            for old, new in ((".debug'", "'"), ("com.simple_live.", "invalid."), ("MainActivity", "OtherActivity"),
                             ("Code='12'", "Code='0'"), ("Code='12'", "Code='1.5'"), ("Name='0.1.0'", "Name=''"),
                             (f"minSdkVersion:'{23 if app == 'app-tv' else 24}'",
                              f"minSdkVersion:'{24 if app == 'app-tv' else 23}'"),
                             ("targetSdkVersion:'36'", "targetSdkVersion:'35'"),
                             ("Simple Live", "Other"), ("icon='res/No.png'", "icon=''"),
                             (" 'x86_64'", ""), ("'x86_64'", "'x86'"), (" 'x86_64'", " 'x86_64' 'x86'")):
                with self.subTest(app=app, old=old, new=new), self.assertRaises(ValueError):
                    verify["check_badging"](text.replace(old, new), app, True, self.abis)

    def test_tv_and_mobile_launchers_and_required_features_are_not_interchangeable(self):
        tv = self.fixture("app-tv", False)
        phone = self.fixture("app-mobile", False)
        required_leanback = self.leanback.replace("-not-required", "")
        for bad in (tv.replace(self.tv_entry, ""), tv.replace(self.box_entry + "\r\n", ""),
                    tv + self.box_entry, tv + self.tv_entry, tv.replace(self.box_entry + "\r\n", self.phone_entry + "\r\n"),
                    tv.replace(self.tv_entry, self.tv_entry.replace("MainActivity", "OtherActivity")),
                    tv.replace(" banner='res/7y.xml'", ""), tv.replace(self.touch, ""),
                    tv.replace(self.touch, self.touch.replace("-not-required", "")), tv.replace(self.leanback, ""),
                    tv.replace(self.leanback, required_leanback), tv + required_leanback):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify["check_badging"](bad, "app-tv", False, self.abis)
        for bad in (phone.replace(self.phone_entry, ""), phone + self.tv_entry, phone + required_leanback):
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                verify["check_badging"](bad, "app-mobile", False, self.abis)


class VerifyProvenance(unittest.TestCase):
    def report(self, *, stamp=None, lock=LOCK, local=LOCK, git=True, status=STATUS, record=None):
        with ZipFile(BytesIO(), "w") as apk:
            apk.writestr(verify["APK_LOCK"], lock)
            if stamp is not None:
                apk.writestr(verify["APK_VCS"], stamp)
            if record is not None:
                apk.writestr(verify["BUILD_INFO"], record if isinstance(record, bytes) else json.dumps(record))
            with patch.object(Path, "exists", return_value=git), patch.object(Path, "read_bytes", return_value=local), \
                    patch("subprocess.run") as run:
                if isinstance(status, Exception):
                    run.side_effect = status
                else:
                    run.return_value.stdout = status
                report = verify["provenance"](apk, Path("synthetic"))
                if not git:
                    run.assert_not_called()
                return report

    def test_new_package_has_independent_core_and_checkout_state(self):
        report = self.report(record=RECORD)
        verify["require_build_info"](report)
        self.assertTrue(report["apk"]["git_dirty"])
        self.assertFalse(report["verification"]["git_dirty"])
        self.assertEqual(report["apk"]["core_api_version"], 1)
        self.assertEqual(report["apk"]["simple_live_ffi_version"], "2.1.3")
        self.assertEqual(self.report(record=RECORD, git=False)["apk"]["git_sha"], SHA.decode())
        unknown = self.report(record=dict(RECORD, git_sha=None, git_dirty=None))
        self.assertIsNone(unknown["apk"]["git_sha"])
        for old in (self.report(), unknown, self.report(record=RECORD, local=LOCK + b"\n"),
                    self.report(record=dict(RECORD, git_sha="b" * 40))):
            with self.assertRaises(ValueError):
                verify["require_build_info"](old)

    def test_invalid_build_records_are_rejected(self):
        for fields in (dict(schema=True), dict(schema=2), dict(git_sha="short"), dict(git_dirty=1),
                       dict(git_sha=None), dict(git_dirty=None), dict(cargo_lock_sha256="a" * 64),
                       dict(path="private"), *(dict(core_api_version=v) for v in (0, -1, 2**32, True, "1", 1.0))):
            with self.subTest(fields=fields), self.assertRaises(ValueError):
                self.report(record=dict(RECORD, **fields))
        for data in (b"{", b"{}", b"[1]", b" " * 1025, b'{"schema":1,' + json.dumps(RECORD).encode()[1:]):
            with self.assertRaises(ValueError):
                self.report(record=data)
        with self.assertRaises(ValueError):
            self.report(record=RECORD, lock=LOCK + b"\n")

    def test_conflicting_agp_stamp_is_rejected(self):
        with self.assertRaises(ValueError):
            self.report(stamp=STAMP, record=RECORD)
        same = STAMP.replace(b"b" * 40, SHA)
        self.assertTrue(self.report(stamp=same, record=RECORD)["apk"]["git_dirty"])
        with self.assertRaises(ValueError):
            self.report(stamp=same.replace(b"}", b" worktree_status: WORKTREE_STATUS_CLEAN\n}"), record=RECORD)

    def test_binding_generation_detects_changing_inputs(self):
        snapshot = {k: RECORD[k] for k in ("git_sha", "git_dirty", "cargo_lock_sha256")}
        with patch.object(Path, "read_bytes", return_value=LOCK), patch.object(Path, "exists", return_value=True), \
                patch("subprocess.run") as run, patch.object(Path, "write_bytes") as write, patch.object(Path, "mkdir"):
            run.return_value.stdout = STATUS
            with self.assertRaises(SystemExit):
                verify["NATIVE"]["write_build_info"](Path("synthetic"), snapshot, 1)
            write.assert_not_called()
            run.return_value.stdout = STATUS + b"? synthetic_path\0"
            verify["NATIVE"]["write_build_info"](Path("synthetic"), snapshot, 1)
            self.assertEqual(json.loads(write.call_args.args[0]), RECORD)

    def test_bridge_apk_may_have_more_abis_but_must_match_each_packaged_library(self):
        with ZipFile(BytesIO(), "w") as apk:
            lib = "lib/x86/libsimple_live_ffi.so"
            apk.writestr(lib, b"test")
            apk.writestr(verify["BUILD_INFO"], json.dumps(RECORD))

            def compare(data=b"test", record=RECORD):
                with ZipFile(BytesIO(), "w") as bridge:
                    if data is not None:
                        bridge.writestr(lib, data)
                    bridge.writestr("lib/arm64-v8a/libsimple_live_ffi.so", b"other")
                    if record is not None:
                        bridge.writestr(verify["BUILD_INFO"], json.dumps(record))
                    return verify["check_bridge"](apk, bridge, ["x86"])

            self.assertEqual(compare(), {"x86": hashlib.sha256(b"test").hexdigest()})
            for data in (None, b"", b"rest"):
                with self.assertRaises(ValueError):
                    compare(data)
            for record in (None, dict(RECORD, core_api_version=2), dict(RECORD, git_dirty=False)):
                with self.assertRaises(ValueError):
                    compare(record=record)

    def test_dirty_checkout_is_never_assigned_to_apk(self):
        for item in (b"? synthetic_path", b"1 M. synthetic_path", b"1 .M synthetic_path"):
            report = self.report(status=STATUS + item + b"\0")
            self.assertEqual(report["verification"]["git_sha"], SHA.decode())
            self.assertTrue(report["verification"]["git_dirty"])
            self.assertIsNone(report["apk"]["git_sha"])
            self.assertIsNone(report["apk"]["git_dirty"])
            self.assertNotIn("synthetic_path", json.dumps(report))

    def test_embedded_revision_is_independent_of_checkout(self):
        report = self.report(stamp=STAMP)
        self.assertEqual(report["apk"]["git_sha"], "b" * 40)
        self.assertIsNone(report["apk"]["git_dirty"])
        self.assertFalse(report["verification"]["git_dirty"])
        self.assertEqual(report["verification"]["git_sha"], SHA.decode())
        dirty = STAMP.replace(b"}", b" worktree_status: WORKTREE_STATUS_DIRTY\n}")
        self.assertTrue(self.report(stamp=dirty)["apk"]["git_dirty"])

    def test_no_git_or_ambiguous_metadata_stays_unknown(self):
        for stamp in (None, b"generate_error_reason: NO_SUPPORTED_VCS_FOUND\n", STAMP * 2,
                      STAMP.replace(b"GIT", b"OTHER"), STAMP.replace(b"b" * 40, b"short")):
            report = self.report(stamp=stamp, git=False)
            self.assertIsNone(report["apk"]["git_sha"])
            self.assertIsNone(report["verification"]["git_sha"])
            self.assertIsNone(report["verification"]["git_dirty"])
        for failure in (FileNotFoundError(), subprocess.CalledProcessError(1, "git"), b"# branch.oid (initial)\0"):
            self.assertIsNone(self.report(status=failure)["verification"]["git_dirty"])

    def test_lock_digest_uses_exact_archive_bytes_and_versions_have_distinct_meaning(self):
        report = self.report(local=LOCK.replace(b"\n", b"\r\n"))
        apk = report["apk"]
        self.assertEqual(apk["cargo_lock_sha256"], hashlib.sha256(LOCK).hexdigest())
        self.assertFalse(report["verification"]["cargo_lock_matches_apk"])
        self.assertTrue(self.report()["verification"]["cargo_lock_matches_apk"])
        self.assertEqual(apk["simple_live_ffi_version"], "2.1.3")
        self.assertEqual(apk["uniffi_version"], "0.30.0")
        self.assertIsNone(apk["core_api_version"])
        multi = LOCK + b'[[package]]\nname="uniffi"\nversion="0.32.0"\n'
        self.assertIsNone(self.report(lock=multi)["apk"]["uniffi_version"])

    def test_require_signed_rejects_unsigned_release_apk(self):
        self.assertTrue(verify["ensure_signed"](Path("app-tv-release.apk"), False, True))
        self.assertTrue(verify["ensure_signed"](Path("app-tv-debug.apk"), True, True))
        self.assertFalse(verify["ensure_signed"](Path("app-tv-release-unsigned.apk"), False, False))
        with self.assertRaises(ValueError):
            verify["ensure_signed"](Path("app-tv-release-unsigned.apk"), False, True)


if __name__ == "__main__":
    unittest.main()
