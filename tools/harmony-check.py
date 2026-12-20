"""Read-only OHOS toolchain probe and host-only C ABI tests. No SDK installation."""
import argparse
import ctypes
from hashlib import sha256
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

ROOT = Path(__file__).resolve().parents[1]
OUT = ROOT / "target/harmonyos"
SOURCE = ROOT / "apps/harmonyos"
TARGET = "aarch64-unknown-linux-ohos"
PACKAGES = ("player-core", "simple_live_exchange", "simple_live_danmaku", "player-net",
            "simple_live_store", "simple_live_sites", "simple_live_chat", "simple_live_sync",
            "simple_live_flv", "simple_live_ffi")
COMPARE = ("simple_live_sites", "simple_live_chat", "simple_live_sync", "simple_live_ffi")
DESKTOP = {"oo7", "smol", "zbus", "native-tls", "openssl", "openssl-sys", "keyring",
           "gpui", "simple_live_fluent", "player-ui", "player-ffmpeg"}


def run(*args):
    subprocess.run(args, cwd=ROOT, check=True)


def describe_sdk(path):
    manifests = []
    tools = []
    for directory, children, names in os.walk(path):
        current = Path(directory)
        children[:] = [item for item in children if item not in {".git", "node_modules", "cache"}
                       and not (current / item).is_symlink()]
        if "sysroot" in children:
            tools.append(str(current / "sysroot"))
        for name in names:
            item = current / name
            if name == "oh-uni-package.json":
                try:
                    raw = json.loads(item.read_text(encoding="utf-8-sig"))
                    manifests.append({key: raw.get(key) for key in ("path", "version", "apiVersion")})
                except (OSError, ValueError):
                    manifests.append({"unreadable": str(item)})
            if name.removesuffix(".exe") in ("clang", "llvm-ar", "ld.lld", "hdc",
                                             "native_api.h", "libace_napi.z.so",
                                             "ohos.toolchain.cmake"):
                tools.append(str(item))
    return {"exists": path.is_dir(), "packages": manifests, "tools": sorted(tools)}


def tree(package, target):
    result = subprocess.run(["cargo", "tree", "--frozen", "-p", package, "--target", target,
                             "--edges", "features", "--prefix", "none"], cwd=ROOT,
                            capture_output=True, encoding="utf-8", errors="replace")
    file = (package if target == TARGET else target + "-" + package) + ".txt"
    (OUT / file).write_text(result.stdout + result.stderr, encoding="utf-8")
    names = set(re.findall(r"^(\S+) v[0-9]", result.stdout, re.M))
    review = sorted(DESKTOP & names)
    print(target, package, "exit", result.returncode, "packages", len(names), *review)
    return {"exit": result.returncode, "review": review, "packages": len(names), "file": file}


def probe(paths, compare_targets):
    def read(*args):
        return subprocess.check_output(args, cwd=ROOT, encoding="utf-8").strip()

    if not paths:
        paths = [Path(os.environ[key]) for key in ("OHOS_SDK_HOME", "DEVECO_SDK_HOME",
                                                   "HARMONYOS_SDK_HOME") if os.environ.get(key)]
    tools = ("cmake", "ninja", "node", "clang", "llvm-ar", "ld.lld", "hdc", "ohpm", "hvigor", "hvigorw")
    libdir = Path(read("rustc", "--print", "target-libdir", "--target", TARGET))
    report = {
        "rustc": read("rustc", "--version", "--verbose"),
        "target": TARGET,
        "cfg": read("rustc", "--print", "cfg", "--target", TARGET).splitlines(),
        "installed": read("rustup", "target", "list", "--installed").splitlines(),
        "target_std": any(libdir.glob("libstd-*.rlib")),
        "sdk": {str(path): describe_sdk(path) for path in paths},
        "host_tools": {tool: shutil.which(tool) for tool in tools},
        "lock_sha256": sha256((ROOT / "Cargo.lock").read_bytes()).hexdigest(),
        "trees": {package: tree(package, TARGET) for package in PACKAGES},
    }
    if compare_targets:
        report["comparison"] = {
            target: {package: tree(package, target) for package in COMPARE}
            for target in ("x86_64-unknown-linux-gnu", "aarch64-linux-android")
        }
    (OUT / "probe.json").write_text(json.dumps(report, indent=2, ensure_ascii=False), encoding="utf-8")
    print("Rust target std:", report["target_std"], "SDK roots:", len(report["sdk"]))
    print("探测结果见 target/harmonyos/probe.json。工具清单仅供核查，不代表已具备目标 SDK。")
    for target, results in [(TARGET, report["trees"]), *report.get("comparison", {}).items()]:
        if any(r["exit"] or not r["packages"] for r in results.values()):
            raise SystemExit(f"{target} 依赖树读取失败，请检查报告中的对应文件")
        if target != "x86_64-unknown-linux-gnu" and any(r["review"] for r in results.values()):
            raise SystemExit(f"{target} 包含待核对的桌面依赖")


