"""按原生编译目标离线收集 Rust 依赖许可，并在 Windows 和 Linux 核对 FFmpeg 动态库。"""
import argparse
import ctypes
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import tomllib


RUST = Path(__file__).resolve().parents[2]
PACKAGE = "simple_live_desktop"
SUPPLEMENTS = Path(__file__).resolve().with_name("notices")


def run(*args):
    return subprocess.check_output(args, cwd=RUST).decode("utf-8").strip()


def write(path, value):
    path.write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def upstream_blob(row, path):
    repo = row["repository"]
    segment = "-/blob" if repo.startswith("https://gitlab.redox-os.org/") else "blob"
    return f'{repo}/{segment}/{row["commit"]}/{path}'


def supplemental_texts(row, root, manifest):
    """仅对 Cargo 发布包遗漏的精确版本补充材料。打包期间离线校验，不回退到其他版本。"""
    item = next((p for p in manifest["packages"] if (p["name"], p["version"]) ==
                 (row["name"], row["version"])), None)
    if item is None:
        return {}
    original = (root / "Cargo.toml.orig").read_bytes()
    digest = hashlib.sha256(original).hexdigest()
    if (any(item[k] != row[k] for k in ("repository", "commit", "license"))
            or digest != item["manifest_sha256"]):
        raise ValueError(f'补充材料与 Cargo 来源不符 {row["name"]} {row["version"]}')
    row["manifest_sha256"] = digest
    row["supplements"] = {}
    texts = {}
    if "manifest_path" in item:
        # 对已与上游逐字节比对的声明，直接附发布包里的原始清单。声明不替代许可正文。
        vcs = json.loads((root / ".cargo_vcs_info.json").read_bytes())
        path = (Path(vcs.get("path_in_vcs", "")) / "Cargo.toml").as_posix()
        if path != item["manifest_path"] or row.get("crate_sha256") != item["crate_sha256"]:
            raise ValueError(f'锁定发布包或上游清单路径不符 {row["name"]} {row["version"]}')
        relative = "declaration/Cargo.toml.orig"
        texts[relative] = original
        row["supplements"][relative] = dict(url=upstream_blob(row, path), sha256=digest)
    for relative, expected in item["texts"].items():
        src = (SUPPLEMENTS / relative).resolve()
        if not src.is_relative_to(SUPPLEMENTS) or src.suffix != ".txt":
            raise ValueError(f"补充许可路径无效 {relative}")
        data = src.read_bytes()
        if not data.strip() or hashlib.sha256(data).hexdigest() != expected:
            raise ValueError(f"补充许可 SHA-256 不符 {relative}")
        if relative.startswith("upstream/"):
            url = upstream_blob(row, src.stem)
        elif relative.startswith("spdx/"):
            url = f'https://github.com/spdx/license-list-data/blob/{manifest["spdx_revision"]}/text/{src.name}'
        else:
            raise ValueError(f"未知许可来源 {relative}")
        row["supplements"][relative] = dict(url=url, sha256=expected)
        texts[relative] = data
    if row["name"].startswith(("accesskit", "pathfinder_")):
        # 补充许可文本未包含全部作者信息，另保留各源文件中的版权行。
        notices = {line for path in (root / "src").rglob("*.rs")
                   for line in path.read_text(encoding="utf-8").splitlines()
                   if line.startswith("// Copyright ")}
        if not notices:
            raise ValueError(f'未找到源码版权行 {row["name"]}')
        texts["src/copyright-extract.txt"] = ("\n".join(sorted(notices)) + "\n").encode()
    if "review" in item:
        row["review"] = item["review"]
    elif not any(path.startswith("upstream/") for path in texts):
        row["review"] = "未核实对应上游许可文件"
    return texts


