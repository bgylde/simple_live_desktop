"""Build the iOS slices selected by Xcode, or check the shared contract on this host."""
import argparse
from hashlib import sha256
import json
import os
from pathlib import Path
import plistlib
import re
import shutil
import subprocess
import sys
import xml.etree.ElementTree as ET


ROOT = Path(__file__).resolve().parents[1]
PROJECT = ROOT / "apps/apple/SimpleLive.xcodeproj"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target")).resolve()
HOST = TARGET / "debug"
BINDGEN = HOST / ("simple-live-bindgen.exe" if os.name == "nt" else "simple-live-bindgen")
LIBRARY = "libsimple_live_ffi.a"
DEMO = ROOT / "target/android/demo/demo.flv"
GENERATED = ("simple_live_ffi.swift", "simple_live_ffiFFI.h", "simple_live_ffiFFI.modulemap")
TRIPLES = {
    ("iphoneos", "arm64"): "aarch64-apple-ios",
    ("iphonesimulator", "arm64"): "aarch64-apple-ios-sim",
    ("iphonesimulator", "x86_64"): "x86_64-apple-ios",
}


def run(*args, env=None):
    subprocess.run(args, cwd=ROOT, env=env, check=True)


def host_env():
    env = os.environ.copy()
    # Xcode's iPhone SDK must not leak into the macOS build of bindgen or build scripts.
    for key in ("SDKROOT", "IPHONEOS_DEPLOYMENT_TARGET", "CC", "CXX", "LD", "AR",
                "CFLAGS", "CXXFLAGS", "LDFLAGS", "CARGO_BUILD_TARGET"):
        env.pop(key, None)
    return env


def generate(library, dest, language="swift"):
    run(BINDGEN, "generate", "--library", library, "--language", language, "--no-format",
        "--metadata-no-deps", "--out-dir", dest, env=host_env())


def slices(platform, archs, config):
    if config not in ("Debug", "Release") or not archs:
        raise ValueError("需要 Xcode 构建配置和架构")
    for arch in dict.fromkeys(archs):
        triple = TRIPLES.get((platform, arch))
        if not triple:
            raise ValueError(f"不支持的目标 {platform}/{arch}")
        yield triple, TARGET / triple / config.lower() / LIBRARY


def stage_demo(out, config):
    # Only the short, locally generated reference input belongs in the debug app.
    folder = out / "DemoMedia"
    folder.mkdir(parents=True, exist_ok=True)
    dest = folder / "demo.flv"
    if folder.is_symlink() or dest.is_symlink() or any(f != dest for f in folder.iterdir()):
        raise ValueError("DemoMedia 输出目录含有意外文件，请使用干净的构建目录")
    if config != "Debug" or not DEMO.exists():
        dest.unlink(missing_ok=True)
        return None
    if not DEMO.is_file() or DEMO.is_symlink() or not 0 < DEMO.stat().st_size <= 8 * 1024 * 1024:
        raise ValueError("FLV 样例路径或大小异常")
    checksum = DEMO.parents[1] / "demo.sha256"
    data = DEMO.read_bytes()
    if f"{sha256(data).hexdigest()}  demo.flv" not in checksum.read_text(encoding="ascii").splitlines():
        raise ValueError("FLV 样例校验失败，请重新运行 tools/android-fixtures.py")
    if not dest.exists() or dest.read_bytes() != data:
        dest.write_bytes(data)
    return dest


