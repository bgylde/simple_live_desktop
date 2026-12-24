"""Offline Rust license & third-party notices collector for Simple Live HarmonyOS."""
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

FORMAT = "simple-live-harmonyos-notices-v1"
OHOS_TARGETS = {
    "arm64-v8a": "aarch64-unknown-linux-ohos",
    "x86_64": "x86_64-unknown-linux-ohos",
}
RAWFILE_LICENSES = ROOT / "apps" / "harmonyos" / "entry" / "src" / "main" / "resources" / "rawfile" / "licenses"


def collect(out, targets, require_docs=False):
    rust, unresolved = notices.rust_notices(
        out / "rust",
        targets[0],
        "simple_live_ohos",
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
            "核对最终 HAP、libsimple_live_ohos.so 与 libentry.so",
            "核对随包 LICENSE、THIRD_PARTY_NOTICES.md 及各依赖许可原文",
        ],
    ))
    print(f"HarmonyOS 许可清单：Rust {rust}，需补材料 {len(unresolved)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--abis", default="arm64-v8a,x86_64")
    parser.add_argument("--out", type=Path, default=ROOT / "target" / "harmonyos" / "generated")
    parser.add_argument("--require-docs", action="store_true")
    args = parser.parse_args()

    keys = sorted(set(k.strip() for k in args.abis.split(",") if k.strip()))
    if not keys or any(k not in OHOS_TARGETS for k in keys):
        parser.error("仅支持 arm64-v8a 和 x86_64")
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
        collect(out, [OHOS_TARGETS[k] for k in keys], require_docs=args.require_docs)
        if dest.exists():
            dest.rename(Path(staging) / "old")
        out.rename(dest)

    if RAWFILE_LICENSES.exists():
        shutil.rmtree(RAWFILE_LICENSES)
    shutil.copytree(dest, RAWFILE_LICENSES)
    print(f"已同步许可目录 -> {RAWFILE_LICENSES.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