def dependencies():
    # Reuse the locked mobile debug build. Cargo's artifact directories vary by toolchain.
    result = subprocess.check_output(["cargo", "build", "--locked", "--offline", "--lib",
                                      "--bin", "simple-live-bindgen",
                                      "-p", "simple_live_ffi", "--features", "bindgen",
                                      "--message-format=json-render-diagnostics"], cwd=ROOT)
    paths = set()
    direct = {}
    bindgen = library = None
    for message in map(json.loads, result.splitlines()):
        paths.update("-L" + path for path in message.get("linked_paths", []))
        if message["reason"] == "compiler-artifact":
            name = message["target"]["name"]
            if name == "simple-live-bindgen":
                bindgen = message["executable"]
            for filename in message["filenames"]:
                paths.add("-Ldependency=" + str(Path(filename).parent))
                if name in ("simple_live_ffi", "simple_live_danmaku") and filename.endswith(".rlib"):
                    direct[name] = filename
                if name == "simple_live_ffi" and filename.endswith((".dll", ".dylib", ".so")):
                    library = Path(filename)
    if len(direct) != 2 or not bindgen or not library:
        raise RuntimeError("缺少工作区 rlib、生成器或宿主动态库")
    run(bindgen, "generate", "--library", library, "--language", "python",
        "--out-dir", OUT, "--no-format", "--metadata-no-deps")
    shutil.copyfile(library, OUT / library.name)
    # One argument per line also handles Windows command line limits and spaces in paths.
    opts = sorted(paths) + [f"--extern={key}={path}" for key, path in direct.items()]
    response = OUT / "deps.rsp"
    response.write_bytes(("\n".join(opts) + "\n").encode("utf-8"))
    return "@" + str(response)


