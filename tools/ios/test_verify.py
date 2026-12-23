"""iOS 未签名 IPA 校验工具的离线合成用例。运行 python -B tools/ios/test_verify.py。"""
import hashlib
import json
from pathlib import Path
import plistlib
import runpy
import struct
import tempfile
import unittest
from unittest.mock import patch
from zipfile import ZipFile

verify = runpy.run_path(str(Path(__file__).with_name("verify.py")))

APP_PREFIX = verify["APP_PREFIX"]
SHA = "a" * 40
LOCK = b'[[package]]\nname="simple_live_ffi"\nversion="1.1.0"\n'
LICENSE = b"GPL-3.0-only synthetic\n"
NOTICES = b"Third party notices synthetic\n"


def arm64_macho():
    return struct.pack("<8I", 0xFEEDFACF, 0x0100000C, 0, 2, 0, 0, 0, 0)


def x86_64_macho():
    return struct.pack("<8I", 0xFEEDFACF, 0x01000007, 0, 2, 0, 0, 0, 0)


def fat_macho(entries):
    # entries: list of (cputype, payload_bytes)
    header = struct.pack(">II", 0xCAFEBABE, len(entries))
    offset = 8 + 20 * len(entries)
    table = b""
    body = b""
    for cputype, payload in entries:
        table += struct.pack(">IIIII", cputype, 0, offset, len(payload), 0)
        body += payload
        offset += len(payload)
    return header + table + body


def build_ipa(
    path,
    *,
    bundle_id="com.simple-live.app",
    display_name="Simple Live",
    executable_name="Simple Live",
    version_name="1.1.0",
    version_code="10100",
    macho=None,
    signed=False,
    profile=False,
    demo=False,
    dirty=False,
    git_sha=SHA,
    rust_unresolved=None,
    include_license_text=True,
    lock_bytes=LOCK,
    extra_entries=None,
):
    plist = {
        "CFBundleIdentifier": bundle_id,
        "CFBundleDisplayName": display_name,
        "CFBundleExecutable": executable_name,
        "CFBundleShortVersionString": version_name,
        "CFBundleVersion": version_code,
    }
    build_info = {
        "schema": 1,
        "git_sha": git_sha,
        "git_dirty": dirty,
        "core_api_version": 2,
        "cargo_lock_sha256": hashlib.sha256(lock_bytes).hexdigest(),
    }
    review = {
        "format": verify["NOTICES_FORMAT"],
        "rust_count": 1,
        "rust_unresolved": [] if rust_unresolved is None else rust_unresolved,
    }
    rust_index = [
        {"name": "demo_crate", "version": "1.0.0", "license": "MIT", "files": {"LICENSE": "texts/abc.txt"}}
    ]
    with ZipFile(path, "w") as zf:
        zf.writestr(APP_PREFIX + "Info.plist", plistlib.dumps(plist))
        zf.writestr(APP_PREFIX + executable_name, arm64_macho() if macho is None else macho)
        zf.writestr(APP_PREFIX + "simple-live-build.json", json.dumps(build_info))
        zf.writestr(APP_PREFIX + "licenses/LICENSE", LICENSE)
        zf.writestr(APP_PREFIX + "licenses/THIRD_PARTY_NOTICES.md", NOTICES)
        zf.writestr(APP_PREFIX + "licenses/review.json", json.dumps(review))
        zf.writestr(APP_PREFIX + "licenses/rust/Cargo.lock", lock_bytes)
        zf.writestr(APP_PREFIX + "licenses/rust/review.json", json.dumps([]))
        zf.writestr(APP_PREFIX + "licenses/rust/index.json", json.dumps(rust_index))
        if include_license_text:
            zf.writestr(APP_PREFIX + "licenses/rust/texts/abc.txt", b"MIT License\n")
        if signed:
            zf.writestr(APP_PREFIX + "_CodeSignature/CodeResources", b"<plist/>")
        if profile:
            zf.writestr(APP_PREFIX + "embedded.mobileprovision", b"profile")
        if demo:
            zf.writestr(APP_PREFIX + "demo/demo.flv", b"FLV")
        if extra_entries:
            for k, v in extra_entries.items():
                zf.writestr(k, v)


