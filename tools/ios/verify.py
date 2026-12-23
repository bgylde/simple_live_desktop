"""离线核对 iOS 未签名 IPA 的结构、Info.plist、ARM64 Mach-O、签名隔离、调试样片、构建信息与随包许可。"""
import argparse
import hashlib
import json
from pathlib import Path
import plistlib
import re
import runpy
import struct
import sys
from zipfile import BadZipFile, ZipFile

ROOT = Path(__file__).resolve().parents[2]
NATIVE = runpy.run_path(str(Path(__file__).with_name("native.py")))
checkout_git = NATIVE["checkout_git"]
BUILD_INFO_NAME = NATIVE["BUILD_INFO"]
GIT_SHA = NATIVE["GIT_SHA"]

APP_PREFIX = "Payload/Simple Live.app/"
BUNDLE_ID = "com.simple-live.app"
DISPLAY_NAME = "Simple Live"
EXECUTABLE = "Simple Live"
NOTICES_FORMAT = "simple-live-ios-notices-v1"

MH_MAGIC_64 = 0xFEEDFACF
FAT_MAGIC = 0xCAFEBABE
FAT_CIGAM = 0xBEBAFECA
FAT_MAGIC_64 = 0xCAFEBABF
FAT_CIGAM_64 = 0xBFBAFECA
CPU_TYPE_ARM64 = 0x0100000C


def require(condition, message):
    if not condition:
        raise ValueError(message)


def check_macho_arm64(data):
    """核对单架构或 Fat Mach-O 是否包含有效的 64 位 ARM64 可执行头（纯标准库）。"""
    require(len(data) >= 32, "主可执行文件过小，不是有效 Mach-O")
    magic_le = struct.unpack_from("<I", data, 0)[0]
    if magic_le == MH_MAGIC_64:
        cputype = struct.unpack_from("<I", data, 4)[0]
        require(cputype == CPU_TYPE_ARM64, f"主可执行文件不是 ARM64 架构：0x{cputype:x}")
        return {"format": "macho64", "arches": ["arm64"]}
    magic_be = struct.unpack_from(">I", data, 0)[0]
    if magic_be in (FAT_MAGIC, FAT_MAGIC_64):
        nfat = struct.unpack_from(">I", data, 4)[0]
        require(0 < nfat < 16, f"Fat Mach-O 架构数量异常：{nfat}")
        is_64 = magic_be == FAT_MAGIC_64
        entry_size = 32 if is_64 else 20
        require(len(data) >= 8 + nfat * entry_size, "Fat Mach-O 头不完整")
        has_arm64 = False
        arches = []
        for idx in range(nfat):
            offset = 8 + idx * entry_size
            cputype = struct.unpack_from(">I", data, offset)[0]
            if is_64:
                slice_off, slice_size = struct.unpack_from(">QQ", data, offset + 8)
            else:
                slice_off, slice_size = struct.unpack_from(">II", data, offset + 8)
            require(slice_off >= 8 and slice_size >= 32 and slice_off + slice_size <= len(data),
                    "Fat Mach-O slice 越界")
            if cputype == CPU_TYPE_ARM64:
                slice_magic = struct.unpack_from("<I", data, slice_off)[0]
                require(slice_magic == MH_MAGIC_64, "ARM64 slice 不是有效 64 位 Mach-O")
                has_arm64 = True
                arches.append("arm64")
            else:
                arches.append(f"0x{cputype:x}")
        require(has_arm64, f"Fat Mach-O 缺少 ARM64 slice：{arches}")
        return {"format": "fat", "arches": arches}
    if magic_le in (FAT_MAGIC, FAT_MAGIC_64, FAT_CIGAM, FAT_CIGAM_64):
        # 已处理大端 magic，小端命中说明字节序异常
        raise ValueError(f"不支持的 Mach-O 魔数：0x{magic_le:08x}")
    raise ValueError(f"主可执行文件不是有效的 64 位 Mach-O：0x{magic_le:08x}")