def build():
    if sys.platform != "darwin":
        raise SystemExit("iOS 构建需要 macOS 和 Xcode")
    env = os.environ
    config = env["CONFIGURATION"]
    inputs = list(slices(env["PLATFORM_NAME"], env["ARCHS"].split(), config))
    out = Path(env["DERIVED_FILE_DIR"]) / "Bridge"
    out.mkdir(parents=True, exist_ok=True)
    stage_demo(out, config)
    run("cargo", "build", "--locked", "-p", "simple_live_ffi", "--bin",
        "simple-live-bindgen", "--features", "bindgen", env=host_env())
    for triple, lib in inputs:
        cmd = ["cargo", "build", "--locked", "-p", "simple_live_ffi", "--lib", "--target", triple]
        if config == "Release":
            cmd.append("--release")
        # cc-rs chooses the SDK for each target. Never use Xcode's arm64 CC for a host build.
        build_env = host_env()
        build_env["IPHONEOS_DEPLOYMENT_TARGET"] = env["IPHONEOS_DEPLOYMENT_TARGET"]
        run(*cmd, env=build_env)
        generate(lib, out / triple)
    for name in GENERATED:
        files = [out / triple / name for triple, _ in inputs]
        if any(file.read_bytes() != files[0].read_bytes() for file in files[1:]):
            raise RuntimeError(f"模拟器各架构的绑定不一致 {name}")
        dest = out / ("module.modulemap" if name.endswith(".modulemap") else name)
        if not dest.exists() or dest.read_bytes() != files[0].read_bytes():
            shutil.copyfile(files[0], dest)
    if len(inputs) == 1:
        shutil.copyfile(inputs[0][1], out / LIBRARY)
    else:
        run("xcrun", "lipo", "-create", *(file for _, file in inputs), "-output", out / LIBRARY)


CORE_API_VERSION = 2


def check_core_version(swift, ffi):
    signature = r"(?m)^public func coreApiVersion\(\)\s*->\s*UInt32\s*\{"
    assert re.search(signature, swift), "缺少 Swift coreApiVersion() -> UInt32，请重建绑定"
    version = ffi.core_api_version()
    assert type(version) is int and version == CORE_API_VERSION, "Rust 核心接口版本与 Apple 端要求的版本不符"
    for field in ("reviewRows: [Int32]", "mergeUpdates: Int32", "hasMergeChanges: Bool",
                  "hasOverlayChanges: Bool", "localTimes: Int32", "normalized: Int32"):
        assert f"public var {field}" in swift, f"请重新生成包含 {field} 的 Swift 导入预览"


def check_contract(out, lib, swift):
    # Exercise the same exported ABI on hosts without a Swift runtime. No network calls.
    generate(lib, out, "python")
    shutil.copyfile(lib, out / lib.name)
    sys.path.insert(0, str(out))
    import simple_live_ffi as ffi

    check_core_version(swift, ffi)
    sample = ffi.contract_sample()
    assert (sample.room.site, sample.room.id, sample.room.title, sample.room.live) == (
        "huya", "123", "测试 🌅", True)
    assert [m.text for m in sample.items] == ["Cafe\u0301", "你好 👋"]
    assert sample.items[1].color == 0xffaabbcc - (1 << 32)
    layout = ffi.create_overlay_layout(ffi.OverlayConfig(
        width_dp=960, height_dp=540, font_dp=20, area_percent=50, blocked=[], patterns=[]))
    assert layout.prepare(1, 0, sample.items) == [0, 1]
    assert layout.place(1, 0, [80]) is None
    assert len(layout.place(1, 0, [80, 90]).added) == 2
    old, new = ffi.SiteRequest(), ffi.SiteRequest()
    old.cancel()
    old.cancel()
    for request, error in [(old, ffi.LiveError.Cancelled), (new, ffi.LiveError.InvalidInput)]:
        try:
            request.recommend("huya", 0)
        except error:
            continue
        raise AssertionError("请求取消或输入错误映射不符")
    stopped, partial = ffi.FlvDemuxer(), ffi.FlvDemuxer()
    stopped.cancel()
    stopped.cancel()
    partial.push(b"F")
    assert partial.failure_detail() is None
    for call, error in [(lambda: stopped.push(b"F"), ffi.LiveError.Cancelled),
                        (partial.finish, ffi.LiveError.Malformed)]:
        try:
            call()
        except error:
            continue
        raise AssertionError("解析取消或截断错误映射不符")
    assert stopped.failure_detail() is None
    assert partial.failure_detail() == "flv_truncated"
    partial.cancel()
    assert partial.failure_detail() is None
    path = stage_demo(out, "Debug")
    if path:
        check_flv(ffi, path)
    else:
        print("未生成 demo.flv，跳过样本检查")
    return path


