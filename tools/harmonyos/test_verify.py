"""Offline unit tests for tools/harmonyos/verify.py."""
import hashlib
import json
from pathlib import Path
import struct
import sys
import tempfile
import unittest
from zipfile import ZipFile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import verify


def make_elf64(machine, soname=None, needed=()):
    header = bytearray(64)
    header[:4] = b"\x7fELF"
    header[4] = 2
    header[5] = 1
    struct.pack_into("<H", header, 18, machine)
    if soname is None and not needed:
        return bytes(header)

    strtab = bytearray(b"\x00")
    def add_str(s):
        off = len(strtab)
        strtab.extend(s.encode("utf-8") + b"\x00")
        return off

    dyn_entries = []
    if soname is not None:
        dyn_entries.append((14, add_str(soname)))  # DT_SONAME
    for dep in needed:
        dyn_entries.append((1, add_str(dep)))      # DT_NEEDED
    strtab_off = 64 + 2 * 56
    dyn_off = strtab_off + len(strtab)
    dyn_entries.append((5, strtab_off))            # DT_STRTAB
    dyn_entries.append((10, len(strtab)))          # DT_STRSZ
    dyn_entries.append((0, 0))                     # DT_NULL
    dyn_bytes = b"".join(struct.pack("<qQ", t, v) for t, v in dyn_entries)
    total = dyn_off + len(dyn_bytes)

    struct.pack_into("<Q", header, 32, 64)         # e_phoff
    struct.pack_into("<HH", header, 54, 56, 2)     # e_phentsize, e_phnum
    ph_load = struct.pack("<IIQQQQQQ", 1, 5, 0, 0, 0, total, total, 0x1000)
    ph_dyn = struct.pack("<IIQQQQQQ", 2, 6, dyn_off, dyn_off, dyn_off, len(dyn_bytes), len(dyn_bytes), 8)
    return bytes(header) + ph_load + ph_dyn + bytes(strtab) + dyn_bytes


def make_hap(path, root, version="1.1.0", include_demo=False, bad_needed=None, *, debug=False, signed=False):
    lock_bytes = (root / "Cargo.lock").read_bytes()
    with ZipFile(path, "w") as z:
        z.writestr("module.json", json.dumps({
            "app": {"bundleName": "com.simple_live.app", "versionName": version, "versionCode": 10100,
                    "debug": debug, "buildMode": "debug" if debug else "release"},
            "module": {"deviceTypes": ["phone", "tablet", "2in1"]},
        }))
        z.writestr("ets/modules.abc", b"abc")
        for abi, machine in (("arm64-v8a", 183), ("x86_64", 62)):
            for so in ("libentry.so", "libsimple_live_ohos.so"):
                if so == "libsimple_live_ohos.so":
                    raw = make_elf64(machine, soname="libsimple_live_ohos.so", needed=("libc.so",))
                else:
                    deps = (bad_needed,) if bad_needed else ("libsimple_live_ohos.so", "libc.so")
                    raw = make_elf64(machine, needed=deps)
                z.writestr(f"libs/{abi}/{so}", raw)
        z.writestr("resources/rawfile/simple-live-build.json", json.dumps({
            "schema": 1,
            "git_sha": "a" * 40,
            "git_dirty": False,
            "core_api_version": 2,
            "cargo_lock_sha256": hashlib.sha256(lock_bytes).hexdigest(),
        }))
        z.writestr("resources/rawfile/licenses/LICENSE", (root / "LICENSE").read_bytes())
        z.writestr("resources/rawfile/licenses/THIRD_PARTY_NOTICES.md", (root / "THIRD_PARTY_NOTICES.md").read_bytes())
        z.writestr("resources/rawfile/licenses/review.json", json.dumps({
            "format": verify.NOTICES_FORMAT,
            "rust_count": 1,
            "rust_unresolved": [],
        }))
        z.writestr("resources/rawfile/licenses/rust/index.json", json.dumps([{"name": "demo"}]))
        z.writestr("resources/rawfile/licenses/rust/Cargo.lock", lock_bytes)
        if include_demo:
            z.writestr("resources/rawfile/demo/sample.flv", b"FLV")
        if signed:
            block = b"<hap sign block>" + struct.pack("<I", 3)
            z.fp.write(block)
            z.start_dir += len(block)


class VerifyHarmonyOsTest(unittest.TestCase):
    def test_release_files_and_rejection_of_signed_or_debug_build(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name in ("Cargo.lock", "LICENSE", "THIRD_PARTY_NOTICES.md"):
                (root / name).write_bytes(b"fixture")
            source = root / "entry-default-unsigned.hap"
            version = "1.1.0-beta.1"
            make_hap(source, root, version)
            report = verify.verify(source, version, root=root, require_unsigned=True)
            out = root / "out"
            verify.write_release_files(report, out)
            meta = json.loads((out / "harmonyos-meta.json").read_bytes())
            name = "simple_live-1.1.0-beta.1-harmonyos-nosign.hap"
            self.assertEqual(meta["hap"], name)
            self.assertEqual(meta["abis"], ["arm64-v8a", "x86_64"])
            self.assertTrue(meta["unsigned"])
            self.assertEqual(source.read_bytes(), (out / name).read_bytes())
            self.assertEqual((out / (name + ".sha256")).read_text(), f"{meta['sha256']}  {name}\n")
            with self.assertRaisesRegex(ValueError, "versionName"):
                verify.verify(source, "1.1.0", root=root)
            with self.assertRaisesRegex(ValueError, "x86_64"):
                verify.release_metadata(verify.verify(source, abis=("arm64-v8a",), root=root))
            make_hap(source, root, debug=True)
            with self.assertRaisesRegex(ValueError, "Release"):
                verify.release_metadata(verify.verify(source, root=root))
            make_hap(source, root, signed=True)
            with self.assertRaisesRegex(ValueError, "签名"):
                verify.verify(source, root=root, require_unsigned=True)

    def test_valid_hap_and_demo_rejection(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "Cargo.lock").write_bytes(b"lock")
            (root / "LICENSE").write_bytes(b"lic")
            (root / "THIRD_PARTY_NOTICES.md").write_bytes(b"notice")
            hap = root / "ok.hap"
            make_hap(hap, root)
            report = verify.verify(hap, expected_version="1.1.0", root=root)
            self.assertEqual(report["manifest"]["bundle_name"], "com.simple_live.app")
            self.assertEqual(report["licenses"]["rust"], 1)

            bad = root / "bad.hap"
            make_hap(bad, root, include_demo=True)
            with self.assertRaises(ValueError):
                verify.verify(bad, expected_version="1.1.0", root=root)

            bad_dep = root / "bad_dep.hap"
            make_hap(bad_dep, root, bad_needed="Z:/example/libsimple_live_ohos.so")
            with self.assertRaises(ValueError):
                verify.verify(bad_dep, expected_version="1.1.0", root=root)


if __name__ == "__main__":
    unittest.main()