def check_plist(raw, expected_version=None):
    plist = plistlib.loads(raw)
    require(isinstance(plist, dict), "Info.plist 根节点必须为字典")
    bundle_id = plist.get("CFBundleIdentifier")
    require(bundle_id == BUNDLE_ID, f"Bundle ID 与正式包不符：{bundle_id}")
    executable = plist.get("CFBundleExecutable")
    require(executable == EXECUTABLE, f"CFBundleExecutable 与预期不符：{executable}")
    display = plist.get("CFBundleDisplayName") or plist.get("CFBundleName")
    require(display == DISPLAY_NAME, f"应用显示名与预期不符：{display}")
    version_name = plist.get("CFBundleShortVersionString")
    require(isinstance(version_name, str) and version_name.strip(), "CFBundleShortVersionString 无效")
    if expected_version is not None:
        require(version_name == expected_version,
                f"CFBundleShortVersionString 不符：{version_name} != {expected_version}")
    version_code_raw = plist.get("CFBundleVersion")
    require(isinstance(version_code_raw, str) and re.fullmatch(r"[1-9][0-9]*", version_code_raw),
            f"CFBundleVersion 必须为正整数字符串：{version_code_raw}")
    return {
        "bundle_id": bundle_id,
        "executable": executable,
        "display_name": display,
        "version_name": version_name,
        "version_code": int(version_code_raw),
    }


def check_unsigned_and_samples(names, require_unsigned):
    file_names = [n for n in names if not n.endswith("/")]
    for name in file_names:
        require(name.startswith(APP_PREFIX), f"IPA 包含意外路径：{name}")
    sig_items = [
        n for n in file_names
        if "/_CodeSignature/" in n or n.endswith(".mobileprovision")
    ]
    if require_unsigned:
        require(not sig_items, f"未签名 IPA 不应包含签名或描述文件：{sig_items}")
    demo_items = [
        n for n in file_names
        if n.startswith(APP_PREFIX + "demo/")
        or n.lower().endswith((".flv", ".m3u8", ".ts", ".mp4", ".m4s"))
    ]
    require(not demo_items, f"Release IPA 包含调试样片：{demo_items}")
    return len(sig_items) == 0


def check_build_info(archive, root):
    info_path = APP_PREFIX + BUILD_INFO_NAME
    lock_path = APP_PREFIX + "licenses/rust/Cargo.lock"
    names = set(archive.namelist())
    require(info_path in names, f"缺少随包构建信息：{BUILD_INFO_NAME}")
    require(lock_path in names, "缺少随包 Cargo.lock")
    require(archive.getinfo(info_path).file_size <= 1024, "构建信息过大")

    def unique(fields):
        require(len(dict(fields)) == len(fields), "构建信息字段重复")
        return dict(fields)

    record = json.loads(archive.read(info_path).decode("utf-8"), object_pairs_hook=unique)
    fields = {"schema", "git_sha", "git_dirty", "core_api_version", "cargo_lock_sha256"}
    require(isinstance(record, dict) and record.keys() == fields, "构建信息字段不匹配")
    require(type(record["schema"]) is int and record["schema"] == 1, "构建信息格式版本无效")
    api = record["core_api_version"]
    require(type(api) is int and 1 <= api <= 0xFFFFFFFF, "Core 接口版本无效")
    sha, dirty = record["git_sha"], record["git_dirty"]
    require((sha is None and dirty is None) or (
        isinstance(sha, str) and re.fullmatch(GIT_SHA, sha.encode()) and isinstance(dirty, bool)
    ), "构建信息 Git 版本或工作树状态无效")

    bundled_lock = archive.read(lock_path)
    lock_digest = hashlib.sha256(bundled_lock).hexdigest()
    require(record["cargo_lock_sha256"] == lock_digest, "构建信息与随包 Cargo.lock 摘要不一致")

    local_lock = (root / "Cargo.lock").read_bytes()
    return {
        "ipa": record,
        "verification": {
            **checkout_git(root),
            "cargo_lock_matches_ipa": local_lock == bundled_lock,
            "cargo_lock_sha256": hashlib.sha256(local_lock).hexdigest(),
        },
    }


