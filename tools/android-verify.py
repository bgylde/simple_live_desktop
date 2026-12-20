"""离线核对 Android 本地 APK 的入口、签名、对齐、原生库、随包许可与调试样本。"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import runpy
import shutil
import struct
import subprocess
import sys
import tomllib
from zipfile import BadZipFile, ZipFile

ROOT = Path(__file__).resolve().parents[1]
NATIVE = runpy.run_path(str(ROOT / "tools/android-native.py"))
ABIS = NATIVE["ABIS"]
checkout_git = NATIVE["checkout_git"]
BUILD_INFO = NATIVE["BUILD_INFO"]
# ELFCLASS 和 e_machine。构建目标的 Rust triple 仍由 android-native.py 提供。
ELF_ARCH = {"x86": (1, 3), "armeabi-v7a": (1, 40), "x86_64": (2, 62), "arm64-v8a": (2, 183)}
HEVC_ASSETS = {f"assets/demo-{name}": name for name in ("hevc.flv", "hevc-legacy.flv")}
APK_LOCK = "assets/licenses/rust/Cargo.lock"
APK_VCS = "META-INF/version-control-info.textproto"
GIT_SHA = NATIVE["GIT_SHA"]


def require(condition, message):
    if not condition:
        raise ValueError(message)


def embedded_build_info(archive, lock_digest):
    def unique(fields):
        require(len(dict(fields)) == len(fields), "构建信息字段重复")
        return dict(fields)

    require(archive.getinfo(BUILD_INFO).file_size <= 1024, "构建信息过大")
    record = json.loads(archive.read(BUILD_INFO).decode("utf-8"), object_pairs_hook=unique)
    fields = {"schema", "git_sha", "git_dirty", "core_api_version", "cargo_lock_sha256"}
    require(isinstance(record, dict) and record.keys() == fields, "构建信息字段不匹配")
    require(type(record["schema"]) is int and record["schema"] == 1, "构建信息格式版本无效")
    api = record["core_api_version"]
    require(type(api) is int and 1 <= api <= 0xffffffff, "Core 接口版本无效")
    sha, dirty = record["git_sha"], record["git_dirty"]
    require((sha is None and dirty is None) or
            (isinstance(sha, str) and re.fullmatch(GIT_SHA, sha.encode()) and isinstance(dirty, bool)),
            "构建信息 Git 版本或工作树状态无效")
    require(record["cargo_lock_sha256"] == lock_digest, "构建信息与随包 Cargo.lock 摘要不一致")
    return record


def provenance(archive, root):
    # 仅接受 AGP 明确给出的单个项目仓库。错误标记、缺失和歧义均保留未知。
    stamp = archive.read(APK_VCS) if APK_VCS in archive.namelist() else b""
    repo = re.fullmatch(
        rb'\s*repositories\s*\{\s*system:\s*GIT\s+local_root_path:\s*"\$PROJECT_DIR"\s+revision:\s*"(' +
        GIT_SHA + rb')"(?:\s+worktree_status:\s*WORKTREE_STATUS_(CLEAN|DIRTY))?\s*\}\s*', stamp)
    lock = archive.read(APK_LOCK)
    packages = tomllib.loads(lock.decode("utf-8"))["package"]

    def locked_version(name):
        versions = {p["version"] for p in packages if p["name"] == name}
        return versions.pop() if len(versions) == 1 else None

    # 旧包可能只有 AGP 写入的版本。禁止用当前工作树或依赖版本补齐未知字段。
    apk = dict(git_sha=repo[1].decode("ascii") if repo else None,
               git_dirty=repo[2] == b"DIRTY" if repo and repo[2] else None,
               core_api_version=None, simple_live_ffi_version=locked_version("simple_live_ffi"),
               uniffi_version=locked_version("uniffi"), cargo_lock_sha256=hashlib.sha256(lock).hexdigest())
    if BUILD_INFO in archive.namelist():
        record = embedded_build_info(archive, apk["cargo_lock_sha256"])
        if repo and record["git_sha"] is not None:
            require(apk["git_sha"] == record["git_sha"] and
                    (apk["git_dirty"] is None or apk["git_dirty"] == record["git_dirty"]),
                    "构建信息与 AGP 记录的版本不一致")
        apk.update(record)
    local = (root / "Cargo.lock").read_bytes()
    return dict(apk=apk, verification=dict(**checkout_git(root), cargo_lock_matches_apk=local == lock,
                                           cargo_lock_sha256=hashlib.sha256(local).hexdigest()))


def require_build_info(source):
    apk, local = source["apk"], source["verification"]
    require(apk["core_api_version"] is not None, "缺少随包构建信息")
    require(apk["git_sha"] is not None and apk["git_sha"] == local["git_sha"], "缺少匹配的构建提交")
    require(local["cargo_lock_matches_apk"], "随包 Cargo.lock 与核对工作区不一致")


def check_badging(text, app, debug, abis):
    """按固定版本 aapt2 的输出核对最终合并的清单，含 Release 压缩后的资源。"""
    rows = {}
    for line in text.splitlines():
        key, _, value = line.strip().partition(":")
        rows.setdefault(key, []).append(value.strip())

    def one(key):
        require(len(rows.get(key, ())) == 1, f"清单中缺少或重复 {key}")
        return rows[key][0]

    def fields(key):
        return dict(re.findall(r"(\w+)='([^']*)'", one(key)))

    def features(key):
        return {m[1] for row in rows.get(key, ()) if (m := re.match(r"name='([^']+)'", row))}

    tv = app == "app-tv"
    package = ("com.simple_live.tv" if tv else "com.simple_live.app") + (".debug" if debug else "")
    identity = fields("package")
    require(identity.get("name") == package, f"应用标识与构建目标不符，应为 {package}")
    require(("application-debuggable" in rows) == debug, "可调试标记与构建类型不符")
    code, version = identity.get("versionCode", ""), identity.get("versionName", "")
    require(re.fullmatch(r"[1-9][0-9]*", code) and version.strip(), "版本号或版本名无效")
    min_sdk = 23 if tv else 24
    require(one("minSdkVersion") == f"'{min_sdk}'" and one("targetSdkVersion") == "'36'", "SDK 版本与工程不符")
    application = fields("application")
    require(application.get("label") == "Simple Live" and application.get("icon"), "应用名称或图标异常")
    activity = "org.simplelive.tv.MainActivity" if tv else "org.simplelive.mobile.MainActivity"
    require(fields("launchable-activity").get("name") == activity, "普通桌面入口与目标应用不符")
    required = features("uses-feature")
    leanback = "android.software.leanback"
    if tv:
        require(fields("leanback-launchable-activity").get("name") == activity, "电视入口与普通入口须指向同一主界面")
        require(application.get("banner"), "缺少电视桌面横幅")
        optional = features("uses-feature-not-required")
        touch = "android.hardware.touchscreen"
        require(leanback in optional and leanback not in required, "电视包必须兼容未声明 Leanback 的盒子")
        require(touch in optional and touch not in required, "电视包必须支持无触摸屏设备")
    else:
        require("leanback-launchable-activity" not in rows, "手机包不能注册电视桌面入口")
        require(leanback not in required, "手机包不能强制要求 Leanback")
    architectures = re.findall(r"'([^']+)'", one("native-code"))
    require(sorted(architectures) == sorted(abis), "aapt2 识别到的 ABI 与目标不符")
    return dict(package=package, version_code=int(code), version_name=version, debuggable=debug,
                min_sdk=min_sdk, target_sdk=36, activity=activity)


def run_build_tools(sdk, apk, debug):
    build = sdk / "build-tools/36.0.0"
    windows = os.name == "nt"
    align = build / ("zipalign.exe" if windows else "zipalign")
    subprocess.run([str(align), "-c", "-P", "16", "4", str(apk)], check=True,
                   stdout=subprocess.DEVNULL)
    if debug or not apk.name.endswith("-unsigned.apk"):
        signer = build / ("apksigner.bat" if windows else "apksigner")
        env = os.environ.copy()
        if windows and not env.get("JAVA_HOME") and not shutil.which("java") and os.getenv("ProgramFiles"):
            jbr = Path(os.environ["ProgramFiles"]) / "Android/Android Studio/jbr"
            if (jbr / "bin/java.exe").is_file():
                env["JAVA_HOME"] = str(jbr)
        subprocess.run([str(signer), "verify", str(apk)], check=True, env=env, capture_output=True)
    aapt = build / ("aapt2.exe" if windows else "aapt2")
    return subprocess.run([str(aapt), "dump", "badging", str(apk)], check=True,
                          capture_output=True).stdout.decode("utf-8")


def check_elf(stream, abi, size, name):
    header = stream.read(64)
    require(len(header) == 64 and header[:4] == b"\x7fELF" and header[5:7] == b"\x01\x01",
            f"无效的小端 ELF 文件 {name}")
    kind, machine = struct.unpack_from("<HH", header, 16)
    require(kind == 3 and (header[4], machine) == ELF_ARCH[abi], f"ELF 架构与目录不符 {name}")
    if header[4] != 2:
        return None
    offset = struct.unpack_from("<Q", header, 32)[0]
    entry_size, count = struct.unpack_from("<HH", header, 54)
    require(entry_size == 56 and 0 < count < 0xffff and 64 <= offset <= size - entry_size * count,
            f"无效的 ELF64 程序头表 {name}")
    stream.seek(offset)
    alignments = []
    for _ in range(count):
        segment, _, file_offset, vaddr, _, file_size, mem_size, align = struct.unpack(
            "<IIQQQQQQ", stream.read(entry_size))
        if segment != 1:  # PT_LOAD
            continue
        require(file_size <= mem_size and file_offset + file_size <= size,
                f"超出文件范围的 PT_LOAD {name}")
        require(align >= 16 * 1024 and align & (align - 1) == 0 and file_offset % align == vaddr % align,
                f"PT_LOAD 未满足 16 KiB 对齐 {name} p_align={align}")
        alignments.append(align)
    require(alignments, f"缺少 PT_LOAD {name}")
    return alignments


def check_native(archive, app, abis):
    libraries = {"libsimple_live_ffi.so", "libjnidispatch.so"}
    if app == "app-mobile":
        libraries.add("libandroidx.graphics.path.so")
    expected = {f"lib/{abi}/{lib}" for abi in abis for lib in libraries}
    actual = {n for n in archive.namelist() if n.startswith("lib/") and n.endswith(".so")}
    require(expected == actual,
            f"原生库与目标不符，缺少 {sorted(expected - actual)}，额外 {sorted(actual - expected)}")
    result = {}
    for name in sorted(actual):
        _, abi, library = name.split("/")
        info = archive.getinfo(name)
        with archive.open(info) as stream:
            alignments = check_elf(stream, abi, info.file_size, name)
        result.setdefault(abi, {})[library] = dict(bytes=info.file_size, pt_load_alignments=alignments)
    return result


def check_bridge(archive, bridge, abis):
    """单架构应用可与包含更多 ABI 的测试包核对。只比较应用实际携带的 ABI。"""
    for package in (archive, bridge):
        names = package.namelist()
        require(len(names) == len(set(names)), "比对的 APK 包含重名条目")
        require(BUILD_INFO in names and package.getinfo(BUILD_INFO).file_size <= 1024, "缺少有效的构建记录")
    require(archive.read(BUILD_INFO) == bridge.read(BUILD_INFO), "应用与桥接测试包构建记录不一致")
    hashes = {}
    for abi in abis:
        name = f"lib/{abi}/libsimple_live_ffi.so"
        require(name in bridge.namelist(), f"桥接测试包缺少 {abi} 的 Rust 库")
        require(archive.getinfo(name).file_size == bridge.getinfo(name).file_size, f"{abi} 的 Rust 库大小不匹配")
        with archive.open(name) as app_lib, bridge.open(name) as test_lib:
            digest = hashlib.file_digest(app_lib, "sha256").hexdigest()
            require(digest == hashlib.file_digest(test_lib, "sha256").hexdigest(),
                    f"{abi} 的 Rust 库与桥接测试包不一致")
            hashes[abi] = digest
    return hashes


def check_licenses(archive, generated, abis):
    prefix = "assets/licenses/"
    expected = {prefix + f.relative_to(generated).as_posix(): f
                for f in generated.rglob("*") if f.is_file()}
    items = [i for i in archive.infolist() if i.filename.startswith(prefix) and not i.is_dir()]
    require(expected and expected.keys() == {i.filename for i in items}, "APK 与生成目录的许可文件清单不同")
    for item in items:
        path = expected[item.filename]
        require(item.file_size == path.stat().st_size and archive.read(item) == path.read_bytes(),
                f"许可文件内容不符 {item.filename}")
    for name in ("LICENSE", "THIRD_PARTY_NOTICES.md"):
        require(archive.read(prefix + name) == (ROOT / name).read_bytes(), f"项目声明已更新，请重新构建 {name}")
    review = json.loads(archive.read(prefix + "review.json"))
    require(sorted(review["targets"]) == sorted(ABIS[abi][0] for abi in abis), "许可清单与目标 ABI 不符")
    for family in ("rust", "gradle"):
        directory = prefix + family + "/"
        require(review[family + "_unresolved"] == [] and json.loads(archive.read(directory + "review.json")) == [],
                f"{family} 存在待补的依赖许可材料")
        index = json.loads(archive.read(directory + "index.json"))
        require(len(index) == review[family + "_count"] > 0, f"{family} 许可清单计数不符")
        for row in index:
            require(row.get("license") and row.get("files"), f"{family} 依赖缺少许可声明或正文")
            for path in row["files"].values():
                require(directory + path in expected, f"{family} 索引指向缺失的正文 {path}")
    return dict(files=len(items), compressed_bytes=sum(i.compress_size for i in items),
                uncompressed_bytes=sum(i.file_size for i in items), rust=review["rust_count"],
                gradle=review["gradle_count"], before_distribution=review["before_distribution"])


def check_hevc_samples(archive):
    matrix = ROOT / "target/android-matrix/720p-hevc"
    rebuild = "请运行 python tools/android-media-matrix.py --profiles 720p --hevc 重新生成"
    sums = matrix / "SHA256SUMS"
    require(sums.is_file(), f"缺少 720p-hevc 校验清单，{rebuild}")
    rows = [line.partition("  ") for line in sums.read_text(encoding="ascii").splitlines()]
    result = {}
    for asset, name in HEVC_ASSETS.items():
        path = matrix / name
        require(path.is_file(), f"720p-hevc 缺少 {name}，{rebuild}")
        size = path.stat().st_size
        require(0 < size <= 16 * 1024 * 1024, f"样本大小不合法 {name}，{rebuild}")
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        require([h for h, _, file in rows if file == name] == [digest],
                f"720p-hevc 清单与 {name} 的 SHA-256 不符或条目不唯一，{rebuild}")
        info = archive.getinfo(asset)
        require(info.file_size == size, f"APK 与本地样本大小不同，请重新构建 {asset}")
        with archive.open(info) as stream:
            require(hashlib.file_digest(stream, "sha256").hexdigest() == digest,
                    f"APK 与本地样本 SHA-256 不同，请重新构建 {asset}")
        result[asset] = dict(bytes=size, sha256=digest)
    return result


def check_samples(archive, debug, tv_hevc_demo):
    # 普通调试包由 android-fixtures.py 生成一个 FLV 与 24 秒、每段 2 秒的 HLS。
    expected = set()
    if debug:
        expected.update(("assets/demo.flv", "assets/demo.m3u8"))
        expected.update(f"assets/demo{i:02}.ts" for i in range(12))
    if tv_hevc_demo:
        expected.update(HEVC_ASSETS)
    # 同时拦截未经重命名的原始矩阵和子目录内的媒体。
    actual = {name for name in archive.namelist()
              if name.lower().startswith("assets/demo") or
              name.lower().endswith((".flv", ".m3u8", ".ts", ".mp4", ".m4s"))}
    require(debug or not actual, f"release 包中存在调试样本 {sorted(actual)}")
    require(expected == actual, f"APK 样本与所选模式不符，缺少 {sorted(expected - actual)}，"
            f"额外 {sorted(actual - expected)}。仅 -PtvHevcDemo=true 的 TV 调试包应加 --tv-hevc-demo")
    report = check_hevc_samples(archive) if tv_hevc_demo else {}
    return sum(archive.getinfo(name).compress_size for name in actual), report


def verify(app, variant, abis, sdk, separate_abi_output=False, tv_hevc_demo=False, bridge_apk=None):
    require(not tv_hevc_demo or (app == "app-tv" and variant == "debug"),
            "--tv-hevc-demo 仅用于 app-tv 的 debug 包")
    base = ROOT / "target/android"
    if separate_abi_output:
        require(len(abis) == 1 and abis[0] in ABIS, "分目录校验时请指定单个有效 ABI")
        base = base / "abi" / abis[0] / app
    else:
        base = base / "build" / app
    apks = list((base / "outputs/apk" / variant).glob("*.apk"))
    require(len(apks) == 1, f"{app} {variant} 应有一个 APK，找到 {len(apks)} 个")
    apk = apks[0]
    debug = variant == "debug"
    manifest = check_badging(run_build_tools(sdk, apk, debug), app, debug, abis)
    with ZipFile(apk) as archive:
        require(len(archive.namelist()) == len(set(archive.namelist())), "APK 包含重名 ZIP 条目")
        require(archive.testzip() is None, "APK 条目 CRC 校验失败")
        native = check_native(archive, app, abis)
        licenses = check_licenses(archive, base / "generated/notices" / variant / "licenses", abis)
        demo_size, hevc_samples = check_samples(archive, debug, tv_hevc_demo)
        source = provenance(archive, ROOT)
        if bridge_apk is not None:
            require(not apk.samefile(bridge_apk), "请使用独立的桥接测试包")
            with ZipFile(bridge_apk) as bridge:
                hashes = check_bridge(archive, bridge, abis)
            with bridge_apk.open("rb") as stream:
                source["bridge_test"] = dict(apk_sha256=hashlib.file_digest(stream, "sha256").hexdigest(),
                                             rust_sha256=hashes)
    with apk.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    return dict(apk=apk.relative_to(ROOT).as_posix(), bytes=apk.stat().st_size, sha256=digest,
                zipalign_16k=True, signature_verified=True if debug else None, provenance=source, manifest=manifest,
                native=native, licenses=licenses, demo_compressed_bytes=demo_size, hevc_samples=hevc_samples)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--app", choices=("app-tv", "app-mobile"), required=True)
    parser.add_argument("--variant", choices=("debug", "release"), default="debug")
    parser.add_argument("--require-build-info", action="store_true",
                        help="要求随包构建信息完整，且 Git 提交和锁文件与当前工作区相符")
    parser.add_argument("--bridge-apk", type=Path, help="与指定的 core-bridge 仪器测试包核对构建记录及各 ABI 的 Rust 库")
    parser.add_argument("--abis", default=",".join(ABIS), help="与构建使用相同的逗号分隔 ABI，默认全部")
    parser.add_argument("--separate-abi-output", action="store_true", help="校验 -PseparateAbiOutput=true 的单架构包")
    parser.add_argument("--tv-hevc-demo", action="store_true",
                        help="校验 -PtvHevcDemo=true 的 TV 调试包，两份 HEVC 样本须与本地矩阵一致")
    parser.add_argument("--sdk", type=Path, default=os.getenv("ANDROID_HOME") or os.getenv("ANDROID_SDK_ROOT"))
    args = parser.parse_args()
    abis = [abi.strip() for abi in args.abis.split(",")]
    if len(set(abis)) != len(abis) or not all(abi in ABIS for abi in abis):
        parser.error("请指定不重复的有效 Android ABI")
    if not args.sdk:
        parser.error("请设置 ANDROID_HOME 或传入 --sdk")
    try:
        report = verify(args.app, args.variant, abis, args.sdk, args.separate_abi_output, args.tv_hevc_demo,
                        args.bridge_apk)
        if args.require_build_info:
            require_build_info(report["provenance"])
    except subprocess.CalledProcessError as error:
        if error.stderr:
            print(error.stderr.decode(errors="replace").strip(), file=sys.stderr)
        sys.exit(f"{Path(error.cmd[0]).name} 校验失败，退出码 {error.returncode}")
    except (BadZipFile, OSError, KeyError, TypeError, ValueError, struct.error) as error:
        sys.exit(f"APK 校验失败，{error}")
    print(json.dumps(report, indent=2, ensure_ascii=False))


if __name__ == "__main__":
    main()