def check_flv(ffi, path):
    parser = ffi.FlvDemuxer()
    kind = ffi.FlvEvent
    headers = videos = audios = ends = 0
    video, audio, keys, packets = [], [], [], []
    with path.open("rb") as stream:
        while data := stream.read(65536):
            batch = parser.push(data)
            while True:
                assert len(batch.events) <= 64
                for item in batch.events:
                    if isinstance(item, kind.HEADER):
                        headers += 1
                        assert item.audio and item.video
                    elif isinstance(item, kind.AVC_CONFIG):
                        videos += 1
                        assert (item.width, item.height) == (640, 360)
                        assert item.sps[:5] == b"\0\0\0\1\x67" and item.pps[:5] == b"\0\0\0\1\x68"
                    elif isinstance(item, kind.AAC_CONFIG):
                        audios += 1
                        assert (item.sample_rate, item.channels) == (48000, 2) and item.asc
                    elif isinstance(item, kind.SAMPLE):
                        assert item.timeline == 0 and item.config_id == 1
                        assert item.data and item.dts_us == item.pts_us
                        if item.video:
                            prefix, *nals = item.data.split(b"\0\0\0\1")
                            assert not prefix and nals and all(nals)
                            # Core Media expects each NAL to start with its big-endian length.
                            payload = b"".join(len(nal).to_bytes(4, "big") + nal for nal in nals)
                            video.append(item.pts_us)
                            if item.keyframe:
                                keys.append(item.pts_us)
                        else:
                            payload = item.data
                            audio.append(item.pts_us)
                        packets.append((0 if item.video else 1, len(payload), sha256(payload).hexdigest()))
                    else:
                        assert isinstance(item, kind.VIDEO_END)
                        ends += 1
                if not batch.more:
                    break
                batch = parser.drain()
    parser.finish()
    assert (headers, videos, audios, ends) == (1, 1, 1, 1)
    assert video == [21000 + i * 40000 for i in range(600)]
    assert keys == video[::50] and len(audio) == 1126 and audio[-1] == 24000000
    assert audio[0] == 0 and audio == sorted(audio)
    print("通过本地 FLV 绑定检查，600 个 AVC 包、12 个关键帧、1126 个 AAC 包")
    if shutil.which("ffprobe"):
        reference = subprocess.check_output(
            ["ffprobe", "-v", "error", "-show_entries", "packet=stream_index,size,data_hash",
             "-show_data_hash", "sha256", "-of", "json", path], cwd=ROOT)
        assert packets == [(p["stream_index"], int(p["size"]), p["data_hash"].split(":")[1])
                           for p in json.loads(reference)["packets"]]
        print("长度前缀转换后，1726 个压缩包的类型、长度和摘要均与 ffprobe 一致")
    else:
        print("未找到 ffprobe，跳过逐包比对")


