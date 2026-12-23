"""按 Android 变体实际使用的 Gradle 制品和 Rust ABI 离线收集第三方声明。"""
import argparse
import hashlib
from io import BytesIO
import json
from pathlib import Path
import re
import runpy
import shutil
import sys
import tempfile
from zipfile import ZipFile

sys.dont_write_bytecode = True
ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools"))
from package import notices

SOURCES = notices.SUPPLEMENTS
ABIS = runpy.run_path(str(Path(__file__).with_name("native.py")))["ABIS"]
FORMAT = "simple-live-android-notices-v1"
NOTICE = re.compile(r"(?:licen[cs]e|copyright|copying|notice)s?(?:[._-].*)?", re.I)


def artifacts(tsv):
    seen = set()
    for line in sorted(set(tsv.read_text(encoding="utf-8-sig").splitlines())):
        group, module, version, path = line.split("\t")
        if not all(re.fullmatch(r"[\w.+-]+", s) for s in (group, module, version)):
            raise ValueError("Gradle 坐标无效")
        key = f"{group}:{module}:{version}"
        artifact = Path(path)
        if key in seen or artifact.suffix not in (".aar", ".jar"):
            raise ValueError(f"不是唯一的 AAR 或 JAR {key}")
        seen.add(key)
        yield key, artifact
    if not seen:
        raise ValueError("未提供 Gradle 运行制品")


def pom_url(key):
    group, module, version = key.split(":")
    base = ("https://dl.google.com/dl/android/maven2" if group.startswith("androidx.") or group == "com.android.tools"
            else "https://repo.maven.apache.org/maven2")
    return f"{base}/{group.replace('.', '/')}/{module}/{version}/{module}-{version}.pom"


def embedded(archive, prefix=""):
    # 只读文本和 AAR 的内层 JAR。条目名仅用作 JSON 索引，不作为写入路径。
    for item in archive.infolist():
        name = item.filename
        if item.is_dir():
            continue
        if NOTICE.fullmatch(name.rsplit("/", 1)[-1]) and not name.endswith(".class"):
            if item.file_size > 4 << 20:
                raise ValueError("内嵌许可文件过大")
            yield prefix + name, archive.read(item)
        elif not prefix and (name == "classes.jar" or
                             name.startswith("libs/") and name.endswith(".jar")):
            if item.file_size > 64 << 20:
                raise ValueError("AAR 内嵌 JAR 过大")
            with ZipFile(BytesIO(archive.read(item))) as jar:
                yield from embedded(jar, name + "!/")


def store(out, row, name, data):
    if not data.strip():
        return
    dst = out / "texts" / (hashlib.sha256(data).hexdigest() + ".txt")
    if not dst.exists():
        dst.write_bytes(data)
    row["files"][name] = dst.relative_to(out).as_posix()


def supplement(out, row, name, digest, url):
    data = (SOURCES / name).read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        raise ValueError(f"补充许可 SHA-256 不符 {name}")
    store(out, row, name, data)
    row.setdefault("supplements", {})[name] = dict(url=url, sha256=digest)


def gradle_notices(out, tsv):
    (out / "texts").mkdir(parents=True)
    verified = json.loads((SOURCES / "android.json").read_bytes())
    manifest = json.loads((SOURCES / "manifest.json").read_bytes())
    revision = manifest["spdx_revision"]
    index, review = [], []
    for key, artifact in artifacts(tsv):
        with artifact.open("rb") as src:
            digest = hashlib.file_digest(src, "sha256").hexdigest()
        row = dict(coordinate=key, type=artifact.suffix[1:], artifact_sha256=digest, files={})
        with ZipFile(artifact) as archive:
            for name, data in embedded(archive):
                store(out, row, name, data)
        if key not in verified:
            row["review"] = "未核对该版本的 POM 及许可"
            review.append(row)
        else:
            metadata = verified[key]
            if digest != metadata["artifact_sha256"]:
                raise ValueError(f"Gradle 制品 SHA-256 不符 {key}")
            row.update(metadata, pom=pom_url(key))
            if "parent" in metadata:
                row["parent_pom"] = pom_url(metadata["parent"])
            if key == "com.android.tools:desugar_jdk_libs:2.1.5":
                row["selected"] = row["license"]
                supplement(out, row, "upstream/desugar_jdk_libs/LICENSE.txt",
                           "4b9abebc4338048a7c2dc184e9f800deb349366bdf28eb23c2677a77b4c87726",
                           "https://github.com/google/desugar_jdk_libs/blob/"
                           "c0b0a58312c63aff93e14073250919f48d34bff4/LICENSE")
            elif row["license"] in ("Apache-2.0", "LGPL-2.1-or-later OR Apache-2.0"):
                row["selected"] = "Apache-2.0"
                supplement(out, row, "spdx/Apache-2.0.txt",
                           "074e6e32c86a4c0ef8b3ed25b721ca23aca83df277cd88106ef7177c354615ff",
                           f"https://github.com/spdx/license-list-data/blob/{revision}/text/Apache-2.0.txt")
            else:
                raise ValueError(f"需补充许可正文 {key}")
            if key == "net.java.dev.jna:jna:5.17.0":
                origin = "https://github.com/java-native-access/jna/blob/5.17.0/"
                supplement(out, row, "upstream/jna/LICENSE.txt",
                           "07c938b23950ab7d47a24ef35f9f5da3a05ae164278dc959ad6994135ed59ff1",
                           origin + "LICENSE")
                supplement(out, row, "upstream/jna/libffi/LICENSE.txt",
                           "2c9c2acb9743e6b007b91350475308aee44691d96aa20eacef8e199988c8c388",
                           origin + "native/libffi/LICENSE")
            if "okhttp3/internal/publicsuffix/NOTICE" in row["files"]:
                row["public_suffix_list"] = "MPL-2.0"
                supplement(out, row, "upstream/uniffi-rs/LICENSE.txt",
                           "1f256ecad192880510e84ad60474eab7589218784b9a50bc7ceee34c2b91f1d5",
                           "https://github.com/mozilla/uniffi-rs/blob/"
                           "47cb43774d7d4dc2fb13225fb95fb1eb24efa893/LICENSE")
        index.append(row)
    notices.write(out / "index.json", index)
    notices.write(out / "review.json", review)
    return len(index), [r["coordinate"] for r in review]


def collect(out, tsv, targets):
    gradle, pending = gradle_notices(out / "gradle", tsv)
    rust, unresolved = notices.rust_notices(out / "rust", targets[0], "simple_live_ffi",
                                            extra_targets=targets[1:], require_docs=False)
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        shutil.copyfile(ROOT / name, out / name)
    notices.write(out / "review.json", dict(
        format=FORMAT, targets=targets, gradle_count=gradle, gradle_unresolved=pending,
        rust_count=rust, rust_unresolved=unresolved,
        before_distribution=[
            "核对最终 APK、各 ABI 的原生组件、生成代码和随附版权声明",
            "核对对应源码及获取方式，含 UniFFI、OkHttp 的 Public Suffix List 和 JNA 的 libffi",
        ]))
    print(f"Android 许可清单：Rust {rust}，Gradle {gradle}，需补材料 {len(pending) + len(unresolved)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--artifacts", required=True, type=Path)
    parser.add_argument("--abis", required=True)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    abis = sorted(set(args.abis.split(",")))
    if not all(abi in ABIS for abi in abis):
        parser.error("请指定逗号分隔的 Android ABI")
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
        collect(out, args.artifacts, [ABIS[abi][0] for abi in abis])
        if dest.exists():
            dest.rename(Path(staging) / "old")
        out.rename(dest)


if __name__ == "__main__":
    main()
