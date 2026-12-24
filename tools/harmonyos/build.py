"""Orchestrate HarmonyOS native Rust build, license collection, and hvigorw HAP packaging."""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys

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


def read_workspace_version():
    cargo = (ROOT / "Cargo.toml").read_text(encoding="utf-8")
    in_pkg = False
    for line in cargo.splitlines():
        s = line.strip()
        if s == "[workspace.package]":
            in_pkg = True
        elif s.startswith("[") and in_pkg:
            break
        elif in_pkg and s.startswith("version"):
            return s.split("=", 1)[1].strip().strip('"')
    return "1.1.0"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--mode", choices=("debug", "release"), default="debug")
    parser.add_argument("--abis", default="arm64-v8a,x86_64")
    parser.add_argument("--require-docs", action="store_true")
    parser.add_argument("--skip-rust", action="store_true")
    args = parser.parse_args()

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
    subprocess.run(build_cmd, cwd=APP_DIR, check=True)

    out_dir = APP_DIR / "entry" / "build" / "default" / "outputs" / "default"
    haps = sorted(out_dir.glob("*.hap"))
    if not haps:
        raise FileNotFoundError(f"未找到生成的 HAP 文件：{out_dir}")
    # 优先选择 unsigned 或 signed 对应的目标文件
    chosen = haps[0]
    for h in haps:
        if "unsigned" in h.name:
            chosen = h
            break
    version = read_workspace_version()
    DIST_DIR.mkdir(parents=True, exist_ok=True)
    dest_name = f"simple_live-{version}-harmonyos-universal-{args.mode}.hap"
    dest = DIST_DIR / dest_name
    shutil.copy2(chosen, dest)
    print(f"已输出 HAP -> {dest.relative_to(ROOT)} ({dest.stat().st_size} bytes)", flush=True)


if __name__ == "__main__":
    main()
