"""离线核对 HarmonyOS HAP 的结构、module.json、ABI ELF64、构建信息与随包许可。"""
import argparse
import hashlib
import json
from pathlib import Path
import re
import runpy
import shutil
import struct
import sys
from zipfile import BadZipFile, ZipFile

ROOT = Path(__file__).resolve().parents[2]
NATIVE = runpy.run_path(str(Path(__file__).with_name("native.py")))
checkout_git = NATIVE["checkout_git"]
BUILD_INFO_NAME = NATIVE["BUILD_INFO"]
GIT_SHA = NATIVE["GIT_SHA"]

BUNDLE_NAME = "com.simple_live.app"
NOTICES_FORMAT = "simple-live-harmonyos-notices-v1"
EXPECTED_ELF_MACHINE = {
    "arm64-v8a": 183,  # EM_AARCH64
    "x86_64": 62,      # EM_X86_64
}


def require(cond, msg):
    if not cond:
        raise ValueError(msg)


def read_elf64_dynamic_strings(data):
    """Extract DT_SONAME and DT_NEEDED entries from a little-endian ELF64 binary."""
    e_phoff = struct.unpack_from("<Q", data, 32)[0]
    e_phentsize, e_phnum = struct.unpack_from("<HH", data, 54)
    if e_phoff == 0 or e_phnum == 0:
        return None, []
    loads = []
    dyn_off = dyn_size = 0
    for i in range(e_phnum):
        off = e_phoff + i * e_phentsize
        if off + 56 > len(data):
            break
        p_type, _p_flags, p_offset, p_vaddr, _p_paddr, p_filesz, p_memsz, _p_align = struct.unpack_from(
            "<IIQQQQQQ", data, off
        )
        if p_type == 1:  # PT_LOAD
            loads.append((p_vaddr, p_vaddr + p_filesz, p_offset))
        elif p_type == 2:  # PT_DYNAMIC
            dyn_off, dyn_size = p_offset, p_filesz
    if dyn_off == 0 or dyn_size == 0:
        return None, []

    def vaddr_to_offset(va):
        for start, end, file_off in loads:
            if start <= va < end:
                return file_off + (va - start)
        return None

    strtab_va = None
    strtab_sz = 0
    soname_off = None
    needed_offs = []
    for pos in range(dyn_off, min(len(data), dyn_off + dyn_size) - 15, 16):
        d_tag, d_val = struct.unpack_from("<qQ", data, pos)
        if d_tag == 0:  # DT_NULL
            break
        if d_tag == 1:  # DT_NEEDED
            needed_offs.append(d_val)
        elif d_tag == 14:  # DT_SONAME
            soname_off = d_val
        elif d_tag == 5:  # DT_STRTAB
            strtab_va = d_val
        elif d_tag == 10:  # DT_STRSZ
            strtab_sz = d_val
    if strtab_va is None:
        return None, []
    strtab_file = vaddr_to_offset(strtab_va)
    if strtab_file is None:
        return None, []

    def read_cstr(rel):
        start = strtab_file + rel
        if strtab_sz and rel >= strtab_sz:
            return ""
        end = data.find(b"\x00", start)
        if end < 0:
            return ""
        return data[start:end].decode("utf-8", errors="replace")

    soname = read_cstr(soname_off) if soname_off is not None else None
    needed = [read_cstr(off) for off in needed_offs]
    return soname, needed


def check_elf64(data, expected_abi, so_name=None):
    require(len(data) >= 64, f"{expected_abi} ELF 文件过小")
    require(data[:4] == b"\x7fELF", f"{expected_abi} 不是有效 ELF 文件")
    require(data[4] == 2, f"{expected_abi} 不是 64 位 ELF")
    require(data[5] == 1, f"{expected_abi} 不是小端 ELF")
    machine = struct.unpack_from("<H", data, 18)[0]
    expected = EXPECTED_ELF_MACHINE[expected_abi]
    require(machine == expected, f"{expected_abi} ELF 架构不匹配: {machine} != {expected}")
    soname, needed = read_elf64_dynamic_strings(data)
    for dep in needed:
        require(
            not any(ch in dep for ch in ("/", "\\", ":")),
            f"{expected_abi}/{so_name or 'so'} DT_NEEDED 包含非法路径字符：{dep}",
        )
    if so_name == "libsimple_live_ohos.so" and struct.unpack_from("<H", data, 56)[0] > 0:
        require(soname == "libsimple_live_ohos.so",
                f"{expected_abi}/{so_name} DT_SONAME 不符：{soname}")
    return machine