class VerifyIosTests(unittest.TestCase):
    def _make_root(self, tmp):
        root = Path(tmp) / "repo"
        root.mkdir()
        (root / "Cargo.lock").write_bytes(LOCK)
        (root / "LICENSE").write_bytes(LICENSE)
        (root / "THIRD_PARTY_NOTICES.md").write_bytes(NOTICES)
        return root

    def _run_verify(self, ipa, root, **kwargs):
        with patch.dict(verify["verify"].__globals__, {"checkout_git": lambda _r: {"git_sha": SHA, "git_dirty": False}}):
            return verify["verify"](ipa, root=root, **kwargs)

    def test_valid_unsigned_arm64_and_fat_ipa(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = self._make_root(tmp)
            ipa = Path(tmp) / "simple_live-1.1.0-ios-nosign.ipa"
            build_ipa(ipa)
            report = self._run_verify(ipa, root, expected_version="1.1.0", require_unsigned=True, require_build_info=True)
            self.assertTrue(report["unsigned"])
            self.assertEqual(report["manifest"]["bundle_id"], "com.simple-live.app")
            self.assertEqual(report["manifest"]["version_name"], "1.1.0")
            self.assertEqual(report["manifest"]["version_code"], 10100)
            self.assertEqual(report["macho"]["arches"], ["arm64"])
            self.assertEqual(report["licenses"]["rust"], 1)

            fat_ipa = Path(tmp) / "fat.ipa"
            build_ipa(fat_ipa, macho=fat_macho([(0x01000007, x86_64_macho()), (0x0100000C, arm64_macho())]))
            fat_report = self._run_verify(fat_ipa, root, require_unsigned=True)
            self.assertIn("arm64", fat_report["macho"]["arches"])

    def test_rejects_signed_profile_demo_and_unexpected_paths(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = self._make_root(tmp)
            for label, opts in (
                ("signed", dict(signed=True)),
                ("profile", dict(profile=True)),
                ("demo", dict(demo=True)),
                ("extra_media", dict(extra_entries={APP_PREFIX + "sample.ts": b"TS"})),
                ("outside_payload", dict(extra_entries={"SwiftSupport/lib.dylib": b"bad"})),
            ):
                with self.subTest(label=label):
                    ipa = Path(tmp) / f"{label}.ipa"
                    build_ipa(ipa, **opts)
                    with self.assertRaises(ValueError):
                        self._run_verify(ipa, root, require_unsigned=True)

    def test_rejects_bad_identity_version_arch_and_dirty_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = self._make_root(tmp)
            for label, opts, kw in (
                ("debug_id", dict(bundle_id="com.simple-live.app.debug"), {}),
                ("wrong_ver", dict(version_name="1.0.4"), dict(expected_version="1.1.0")),
                ("bad_code", dict(version_code="0"), {}),
                ("non_int_code", dict(version_code="1.1.0"), {}),
                ("x86_macho", dict(macho=x86_64_macho()), {}),
                ("fat_no_arm64", dict(macho=fat_macho([(0x01000007, x86_64_macho())])), {}),
                ("dirty_git", dict(dirty=True), dict(require_build_info=True)),
                ("wrong_sha", dict(git_sha="b" * 40), dict(require_build_info=True)),
                ("lock_mismatch", dict(lock_bytes=b"other"), dict(require_build_info=True)),
                ("unresolved_license", dict(rust_unresolved=["foo 1.0.0"]), {}),
                ("missing_license_text", dict(include_license_text=False), {}),
            ):
                with self.subTest(label=label):
                    ipa = Path(tmp) / f"{label}.ipa"
                    build_ipa(ipa, **opts)
                    with self.assertRaises(ValueError):
                        self._run_verify(ipa, root, **kw)


if __name__ == "__main__":
    unittest.main()
