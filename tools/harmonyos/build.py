"""Orchestrate HarmonyOS native Rust build, license collection, and hvigorw HAP packaging."""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tomllib

ROOT = Path(__file__).resolve().parents[2]
APP_DIR = ROOT / "apps" / "harmonyos"
DIST_DIR = ROOT / "target" / "harmonyos" / "dist"


def find_hvigor():
    cmd = shutil.which("hvigorw") or shutil.which("hvigorw.bat")
    if cmd:
        return cmd
    sdk = os.environ.get("DEVECO_SDK_HOME")
    if sdk:
        candidate = Path(sdk).parent / "bin" / ("hvigorw.bat" if os.name == "nt" else "hvigorw")
        if candidate.is_file():
            return str(candidate)
    raise FileNotFoundError("未找到 hvigorw，请先配置 DEVECO_SDK_HOME 并将命令行工具 bin 加入 PATH")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("debug", "release"), default="debug")
    parser.add_argument("--abis", default="arm64-v8a,x86_64")
    parser.add_argument("--require-docs", action="store_true")
    parser.add_argument("--skip-rust", action="store_true")
    parser.add_argument("--version", help="发布版本号，可带预发布后缀")
    args = parser.parse_args()

    with (ROOT / "Cargo.toml").open("rb") as cargo:
        base = tomllib.load(cargo)["workspace"]["package"]["version"]
    version = args.version or base
    if not re.fullmatch(re.escape(base) + r"(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?", version):
        parser.error(f"发布版本必须与工作区版本 {base} 一致或仅增加预发布后缀")

    if not args.skip_rust:
        subprocess.run(
            [sys.executable, "-X", "utf8", str(ROOT / "tools" / "harmonyos" / "native.py"),
             "--mode", args.mode, "--abis", args.abis],
            cwd=ROOT,
            check=True,
        )
        notice_cmd = [
            sys.executable, "-X", "utf8", str(ROOT / "tools" / "harmonyos" / "notices.py"),
            "--abis", args.abis,
        ]
        if args.require_docs:
            notice_cmd.append("--require-docs")
        subprocess.run(notice_cmd, cwd=ROOT, check=True)

    hvigor = find_hvigor()
    build_cmd = [
        hvigor,
        "assembleHap",
        "--mode", "module",
        "-p", "product=default",
        "-p", f"buildMode={args.mode}",
        "--no-daemon",
    ]
    print(" ".join(build_cmd), flush=True)
    env = dict(os.environ, SIMPLE_LIVE_HARMONYOS_VERSION=version)
    subprocess.run(build_cmd, cwd=APP_DIR, env=env, check=True)

    out_dir = APP_DIR / "entry" / "build" / "default" / "outputs" / "default"
    chosen = out_dir / "entry-default-unsigned.hap"
    if not chosen.is_file():
        raise FileNotFoundError(f"未找到未签名 HAP：{chosen}")
    DIST_DIR.mkdir(parents=True, exist_ok=True)
    dest_name = f"simple_live-{version}-harmonyos-universal-{args.mode}.hap"
    dest = DIST_DIR / dest_name
    shutil.copy2(chosen, dest)
    print(f"已输出 HAP -> {dest.relative_to(ROOT)} ({dest.stat().st_size} bytes)", flush=True)


if __name__ == "__main__":
    main()