def require_build_info_clean(provenance):
    ipa, local = provenance["ipa"], provenance["verification"]
    require(ipa["git_sha"] is not None and ipa["git_sha"] == local["git_sha"], "缺少匹配的构建提交")
    require(ipa["git_dirty"] is False, "正式构建不能来自脏工作树")
    require(local["cargo_lock_matches_ipa"], "随包 Cargo.lock 与核对工作区不一致")


def check_licenses(archive, root):
    prefix = APP_PREFIX + "licenses/"
    names = {i.filename for i in archive.infolist() if i.filename.startswith(prefix) and not i.is_dir()}
    require(names, "IPA 缺少随包 licenses/ 目录")
    for doc in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        entry = prefix + doc
        require(entry in names, f"缺少随包许可文件：{doc}")
        require(archive.read(entry) == (root / doc).read_bytes(), f"随包许可文件与仓库不一致：{doc}")
    review_path = prefix + "review.json"
    require(review_path in names, "缺少 licenses/review.json")
    review = json.loads(archive.read(review_path).decode("utf-8"))
    require(review.get("format") == NOTICES_FORMAT, f"许可清单格式无效：{review.get('format')}")
    require(review.get("rust_unresolved") == [], f"存在待补 Rust 许可材料：{review.get('rust_unresolved')}")

    rust_dir = prefix + "rust/"
    require(rust_dir + "review.json" in names, "缺少 licenses/rust/review.json")
    require(json.loads(archive.read(rust_dir + "review.json").decode("utf-8")) == [],
            "licenses/rust/review.json 存在未解决项")
    require(rust_dir + "index.json" in names, "缺少 licenses/rust/index.json")
    index = json.loads(archive.read(rust_dir + "index.json").decode("utf-8"))
    count = review.get("rust_count")
    require(isinstance(index, list) and type(count) is int and len(index) == count > 0,
            "Rust 许可索引计数不符")
    for row in index:
        require(row.get("license") and row.get("files"), "Rust 依赖缺少许可声明或正文")
        for rel in row["files"].values():
            require(rust_dir + rel in names, f"Rust 许可索引指向缺失的正文：{rel}")
    return {"files": len(names), "rust": count}


def verify(ipa_path, expected_version=None, require_unsigned=False, require_build_info=False, root=ROOT):
    path = Path(ipa_path)
    require(path.is_file() and path.stat().st_size > 0, f"IPA 文件不存在或为空：{path}")
    with ZipFile(path) as archive:
        names = archive.namelist()
        require(len(names) == len(set(names)), "IPA 包含重名 ZIP 条目")
        require(archive.testzip() is None, "IPA 条目 CRC 校验失败")
        unsigned = check_unsigned_and_samples(names, require_unsigned)
        plist_path = APP_PREFIX + "Info.plist"
        exe_path = APP_PREFIX + EXECUTABLE
        require(plist_path in names, "IPA 缺少 Info.plist")
        require(exe_path in names, f"IPA 缺少主可执行文件：{EXECUTABLE}")
        manifest = check_plist(archive.read(plist_path), expected_version=expected_version)
        macho = check_macho_arm64(archive.read(exe_path))
        provenance = check_build_info(archive, root)
        if require_build_info:
            require_build_info_clean(provenance)
        licenses = check_licenses(archive, root)
    with path.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return {
        "ipa": path.as_posix(),
        "bytes": path.stat().st_size,
        "sha256": digest,
        "unsigned": unsigned,
        "manifest": manifest,
        "macho": macho,
        "provenance": provenance,
        "licenses": licenses,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ipa", type=Path, required=True)
    parser.add_argument("--expected-version")
    parser.add_argument("--require-unsigned", action="store_true")
    parser.add_argument("--require-build-info", action="store_true")
    args = parser.parse_args()
    try:
        report = verify(
            args.ipa,
            expected_version=args.expected_version,
            require_unsigned=args.require_unsigned,
            require_build_info=args.require_build_info,
        )
    except (BadZipFile, OSError, KeyError, TypeError, ValueError, struct.error, plistlib.InvalidFileException) as error:
        sys.exit(f"IPA 校验失败：{error}")
    print(json.dumps(report, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