def check_module_json(raw, expected_version=None):
    data = json.loads(raw.decode("utf-8"))
    app = data.get("app", {})
    mod = data.get("module", {})
    require(app.get("bundleName") == BUNDLE_NAME, f"bundleName 不符：{app.get('bundleName')}")
    ver_name = app.get("versionName")
    require(isinstance(ver_name, str) and ver_name.strip(), "versionName 无效")
    if expected_version is not None:
        require(ver_name == expected_version, f"versionName 不符：{ver_name} != {expected_version}")
    ver_code = app.get("versionCode")
    require(type(ver_code) is int and ver_code >= 1, f"versionCode 无效：{ver_code}")
    dev_types = mod.get("deviceTypes", [])
    for required_type in ("phone", "tablet", "2in1"):
        require(required_type in dev_types, f"deviceTypes 缺少 {required_type}：{dev_types}")
    return {
        "bundle_name": app.get("bundleName"),
        "version_name": ver_name,
        "version_code": ver_code,
        "build_mode": app.get("buildMode"),
        "debug": app.get("debug"),
        "device_types": dev_types,
    }


def check_build_info(archive, root):
    info_path = f"resources/rawfile/{BUILD_INFO_NAME}"
    lock_path = "resources/rawfile/licenses/rust/Cargo.lock"
    names = set(archive.namelist())
    require(info_path in names, f"缺少随包构建信息：{info_path}")
    require(lock_path in names, f"缺少随包 Cargo.lock：{lock_path}")
    record = json.loads(archive.read(info_path).decode("utf-8"))
    require(record.get("schema") == 1, "构建信息 schema 无效")
    api = record.get("core_api_version")
    require(type(api) is int and api >= 1, "core_api_version 无效")
    bundled_lock = archive.read(lock_path)
    require(record.get("cargo_lock_sha256") == hashlib.sha256(bundled_lock).hexdigest(),
            "构建信息与随包 Cargo.lock 摘要不一致")
    sha, dirty = record.get("git_sha"), record.get("git_dirty")
    require((sha is None and dirty is None) or (
        isinstance(sha, str) and re.fullmatch(GIT_SHA, sha.encode()) and isinstance(dirty, bool)
    ), "构建信息 git_sha 或 git_dirty 无效")
    local_lock = (root / "Cargo.lock").read_bytes()
    return {
        "hap": record,
        "verification": {
            **checkout_git(root),
            "cargo_lock_matches_hap": local_lock == bundled_lock,
        },
    }


def check_licenses(archive, root):
    prefix = "resources/rawfile/licenses/"
    names = {i.filename for i in archive.infolist() if i.filename.startswith(prefix) and not i.is_dir()}
    require(names, "HAP 缺少随包 licenses/ 目录")
    for doc in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        entry = prefix + doc
        require(entry in names, f"缺少随包许可文件：{doc}")
        require(archive.read(entry) == (root / doc).read_bytes(), f"随包许可与仓库不一致：{doc}")
    review = json.loads(archive.read(prefix + "review.json").decode("utf-8"))
    require(review.get("format") == NOTICES_FORMAT, f"许可清单格式无效：{review.get('format')}")
    require(review.get("rust_unresolved") == [], f"存在待补 Rust 许可材料：{review.get('rust_unresolved')}")
    index = json.loads(archive.read(prefix + "rust/index.json").decode("utf-8"))
    count = review.get("rust_count")
    require(isinstance(index, list) and type(count) is int and len(index) == count > 0,
            "Rust 许可索引计数不符")
    return {"files": len(names), "rust": count}


def is_unsigned(archive):
    # Hvigor 的未签名 HAP 最后一个文件紧接 ZIP 中央目录。签名工具会在两者之间插入签名块。
    last = max(archive.infolist(), key=lambda entry: entry.header_offset)
    with Path(archive.filename).open("rb") as stream:
        stream.seek(last.header_offset + 26)
        name_len, extra_len = struct.unpack("<HH", stream.read(4))
        end = stream.tell() + name_len + extra_len + last.compress_size
    return end == archive.start_dir and not any(
        name.upper().startswith("META-INF/") and name.upper().endswith((".SF", ".RSA", ".EC", ".DSA"))
        for name in archive.namelist()
    )