def check(archive):
    if not __debug__:
        raise SystemExit("请关闭 Python 优化以运行断言")
    out = ROOT / "target/apple/check"
    name = {"darwin": "libsimple_live_ffi.dylib", "win32": "simple_live_ffi.dll"}
    lib = HOST / name.get(sys.platform, "libsimple_live_ffi.so")
    generate(lib, out)
    if archive:
        generate(archive, out / "static")
        for name in GENERATED:
            if (out / "static" / name).read_bytes() != (out / name).read_bytes():
                raise RuntimeError(f"{name} 与宿主接口不一致，请先重建同版本静态库")
    for lang in ("c", "c++"):
        run("clang", "-x", lang, "-fsyntax-only", "-Wno-pragma-once-outside-header", out / GENERATED[1])
    swift = (out / GENERATED[0]).read_text(encoding="utf-8")
    # StreamReader 也提供同名网络错误查询，必须检查解封装器本身的协议。
    demux = swift.partition("public protocol FlvDemuxerProtocol:")[2].partition("\n}")[0]
    assert re.search(r"func failureDetail\(\)\s*->\s*String\?", demux), "缺少 FLV 故障查询"
    for symbol in ("import simple_live_ffiFFI", "func contractSample()", "case Cancelled",
                   "case InvalidInput", "case Malformed", "func recommend(site: String, page: Int32)",
                   "func prepare(batchId: Int64", "func place(batchId: Int64",
                   "open class FlvDemuxer:", "func push(data: Data) throws", "func drain() throws",
                   "case avcConfig(id: Int64", "case aacConfig(id: Int64", "case videoEnd",
                   "case hevcConfig(id: Int64, width: Int32, height: Int32, bitDepth: Int32, vps: Data, sps: Data, pps: Data",
                   "case sample(video: Bool, configId: Int64, timeline: Int64, dtsUs: Int64, ptsUs: Int64"):
        assert symbol in swift, symbol
    pbx = (PROJECT / "project.pbxproj").read_text(encoding="utf-8")
    identifiers = re.findall(r"^\s*([0-9A-F]{24}) = \{", pbx, re.MULTILINE)
    assert len(identifiers) == len(set(identifiers)) > 0
    assert set(identifiers) == set(re.findall(r"\b[0-9A-F]{24}\b", pbx))
    scheme = ET.parse(PROJECT / "xcshareddata/xcschemes/SimpleLive.xcscheme")
    for ref in scheme.iter("BuildableReference"):
        assert ref.attrib["BlueprintIdentifier"] in pbx
    assert plistlib.loads((PROJECT.parent / "Info.plist").read_bytes())["UIBackgroundModes"] == ["audio"]
    sources = list((PROJECT.parent / "SimpleLive").glob("*.swift"))
    assert len(sources) + 1 == pbx.count("isa = PBXFileReference; lastKnownFileType = sourcecode.swift;")
    for path in sources:
        assert path.name in pbx, path.name
    assert "path = Bridge/DemoMedia;" in pbx and "isa = PBXResourcesBuildPhase;" in pbx
    assert len(list(slices("iphonesimulator", ["arm64", "x86_64"], "Debug"))) == 2
    assert list(slices("iphoneos", ["arm64"], "Release"))[0][0] == "aarch64-apple-ios"
    try:
        list(slices("iphoneos", ["x86_64"], "Debug"))
    except ValueError:
        pass
    else:
        raise AssertionError("真机与模拟器架构混用")
    fixture = check_contract(out, lib, swift)
    print(f"通过核心接口版本 {CORE_API_VERSION}、宿主契约、绑定声明、C/C++ 头文件、切片规划和工程引用检查")
    if sys.platform == "darwin":
        run("xcrun", "swiftc", "-frontend", "-parse", *sources, out / GENERATED[0])
        shutil.copyfile(out / GENERATED[2], out / "module.modulemap")
        run("xcrun", "swiftc", "-parse-as-library", "-D", "BRIDGE_TEST", "-I", out,
            out / GENERATED[0], PROJECT.parent / "SimpleLive/BridgeContract.swift",
            PROJECT.parent / "SimpleLive/SampleReader.swift", HOST / LIBRARY,
            "-framework", "Security", "-framework", "SystemConfiguration", "-framework",
            "CoreFoundation", "-liconv", "-lz", "-lresolv", "-o", out / "ContractProbe")
        run(out / "ContractProbe", *([fixture] if fixture else []))
    else:
        print("跳过 macOS Swift 编译和执行")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "build"])
    parser.add_argument("--archive", type=Path, help="compare bindings with a matching static library")
    args = parser.parse_args()
    if args.command == "build":
        build()
    else:
        check(args.archive)