def rust_packages(host, root_package):
    # 仅遍历原生目标的普通依赖。排除 tests、build.rs 工具和宿主机 proc-macro。
    # 保守纳入该图中的包，无法据此判定链接器最终剔除了哪些符号。
    info = json.loads(run("cargo", "metadata", "--offline", "--locked", "--format-version", "1",
                          "--filter-platform", host))
    tree = run("cargo", "tree", "--offline", "--locked", "-p", root_package, "--target", host,
               "--edges", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    active = set(re.findall(r"^([\w-]+) v(\S+)", tree, re.MULTILINE))
    packages = [p for p in info["packages"] if (p["name"], p["version"]) in active]
    if not active or len(packages) != len(active):
        raise ValueError("无法唯一对应 Cargo 运行依赖与 metadata")
    return [p for p in packages if p["id"] not in info["workspace_members"]]


def rust_notices(out, host, root_package=PACKAGE, *, extra_targets=(), require_docs=True):
    packages, targets = {}, {}
    for target in (host, *extra_targets):
        for package in rust_packages(target, root_package):
            packages[package["id"]] = package
            targets.setdefault(package["id"], []).append(target)
    unique = out / "texts"
    unique.mkdir(parents=True)
    manifest = json.loads((SUPPLEMENTS / "manifest.json").read_bytes())
    with (RUST / "Cargo.lock").open("rb") as lock:
        checksums = {(p["name"], p["version"], p["source"]): p["checksum"]
                     for p in tomllib.load(lock)["package"] if "checksum" in p}
    index, review = [], []
    for package in sorted(packages.values(), key=lambda p: (p["name"], p["version"])):
        name, version = package["name"], package["version"]
        root = Path(package["manifest_path"]).parent
        files = [p for p in root.iterdir() if p.is_file() and
                 re.match(r"^(licen[sc]e|copying|notice|copyright)(?:[._-].*)?$", p.name, re.I)]
        if package["license_file"]:
            files.append(root / package["license_file"])
        folder = root / "licenses"
        if folder.is_dir():
            files.extend(p for p in folder.rglob("*") if p.is_file())
        origin = root / ".cargo_vcs_info.json"
        commit = json.loads(origin.read_bytes()).get("git", {}).get("sha1") if origin.is_file() else None
        row = dict(name=name, version=version, license=package["license"],
                   crate=f"https://crates.io/crates/{name}/{version}",
                   repository=package["repository"], commit=commit, files={})
        if extra_targets:
            row["targets"] = targets[package["id"]]
        if checksum := checksums.get((name, version, package["source"])):
            row["crate_sha256"] = checksum
        texts = supplemental_texts(row, root, manifest)
        for src in sorted(set(files)):
            if not src.resolve().is_relative_to(root.resolve()):
                raise ValueError(f"许可文件超出 crate {name}")
            texts[src.relative_to(root).as_posix()] = src.read_bytes()
        for relative, text in sorted(texts.items()):
            if not text.strip():
                continue
            key = hashlib.sha256(text).hexdigest()
            dst = unique / f"{key}.txt"
            if not dst.exists():
                dst.write_bytes(text)
            row["files"][relative] = dst.relative_to(out).as_posix()
        if not row["files"] or not package["license"] or row.get("review"):
            review.append(row)
        index.append(row)
    write(out / "index.json", index)
    shutil.copyfile(RUST / "Cargo.lock", out / "Cargo.lock")
    doc = Path(run("rustc", "--print", "sysroot")) / "share/doc/rust"
    if (doc / "COPYRIGHT-library.html").is_file() and (doc / "licenses").is_dir():
        shutil.copyfile(doc / "COPYRIGHT-library.html", out / "COPYRIGHT-library.html")
        shutil.copytree(doc / "licenses", out / "licenses")
    elif require_docs:
        raise FileNotFoundError("请先执行 rustup component add rust-docs")
    else:
        review.append(dict(name="rust-docs", version=run("rustc", "--version"),
                           review="缺少标准库版权与许可文件，请先执行 rustup component add rust-docs"))
    write(out / "review.json", review)
    (out / "rustc.txt").write_text(run("rustc", "-vV") + "\n", encoding="utf-8")
    return len(index), [f'{p["name"]} {p["version"]}' for p in review]


def runtime(path):
    if path.suffix.lower() == ".dll":
        # 查找范围限于 DLL 所在目录和 Windows 系统库，不采用开发机 PATH。
        dll = ctypes.CDLL(str(path), winmode=0x100 | 0x800)
        name = path.stem.split("-")[0]
    else:
        # 便携包与 deb 的库均使用 $ORIGIN 路径加载同目录依赖。
        dll = ctypes.CDLL(str(path))
        name = path.name.split(".")[0].removeprefix("lib")
    version = getattr(dll, f"{name}_version")()
    record = dict(version=f"{version >> 16}.{version >> 8 & 255}.{version & 255}")
    for key in ("configuration", "license"):
        fn = getattr(dll, f"{name}_{key}")
        fn.restype = ctypes.c_char_p
        record[key] = fn().decode("utf-8")
    config = record["configuration"]
    if ("LGPL" not in record["license"] or "--enable-shared" not in config
            or "--enable-gpl" in config or "--enable-nonfree" in config):
        raise ValueError(f"不符合动态 LGPL 构建条件 {path.name}")
    return record


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    platform = parser.add_mutually_exclusive_group()
    platform.add_argument("--macos", action="store_true")
    platform.add_argument("--linux", action="store_true")
    args = parser.parse_args()
    stage = args.stage.resolve(strict=True)
    host = next(line.split(": ", 1)[1] for line in run("rustc", "-vV").splitlines()
                if line.startswith("host: "))
    expected = "x86_64-unknown-linux-gnu" if args.linux else "x86_64-pc-windows-msvc"
    if not (host.endswith("-apple-darwin") if args.macos else host == expected):
        raise ValueError(f"仅支持在打包目标系统上收集许可，当前目标为 {host}")
    notices = stage / "licenses"
    if not args.macos:
        glob = "lib/*.so.*" if args.linux else "*-*.dll"
        records = {p.name: runtime(p) for p in sorted(stage.glob(glob))}
        configurations = {r["configuration"] for r in records.values()}
        if len(records) != (5 if args.linux else 4) or len(configurations) != 1:
            raise ValueError("FFmpeg 库数量或编译选项不一致")
        if args.linux:
            config = configurations.pop()
            required = {"--enable-nvdec", "--enable-vaapi", "--enable-swscale"}
            if "--prefix=" in config or not required.issubset(config.split()):
                raise ValueError("请使用 tools/build-ffmpeg-linux.sh 重建 FFmpeg 开发包")
        write(notices / "ffmpeg" / ("so-runtime.json" if args.linux else "dll-runtime.json"), records)
    # 第三方声明通过相对路径引用本地 GPUI 补丁的来源、修改说明和原许可。
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md", "vendor/gpui_renderer_d3d11/NOTICE.txt",
                 "vendor/gpui_renderer_d3d11/LICENSE-APACHE"):
        source = RUST / name
        if not source.read_bytes().strip():
            raise ValueError(f"项目 {name} 为空")
        (stage / name).parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(source, stage / name)
    count, review = rust_notices(notices / "rust", host)
    write(notices / "review.json", dict(target=host, rust_runtime_candidates=count,
          rust_unresolved=review, scope="普通目标依赖，不含构建及过程宏工具。优化后是否实际保留符号需另查。"))
    print(f"runtime crates={count} review={len(review)}")


if __name__ == "__main__":
    main()
