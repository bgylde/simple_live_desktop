"""Offline Rust license & third-party notices collector for Simple Live iOS."""
import argparse
import json
from pathlib import Path
import shutil
import sys
import tempfile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
from package import notices

FORMAT = "simple-live-ios-notices-v1"
IOS_TARGETS = {
    "device": "aarch64-apple-ios",
    "sim-arm64": "aarch64-apple-ios-sim",
    "sim-x86_64": "x86_64-apple-ios",
}


def collect(out, targets, require_docs=False):
    rust, unresolved = notices.rust_notices(
        out / "rust",
        targets[0],
        "simple_live_ffi",
        extra_targets=targets[1:],
        require_docs=require_docs,
    )
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        shutil.copyfile(ROOT / name, out / name)
    notices.write(out / "review.json", dict(
        format=FORMAT,
        targets=targets,
        rust_count=rust,
        rust_unresolved=unresolved,
        before_distribution=[
            "核对最终 IPA / App Bundle、SimpleLiveFFI.xcframework 与生成绑定代码",
            "核对随包 LICENSE、THIRD_PARTY_NOTICES.md 及各依赖许可原文",
        ],
    ))
    print(f"iOS 许可清单：Rust {rust}，需补材料 {len(unresolved)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--targets", default="device", help="逗号分隔的目标：device,sim-arm64,sim-x86_64")
    parser.add_argument("--out", type=Path, default=ROOT / "target" / "ios" / "generated")
    parser.add_argument("--require-docs", action="store_true",
                        help="要求工具链已安装 rust-docs 标准库许可文档")
    args = parser.parse_args()

    keys = sorted(set(k.strip() for k in args.targets.split(",") if k.strip()))
    if not keys or any(k not in IOS_TARGETS for k in keys):
        parser.error("请指定逗号分隔的有效 iOS 目标")
    base = args.out.resolve()
    if ROOT / "target" not in base.parents:
        parser.error("仅允许向仓库 target 子目录生成资产")
    base.mkdir(parents=True, exist_ok=True)
    dest = base / "licenses"
    if dest.exists():
        marker = dest / "review.json"
        if (dest.resolve() != dest or not marker.is_file() or
                json.loads(marker.read_bytes()).get("format") != FORMAT):
            parser.error("拒绝覆盖非本工具生成的 licenses 目录")
    with tempfile.TemporaryDirectory(dir=base) as staging:
        out = Path(staging) / "licenses"
        collect(out, [IOS_TARGETS[k] for k in keys], require_docs=args.require_docs)
        if dest.exists():
            dest.rename(Path(staging) / "old")
        out.rename(dest)


if __name__ == "__main__":
    main()
