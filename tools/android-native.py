"""Build the matching Rust binaries and UniFFI sources from the workspace root."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
TARGET = ROOT / "target"
GIT_SHA = rb"[0-9a-f]{40}(?:[0-9a-f]{24})?"
BUILD_INFO = "assets/simple-live-build.json"
ANDROID_API = 23
ABIS = {
    "x86": ("i686-linux-android", "i686-linux-android"),
    "x86_64": ("x86_64-linux-android", "x86_64-linux-android"),
    "arm64-v8a": ("aarch64-linux-android", "aarch64-linux-android"),
    "armeabi-v7a": ("armv7-linux-androideabi", "armv7a-linux-androideabi"),
}


def checkout_git(root):
    # 源码归档可能落在另一个仓库中，不借用上层仓库的 HEAD。
    unknown = dict(git_sha=None, git_dirty=None)
    if not (root / ".git").exists():
        return unknown
    try:
        status = subprocess.run(
            ["git", "--no-optional-locks", "status", "--porcelain=v2", "--branch", "--no-ahead-behind",
             "--untracked-files=normal", "--ignore-submodules=none", "-z"],
            cwd=root, check=True, capture_output=True, timeout=10).stdout.split(b"\0")
    except (OSError, subprocess.SubprocessError):
        return unknown
    prefix = b"# branch.oid "
    head = next((line.removeprefix(prefix) for line in status if line.startswith(prefix)), b"")
    if not re.fullmatch(GIT_SHA, head):
        return unknown
    return dict(git_sha=head.decode("ascii"), git_dirty=any(s and not s.startswith(b"# ") for s in status))


def source_snapshot(root):
    return dict(**checkout_git(root), cargo_lock_sha256=hashlib.sha256((root / "Cargo.lock").read_bytes()).hexdigest())


def write_build_info(out, snapshot, version):
    if snapshot != source_snapshot(ROOT):
        sys.exit("生成绑定期间 Git 版本、工作树状态或锁文件发生变化，请重新构建")
    if not 1 <= version <= 0xffffffff:
        sys.exit("Core 接口版本无效")
    record = dict(schema=1, core_api_version=version, **snapshot)
    dest = out / BUILD_INFO
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes((json.dumps(record, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii"))


def cargo(*args, extra=None):
    subprocess.run(["cargo", *args], cwd=ROOT, check=True,
                   env={**os.environ, "CARGO_TARGET_DIR": str(TARGET), **(extra or {})})


def android(ndk, abi, profile, out, pack_relocations=False):
    triple, clang = ABIS[abi]
    host = {"Windows": "windows", "Linux": "linux", "Darwin": "darwin"}[platform.system()]
    tools = ndk / "toolchains" / "llvm" / "prebuilt" / (host + "-x86_64") / "bin"
    cc = tools / (clang + f"{ANDROID_API}-clang" + (".cmd" if host == "windows" else ""))
    if not cc.is_file():
        sys.exit(f"缺少 NDK 编译器 {cc}")
    key = triple.replace("-", "_")
    env = {
        f"CARGO_TARGET_{key.upper()}_LINKER": str(cc),
        f"AR_{key}": str(tools / "llvm-ar"),
        f"CC_{key}": str(cc),
    }
    # Android 自 API 23 起支持此格式。只为最终动态库传递链接参数，宿主绑定与依赖保持原配置。
    args = ["--locked", "--lib", "-p", "simple_live_ffi", "--target", triple]
    if profile == "release":
        args.append("--release")
    if pack_relocations:
        cargo("rustc", *args, "--", "-Clink-arg=-Wl,--pack-dyn-relocs=android", extra=env)
    else:
        cargo("build", *args, extra=env)
    dest = out / "jni" / abi
    dest.mkdir(parents=True, exist_ok=True)
    shutil.copy2(TARGET / triple / profile / "libsimple_live_ffi.so", dest)


def kotlin_unsigned_checksums(source):
    """Rust 校验值为 u16。部分 Android 7 ARM32 设备把 JNA Short 返回值零扩展到 32 位。"""
    symbol = r"uniffi_simple_live_ffi_checksum_[A-Za-z0-9_]+"
    declared = re.findall(rf"(?m)^[ \t]*external\s+fun\s+({symbol})\s*\(\s*\)\s*:\s*Short\b", source)
    blocks = list(re.finditer(
        r"(?ms)^private fun uniffiCheckApiChecksums\(lib:\s*IntegrityCheckingUniffiLib\)\s*\{(.*?)^\}", source))
    guard = re.compile(
        rf"(?P<before>if\s*\(\s*)lib\.(?P<name>{symbol})\(\)\s*!=\s*(?P<value>[0-9]{{1,5}})\.toShort\(\)"
        r'(?P<after>\s*\)\s*\{\s*throw\s+RuntimeException\("UniFFI API checksum mismatch[^"\r\n]*"\)\s*\})')

    # 跟随导出接口增减。每个原生声明必须恰有一次检查，模板变化时停止，不能漏改或跳过异常。
    invalid = "UniFFI Kotlin 校验模板与预期不符，请核对 ARM32 校验值转换"
    calls = re.findall(r"(?m)^[ \t]*uniffiCheckApiChecksums\(this\)[ \t]*\r?$", source)
    if len(blocks) != 1 or len(calls) != 1:
        raise ValueError(invalid)
    block = blocks[0]
    body = block[1]
    checked = [match["name"] for match in guard.finditer(body)]
    if (not declared or len(set(declared)) != len(declared) or sorted(checked) != sorted(declared)
            or len(re.findall(symbol, source)) != 2 * len(declared) or guard.sub("", body).strip()):
        raise ValueError(invalid)

    def unsigned(match):
        value = int(match["value"])
        if value > 0xffff:
            raise ValueError("UniFFI Kotlin 校验值超出 u16 范围")
        # 保留全部 16 位、原始符号和异常分支，契约版本与业务 Short 不参与转换。
        return f'{match["before"]}(lib.{match["name"]}().toInt() and 0xffff) != {value}{match["after"]}'

    return source[:block.start(1)] + guard.sub(unsigned, body) + source[block.end(1):]


def bindings(out, language):
    snapshot = source_snapshot(ROOT) if language == "kotlin" else None
    library = {"win32": "simple_live_ffi.dll", "darwin": "libsimple_live_ffi.dylib"}.get(
        sys.platform, "libsimple_live_ffi.so")
    cargo("build", "--locked", "-p", "simple_live_ffi", "--features", "bindgen",
          "--lib", "--bin", "simple-live-bindgen")
    exe = "simple-live-bindgen.exe" if sys.platform == "win32" else "simple-live-bindgen"
    subprocess.run([TARGET / "debug" / exe, "generate", "--library", TARGET / "debug" / library,
                    "--config", ROOT / "crates" / "simple_live_ffi" / "uniffi.toml",
                    "--language", language, "--out-dir", out / language, "--no-format"],
                   cwd=ROOT, check=True)
    if snapshot is not None:
        kotlin = out / "kotlin/uniffi/simple_live_ffi/simple_live_ffi.kt"
        try:
            source = kotlin_unsigned_checksums(kotlin.read_bytes().decode("utf-8"))
        except ValueError as error:
            sys.exit(str(error))
        kotlin.write_bytes(source.encode("utf-8"))
        version = subprocess.check_output([TARGET / "debug" / exe, "--core-api-version"], cwd=ROOT)
        write_build_info(out, snapshot, int(version))


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--abis", default="", help="comma separated Android ABIs")
    parser.add_argument("--profile", choices=["debug", "release"], default="debug")
    parser.add_argument("--ndk", type=Path)
    parser.add_argument("--pack-relocations", action="store_true", help="为 Android 动态库启用压缩重定位表")
    parser.add_argument("--language", choices=["kotlin", "swift"])
    parser.add_argument("--out", type=Path, default=TARGET / "android" / "native")
    args = parser.parse_args()
    if args.pack_relocations and not args.abis:
        parser.error("--pack-relocations 仅适用于 Android ABI")
    if args.abis:
        if not args.ndk:
            parser.error("Android 构建需要 --ndk")
        for name in args.abis.split(","):
            if name not in ABIS:
                parser.error(f"不支持的 ABI {name}")
            android(args.ndk, name, args.profile, args.out, args.pack_relocations)
    if args.language:
        bindings(args.out, args.language)
    elif not args.abis:
        parser.error("请指定 --language 或 --abis")