def compare():
    # The C port and UniFFI independently map the same replay vector. Compare every field.
    sys.path.insert(0, str(OUT))
    import simple_live_ffi as ffi

    library = {"win32": "slh.dll", "darwin": "libslh.dylib"}.get(sys.platform, "libslh.so")
    slh = ctypes.CDLL(str(OUT / library))
    u32, u64 = ctypes.c_uint32, ctypes.c_uint64
    for query in (slh.slh_abi_version, slh.slh_core_api_version):
        query.argtypes = []
        query.restype = u32
    abi_version = slh.slh_abi_version()
    core_version = ffi.core_api_version()
    assert abi_version == 1
    assert slh.slh_core_api_version() == core_version
    print(f"Harmony ABI {abi_version}，核心 API {core_version} 与 UniFFI 一致")
    handle = u64()
    sample = ffi.contract_sample()
    replay = ffi.overlay_samples(42, 0, 64)
    vectors = []
    assert slh.slh_open(abi_version, b"123", 3, ctypes.byref(handle)) == 0
    try:
        for kind, expected in [(2, sample.items), (3, replay)]:
            vectors.append([[{"scroll": 5, "top": 6, "bottom": 7}[item.placement],
                             item.color & 0xffffffff, item.text] for item in expected])
            rows = ((u32 * 4) * 64)()
            text = ctypes.create_string_buffer(64 * 384)
            header = (u32 * 6)(abi_version, 16, 0, ctypes.sizeof(rows), 0, len(text))
            assert slh.slh_read(handle, kind, ctypes.sizeof(header), header, rows, text) == 0
            assert header[2] == len(expected)
            for i, item in enumerate(expected):
                start, size, role, argb = rows[i]
                assert start + size <= header[4] <= len(text)
                assert text.raw[start:start + size].decode("utf-8") == item.text
                assert role == {"scroll": 5, "top": 6, "bottom": 7}[item.placement]
                assert argb == item.color & 0xffffffff
    finally:
        assert slh.slh_close(handle) == 0
    print("C ABI 与 UniFFI 的 2 条契约消息及 64 条回放消息逐项一致")
    room = sample.room
    room_rows = [[1, 0, room.site], [2, 0, room.id], [3, int(room.live), room.title],
                 [4, 1, "原画"], [4, 2, "高清"]]
    return {"coreApiVersion": core_version, "batches": [room_rows, *vectors]}


def test_node(dev, lib, vectors):
    node = shutil.which("node")
    if not node:
        raise SystemExit("需要已有 Node 运行时")
    arch, version = subprocess.check_output(
        [node, "-p", "process.arch + ' ' + process.versions.napi"], cwd=ROOT,
        encoding="utf-8").split()
    include = dev / "include/node"
    if int(version) < 8 or not (include / "node_api.h").is_file():
        raise SystemExit("需要 Node-API 8 以上和现有 include/node/node_api.h")
    flags = ["-shared"]
    if os.name == "nt":
        flags.append(dev / arch / "node.lib")
    elif sys.platform == "darwin":
        flags = ["-bundle", "-undefined", "dynamic_lookup"]
    run("clang", "-std=c11", "-Wall", "-Wextra", "-Werror", "-I", include,
        SOURCE / "host_node.c", OUT / lib, *flags, "-o", OUT / "slh.node")
    (OUT / "vectors.json").write_text(json.dumps(vectors, ensure_ascii=False), encoding="utf-8")
    run(node, "--unhandled-rejections=strict", SOURCE / "check-node.cjs", OUT)


def test(dev):
    if not __debug__:
        raise SystemExit("请关闭 Python 优化以运行断言")
    src = SOURCE / "bridge.rs"
    run("rustfmt", "--edition", "2024", "--check", src)
    common = ["rustc", "--edition=2024", "-Dwarnings", "--out-dir", OUT, dependencies(), src]
    suffix = ".exe" if os.name == "nt" else ""
    run(*common, "--test", "--crate-name=slh_tests")
    run(OUT / ("slh_tests" + suffix), "--test-threads=1")
    run(*common, "--crate-name=slh", "--crate-type=cdylib")
    lib = {"win32": "slh.dll.lib", "darwin": "libslh.dylib"}.get(sys.platform, "libslh.so")
    exe = OUT / ("slh_check" + suffix)
    run("clang", "-std=c11", "-Wall", "-Wextra", "-Werror", SOURCE / "check.c", OUT / lib, "-o", exe)
    run(exe)
    vectors = compare()
    if dev:
        test_node(dev, lib, vectors)
    else:
        print("未指定 --node-dev，跳过桌面 Node-API 扩展检查")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=("probe", "test"))
    parser.add_argument("--sdk", type=Path, action="append", help="SDK root to inspect, repeatable")
    parser.add_argument("--compare", action="store_true", help="also inspect Linux and Android trees")
    parser.add_argument("--node-dev", type=Path, help="existing Node development root for host tests")
    args = parser.parse_args()
    OUT.mkdir(parents=True, exist_ok=True)
    if args.command == "probe":
        probe(args.sdk, args.compare)
    else:
        test(args.node_dev)
