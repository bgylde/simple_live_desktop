"""Build Simple Live HarmonyOS native Rust libraries and generate build provenance."""
import argparse
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess

ROOT = Path(__file__).resolve().parents[2]
APP_DIR = ROOT / "apps" / "harmonyos"
LIBS_DIR = APP_DIR / "entry" / "libs"
RAWFILE_DIR = APP_DIR / "entry" / "src" / "main" / "resources" / "rawfile"
BUILD_INFO = "simple-live-build.json"
GIT_SHA = re.compile(rb"[0-9a-f]{40}\Z")

OHOS_TARGETS = {
    "arm64-v8a": "aarch64-unknown-linux-ohos",
    "x86_64": "x86_64-unknown-linux-ohos",
}


def checkout_git(root=ROOT):
    def git(*args):
        res = subprocess.run(
            ["git", *args],
            cwd=root,
            capture_output=True,
            check=False,
        )
        return res.stdout if res.returncode == 0 else None

    raw_sha = git("rev-parse", "HEAD")
    sha = raw_sha.strip() if raw_sha else None
    if not sha or not GIT_SHA.fullmatch(sha):
        return {"git_sha": None, "git_dirty": None}
    status = git("status", "--porcelain", "--untracked-files=no")
    return {
        "git_sha": sha.decode("ascii"),
        "git_dirty": bool(status and status.strip()),
    }


def core_api_version(root=ROOT):
    text = (root / "crates" / "simple_live_ffi" / "src" / "lib.rs").read_text(encoding="utf-8")
    m = re.search(r"pub fn core_api_version\(\)\s*->\s*u32\s*\{\s*([0-9]+)\s*\}", text)
    if not m:
        raise ValueError("无法读取 simple_live_ffi::core_api_version()")
    return int(m.group(1))


def write_build_info(out_dir=RAWFILE_DIR, root=ROOT):
    out_dir.mkdir(parents=True, exist_ok=True)
    lock_sha = hashlib.sha256((root / "Cargo.lock").read_bytes()).hexdigest()
    record = {
        "schema": 1,
        **checkout_git(root),
        "core_api_version": core_api_version(root),
        "cargo_lock_sha256": lock_sha,
    }
    (out_dir / BUILD_INFO).write_text(
        json.dumps(record, indent=2, sort_keys=True) + "\n",
        encoding="utf-8",
    )
    return record


def build_native(abis, mode):
    profile = "release" if mode == "release" else "dev"
    profile_dir = "release" if mode == "release" else "debug"
    for abi in abis:
        triple = OHOS_TARGETS[abi]
        cmd = [
            "cargo", "build", "--locked",
            "-p", "simple_live_ohos",
            "--target", triple,
        ]
        if profile == "release":
            cmd.append("--release")
        print(" ".join(cmd), flush=True)
        subprocess.run(cmd, cwd=ROOT, check=True)
        src = ROOT / "target" / triple / profile_dir / "libsimple_live_ohos.so"
        if not src.is_file():
            raise FileNotFoundError(f"未找到编译产物：{src}")
        dst_dir = LIBS_DIR / abi
        dst_dir.mkdir(parents=True, exist_ok=True)
        shutil.copy2(src, dst_dir / "libsimple_live_ohos.so")
        print(f"已复制 {src.name} -> {dst_dir.relative_to(ROOT)}", flush=True)
    info = write_build_info()
    print(f"已生成 {BUILD_INFO}: core_api_version={info['core_api_version']}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("debug", "release"), default="debug")
    parser.add_argument("--abis", default="arm64-v8a,x86_64")
    args = parser.parse_args()
    abis = [a.strip() for a in args.abis.split(",") if a.strip()]
    if not abis or any(a not in OHOS_TARGETS for a in abis):
        parser.error("仅支持 arm64-v8a 和 x86_64")
    build_native(abis, args.mode)


if __name__ == "__main__":
    main()