def verify(hap_path, expected_version=None, abis=("arm64-v8a", "x86_64"), require_build_info=False,
           root=ROOT, *, require_unsigned=False):
    path = Path(hap_path)
    require(path.is_file() and path.stat().st_size > 0, f"HAP 不存在或为空：{path}")
    with ZipFile(path) as archive:
        names = archive.namelist()
        require(len(names) == len(set(names)), "HAP 包含重名 ZIP 条目")
        require(archive.testzip() is None, "HAP CRC 校验失败")
        require("module.json" in names, "HAP 缺少 module.json")
        require("ets/modules.abc" in names, "HAP 缺少 ets/modules.abc")
        demo = [n for n in names if n.startswith("resources/rawfile/demo/")]
        require(not demo, f"HAP 不应包含调试样片：{demo}")
        manifest = check_module_json(archive.read("module.json"), expected_version=expected_version)
        unsigned = is_unsigned(archive)
        if require_unsigned:
            require(unsigned, "HAP 含签名或无法确认未签名")
        checked_libs = {}
        for abi in abis:
            for so in ("libentry.so", "libsimple_live_ohos.so"):
                entry = f"libs/{abi}/{so}"
                require(entry in names, f"HAP 缺少原生库：{entry}")
                checked_libs[entry] = check_elf64(archive.read(entry), abi, so_name=so)
        provenance = check_build_info(archive, root)
        if require_build_info:
            hap_info, local = provenance["hap"], provenance["verification"]
            require(hap_info["git_sha"] is not None and hap_info["git_sha"] == local["git_sha"], "缺少匹配提交")
            require(hap_info["git_dirty"] is False, "正式构建不能来自脏工作树")
            require(local["cargo_lock_matches_hap"], "随包 Cargo.lock 不一致")
        licenses = check_licenses(archive, root)
    with path.open("rb") as f:
        sha256 = hashlib.file_digest(f, "sha256").hexdigest()
    return {
        "hap": path.as_posix(),
        "bytes": path.stat().st_size,
        "sha256": sha256,
        "unsigned": unsigned,
        "manifest": manifest,
        "libs": checked_libs,
        "provenance": provenance,
        "licenses": licenses,
    }


def release_metadata(report):
    manifest = report["manifest"]
    require(report["unsigned"], "仅允许发布未签名 HAP")
    require(manifest["build_mode"] == "release" and manifest["debug"] is False, "仅允许发布 Release HAP")
    for abi in EXPECTED_ELF_MACHINE:
        require(f"libs/{abi}/libentry.so" in report["libs"], f"发布包缺少架构 {abi}")
    version = manifest["version_name"]
    require(re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?", version), "发布版本号无效")
    return {
        "platform": "harmonyos",
        "bundle_name": manifest["bundle_name"],
        "version_name": version,
        "version_code": manifest["version_code"],
        "unsigned": True,
        "abis": list(EXPECTED_ELF_MACHINE),
        "hap": f"simple_live-{version}-harmonyos-nosign.hap",
        "sha256": report["sha256"],
    }


def write_release_files(report, directory):
    meta = release_metadata(report)
    directory.mkdir(parents=True, exist_ok=True)
    name = meta["hap"]
    shutil.copyfile(report["hap"], directory / name)
    (directory / (name + ".sha256")).write_text(f"{meta['sha256']}  {name}\n", encoding="ascii", newline="\n")
    (directory / "harmonyos-meta.json").write_text(
        json.dumps(meta, ensure_ascii=False, indent=2) + "\n", encoding="utf-8"
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--hap", type=Path, required=True)
    parser.add_argument("--expected-version")
    parser.add_argument("--abis", default="arm64-v8a,x86_64")
    parser.add_argument("--require-build-info", action="store_true")
    parser.add_argument("--require-unsigned", action="store_true")
    parser.add_argument("--release-dir", type=Path, help="严格校验后输出未签名 HAP、SHA-256 和发布元数据")
    args = parser.parse_args()
    if args.release_dir and not args.expected_version:
        parser.error("--release-dir 需要 --expected-version")
    abis = tuple(a.strip() for a in args.abis.split(",") if a.strip())
    try:
        report = verify(args.hap, args.expected_version, abis,
                        args.require_build_info or bool(args.release_dir),
                        require_unsigned=args.require_unsigned or bool(args.release_dir))
        if args.release_dir:
            write_release_files(report, args.release_dir)
    except (BadZipFile, OSError, ValueError, KeyError, TypeError, struct.error) as err:
        sys.exit(f"HAP 校验失败：{err}")
    print(json.dumps(report, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
