"""Build Simple Live iOS static libraries, XCFramework, and UniFFI Swift bindings."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[2]
TARGET = ROOT / "target"
GIT_SHA = rb"[0-9a-f]{40}(?:[0-9a-f]{24})?"
BUILD_INFO = "simple-live-build.json"
IOS_DEPLOYMENT_TARGET = "17.0"
IOS_TARGETS = {
    "device": "aarch64-apple-ios",
    "sim-arm64": "aarch64-apple-ios-sim",
    "sim-x86_64": "x86_64-apple-ios",
}


def checkout_git(root):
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
    env = {
        **os.environ,
        "CARGO_TARGET_DIR": str(TARGET),
        "IPHONEOS_DEPLOYMENT_TARGET": IOS_DEPLOYMENT_TARGET,
        **(extra or {}),
    }
    subprocess.run(["cargo", *args], cwd=ROOT, check=True, env=env)


def build_target(target_key, profile):
    triple = IOS_TARGETS[target_key]
    sdk = "iphoneos" if target_key == "device" else "iphonesimulator"
    sdk_path = subprocess.check_output(["xcrun", "--sdk", sdk, "--show-sdk-path"], text=True).strip()
    args = ["--locked", "--lib", "-p", "simple_live_ffi", "--target", triple]
    if profile == "release":
        args.append("--release")
    env = {
        "SDKROOT": sdk_path,
        "IPHONEOS_DEPLOYMENT_TARGET": IOS_DEPLOYMENT_TARGET,
    }
    cargo("build", *args, extra=env)
    lib_path = TARGET / triple / profile / "libsimple_live_ffi.a"
    if not lib_path.is_file():
        sys.exit(f"未生成静态库：{lib_path}")
    return lib_path


def generate_swift_bindings(staging):
    library = TARGET / "debug" / ("libsimple_live_ffi.dylib" if sys.platform == "darwin" else "libsimple_live_ffi.so")
    cargo("build", "--locked", "-p", "simple_live_ffi", "--features", "bindgen",
          "--lib", "--bin", "simple-live-bindgen")
    exe = TARGET / "debug" / "simple-live-bindgen"
    swift_dir = staging / "swift"
    swift_dir.mkdir(parents=True, exist_ok=True)
    subprocess.run([exe, "generate", "--library", library,
                    "--config", ROOT / "crates" / "simple_live_ffi" / "uniffi.toml",
                    "--language", "swift", "--out-dir", swift_dir, "--no-format"],
                   cwd=ROOT, check=True)
    version = int(subprocess.check_output([exe, "--core-api-version"], cwd=ROOT).decode("ascii").strip())
    return swift_dir, version


def create_xcframework(device_lib, sim_libs, swift_dir, out_xcfw):
    headers_dir = swift_dir.parent / "headers"
    headers_dir.mkdir(parents=True, exist_ok=True)
    header = swift_dir / "simple_live_ffiFFI.h"
    modulemap = swift_dir / "simple_live_ffiFFI.modulemap"
    if not header.is_file() or not modulemap.is_file():
        sys.exit(f"缺少 UniFFI 生成的头文件或 modulemap：{swift_dir}")
    shutil.copy2(header, headers_dir / "simple_live_ffiFFI.h")
    shutil.copy2(modulemap, headers_dir / "module.modulemap")

    slices = []
    if device_lib is not None:
        slices += ["-library", str(device_lib), "-headers", str(headers_dir)]
    if sim_libs:
        if len(sim_libs) == 1:
            sim_fat = sim_libs[0]
        else:
            sim_fat = swift_dir.parent / "libsimple_live_ffi_sim.a"
            subprocess.run(["lipo", "-create", *[str(p) for p in sim_libs], "-output", str(sim_fat)], check=True)
        slices += ["-library", str(sim_fat), "-headers", str(headers_dir)]
    if not slices:
        sys.exit("至少需要一个 iOS 或 Simulator 构建目标")

    if out_xcfw.exists():
        shutil.rmtree(out_xcfw)
    subprocess.run(["xcodebuild", "-create-xcframework", *slices, "-output", str(out_xcfw)], check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--profile", choices=["debug", "release"], default="debug")
    parser.add_argument("--targets", default="device,sim-arm64",
                        help="逗号分隔的目标：device,sim-arm64,sim-x86_64")
    parser.add_argument("--out", type=Path, default=TARGET / "ios")
    args = parser.parse_args()

    if sys.platform != "darwin":
        sys.exit("iOS 原生库与 XCFramework 需要在 macOS 上构建")

    target_keys = [item.strip() for item in args.targets.split(",") if item.strip()]
    if not target_keys or any(k not in IOS_TARGETS for k in target_keys):
        parser.error(f"无效目标列表：{args.targets}")

    out_dir = args.out.resolve()
    generated = out_dir / "generated"
    generated.mkdir(parents=True, exist_ok=True)
    snapshot = source_snapshot(ROOT)

    device_lib = None
    sim_libs = []
    for key in target_keys:
        lib = build_target(key, args.profile)
        if key == "device":
            device_lib = lib
        else:
            sim_libs.append(lib)

    with tempfile.TemporaryDirectory(dir=out_dir) as tmp:
        staging = Path(tmp)
        swift_dir, version = generate_swift_bindings(staging)
        create_xcframework(device_lib, sim_libs, swift_dir, out_dir / "SimpleLiveFFI.xcframework")
        swift_file = swift_dir / "SimpleLiveFFI.swift"
        if not swift_file.is_file():
            sys.exit(f"缺少生成的 Swift 绑定文件：{swift_file}")
        shutil.copy2(swift_file, generated / "SimpleLiveFFI.swift")
        shutil.copy2(swift_dir / "simple_live_ffiFFI.h", generated / "simple_live_ffiFFI.h")
        shutil.copy2(swift_dir / "simple_live_ffiFFI.modulemap", generated / "module.modulemap")
        write_build_info(generated, snapshot, version)

    print(f"iOS 原生绑定构建完成：{out_dir / 'SimpleLiveFFI.xcframework'} (core_api_version={version})")


if __name__ == "__main__":
    main()
