"""Build and run only the opt-in Android overlay instrumentation APK."""
import argparse
from datetime import datetime, timezone
import hashlib
import importlib.util
import json
import os
from pathlib import Path
import platform
import shutil
from statistics import median
import subprocess
import sys
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent
OUT = ROOT / "target/android-bench"
WIN = platform.system() == "Windows"
sys.dont_write_bytecode = True
spec = importlib.util.spec_from_file_location("native", ROOT / "tools/android-native.py")
native = importlib.util.module_from_spec(spec)
spec.loader.exec_module(native)


def run(*args, **kwargs):
    return subprocess.run(args, cwd=ROOT, check=True, **kwargs)


def compile_fixture(ndk, abi, generated):
    triple, clang = native.ABIS[abi]
    root = ROOT / "target" / triple / "release"
    host = {"Windows": "windows", "Linux": "linux", "Darwin": "darwin"}[platform.system()]
    linker = ndk / "toolchains/llvm/prebuilt" / (host + "-x86_64") / "bin" / (
        clang + f"{native.ANDROID_API}-clang" + (".cmd" if WIN else ""))
    out = OUT / "fixture" / abi / "jni" / abi
    out.mkdir(exist_ok=True, parents=True)
    # Read Cargo's exact dependency paths, including target-specific proc macros.
    command = ["cargo", "build", "--locked", "--release", "--target", triple,
               "-p", "simple_live_ffi", "--lib", "--message-format=json"]
    # Use the same NDK environment as the workspace build to avoid rebuilding native crates.
    key = triple.replace("-", "_")
    env = {
        **os.environ, "CARGO_TARGET_DIR": str(ROOT / "target"),
        f"CARGO_TARGET_{key.upper()}_LINKER": str(linker),
        f"AR_{key}": str(linker.parent / "llvm-ar"),
        f"CC_{key}": str(linker),
    }
    records = run(*command, env=env, stdout=subprocess.PIPE).stdout.splitlines()
    # core-bridge 的输出按变体、Rust profile 和 ABI 分开，避免复用旧版 JNI。
    libraries = generated / "debug" / "release" / abi / "jni" / abi
    libraries.mkdir(exist_ok=True, parents=True)
    shutil.copy2(root / "libsimple_live_ffi.so", libraries)
    files = [Path(path) for msg in map(json.loads, records)
             if msg["reason"] == "compiler-artifact" for path in msg["filenames"]]
    args = ["--edition=2024", "--crate-name=overlay_fixture", "--crate-type=cdylib",
            "-Copt-level=3", f"-Clinker={linker}", "--target", triple]
    for directory in sorted({path.parent for path in files}):
        args += ["-L", f"dependency={directory}"]
    for name in ("simple_live_danmaku", "uniffi"):
        artifact = next(p for p in files if root in p.parents and
                        p.name.startswith("lib" + name + "-") and p.suffix == ".rlib")
        args += ["--extern", f"{name}={artifact}"]
    args += [str(HERE / "fixture.rs"), "-o", str(out / "liboverlay_fixture.so")]
    rsp = OUT / "rustc.rsp"
    rsp.write_text("\n".join(args), encoding="utf-8")
    run("rustc", "@" + str(rsp), env={**os.environ, "CARGO_CRATE_NAME": "overlay_fixture",
                                      "CARGO_MANIFEST_DIR": str(ROOT / "crates/simple_live_ffi")})


def assemble(ndk, abi):
    generated = OUT / "build/core-bridge/generated/rust"
    compile_fixture(ndk, abi, generated)
    native.bindings(generated, "kotlin")
    run(sys.executable, "tools/android-fixtures.py")
    wrapper = ROOT / "apps/android" / ("gradlew.bat" if WIN else "gradlew")
    run(wrapper, "-p", "apps/android", "--no-problems-report", "--project-cache-dir", OUT / "gradle-cache",
        "--init-script", HERE / "fixture.gradle",
        f"-Pabis={abi}", "-PoptimizedRust=true", ":core-danmaku:assembleDebugAndroidTest",
        "-x", ":core-bridge:generateBindings", "-x", ":core-bridge:assembleRustDebug")
    packaged = OUT / "build/core-bridge/intermediates/library_jni/debug/copyDebugJniLibsProjectOnly/jni"
    source = ROOT / "target" / native.ABIS[abi][0] / "release/libsimple_live_ffi.so"
    if (packaged / abi / source.name).read_bytes() != source.read_bytes():
        sys.exit("基准工程使用的原生库与本次编译结果不一致")
    apk, = (OUT / "build/core-danmaku/outputs/apk/androidTest/debug").glob("*.apk")
    # 普通 Gradle 构建会清理上次任务声明过的输出目录。保留基准自己的 APK。
    shutil.copy2(apk, fixture_apk(abi))


def fixture_apk(abi):
    return OUT / "fixture" / abi / "overlay-benchmark.apk"


def scenario_asset(apk):
    with ZipFile(apk) as package:
        # 旧 APK 会把未知分组选项当作 all 运行，先在主机拒绝旧包。
        if not any(b"Lorg/simplelive/danmaku/ScenarioBenchmark;" in package.read(name)
                   for name in package.namelist() if name.startswith("classes") and name.endswith(".dex")):
            sys.exit("该基准包不支持 scenarios，请先去掉 --reuse 重新构建")
        with package.open("assets/demo.flv") as media:
            return hashlib.file_digest(media, "sha256").hexdigest()


def scenario_summary(records, rounds, seconds):
    cases = {f"B{i}": [] for i in range(2, 8)}
    samples = [r for r in records if r["name"] != "device"]
    if len(samples) != len(cases) * rounds:
        raise ValueError("B2～B7 样本数量不完整")
    blocked = set()
    for index, row in enumerate(samples):
        turn, slot = divmod(index, len(cases))
        name = f"B{2 + (slot + 2 * turn) % len(cases)}"
        if (row["name"], row["round"], row["seconds"]) != (name, turn + 1, seconds):
            raise ValueError(f"{name} 第 {turn + 1} 轮场景顺序或时长不符")
        if row["backend"] != ("MEDIA3" if name == "B2" else "RUST_FLV") or (
                row["session"], row["attempt"], row["closed"], row["callbacks_after_close"]) != (1, 1, True, 0):
            raise ValueError(f"{name} 播放会话或关闭状态异常")
        if (not row.get("decoder") or row["first_callback_ms"] is None or row["submitted_delta"] <= 0 or
                row["callbacks"] <= 0 or row["elapsed_ms"] < seconds * 1000):
            raise ValueError(f"{name} 首帧或播放窗口不完整")
        if name in ("B4", "B5", "B6", "B7"):
            if (row["seed"], row["rate"], row["messages"]) != (42, 20, seconds * 20):
                raise ValueError(f"{name} 合成输入不一致")
            blocked.add(row["blocked"])
        elif row["messages"] or row["blocked"] or row["batches"]:
            raise ValueError(f"{name} 纯播放组混入弹幕")
        if name in ("B5", "B6", "B7"):
            if row["fps"] != (24 if name == "B7" else 30) or min(
                    row["draws"], row["deliveries"], row["visible_peak"]) <= 0:
                raise ValueError(f"{name} 未按预期绘制")
        elif row["draws"] or row["deliveries"] or row["visible_peak"] or row["scheduled_end"]:
            raise ValueError(f"{name} 无绘制组仍在绘制弹幕")
        if name == "B6":
            if (not 0 < row["chat_peak"] <= 8 or row["chat_batches"] <= 0 or
                    row["chat_rows"] != row["messages"] - row["blocked"]):
                raise ValueError("B6 聊天列表丢失消息、重复投递或超限")
        elif row["chat_rows"] or row["chat_batches"] or row["chat_peak"]:
            raise ValueError(f"{name} 意外显示聊天列表")
        cases[name].append(row)
    if len(blocked) != 1 or not 0 < next(iter(blocked)) < seconds * 20:
        raise ValueError("B4～B7 必须命中相同的部分过滤结果")
    metrics = ("elapsed_ms", "process_cpu_ms", "main_cpu_ms", "callbacks", "submitted_delta",
               "messages", "blocked", "batches", "deliveries", "draws", "visible_peak",
               "chat_rows", "chat_batches", "chat_peak", "close_ms", "callbacks_after_close")
    result = {}
    for name, rows in cases.items():
        values = {key: median(r[key] for r in rows) for key in metrics}
        values["process_cpu_ms_per_s"] = round(median(
            r["process_cpu_ms"] * 1000 / r["elapsed_ms"] for r in rows), 2)
        result[name] = values
    return {"rounds": rounds, "seconds": seconds, "median": result, "power_w": None}


def measure(serial, abi, group, idle, repeats, output, rounds=3, seconds=3):
    adb = ["adb", "-s", serial]
    apk = fixture_apk(abi)
    if not apk.is_file():
        sys.exit(f"没有 {abi} 的独立基准包，请先去掉 --reuse 构建")
    with apk.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if group == "scenarios":
        asset = scenario_asset(apk)
    run(*adb, "install", "-r", "-t", apk)
    command = [*adb, "shell", "am", "instrument", "-w", "-e", "class",
               "org.simplelive.danmaku.OverlayBenchmark", "-e", "group", group,
               "-e", "idle", str(idle), "-e", "repeats", str(repeats),
               "org.simplelive.danmaku.test/androidx.test.runner.AndroidJUnitRunner"]
    if group == "scenarios":
        command[-1:-1] = ["-e", "rounds", str(rounds), "-e", "seconds", str(seconds)]
    result = run(*command, stdout=subprocess.PIPE).stdout.decode("utf-8", "replace")
    records = [json.loads(line.split("SLBENCH ", 1)[1]) for line in result.splitlines()
               if "SLBENCH " in line]
    if not records or "OK (1 test)" not in result:
        sys.exit(result[-1800:])
    commit = run("git", "rev-parse", "HEAD", capture_output=True, text=True).stdout.strip()
    stamp = datetime.now(timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    report = {"baseline": commit, "group": group, "completed_utc": stamp,
              "apk_sha256": digest, "records": records}
    if group == "scenarios":
        report["demo_flv_sha256"] = asset
        report["scenarios"] = scenario_summary(records, rounds, seconds)
    output = output.with_name(f"{group}-{stamp}.json")
    output.write_text(json.dumps(report, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--abi", choices=native.ABIS, default="x86")
    parser.add_argument("--ndk", type=Path, default=Path(os.environ.get("ANDROID_HOME", "")) / "ndk/28.2.13676358")
    parser.add_argument("--serial", help="omit to assemble without accessing a device")
    parser.add_argument("--group", choices=("bridge", "playback", "all", "scenarios"), default="all")
    parser.add_argument("--rounds", type=int, default=3, choices=range(1, 11), metavar="N",
                        help="interleaved rounds for scenarios only (1-10, default 3)")
    parser.add_argument("--seconds", type=int, default=3, choices=range(3, 16), metavar="N",
                        help="post-first-frame window for each scenario (3-15, default 3)")
    parser.add_argument("--idle", type=int, default=300, choices=range(10, 601), metavar="SECONDS")
    parser.add_argument("--repeats", type=int, default=100, choices=range(10, 1001), metavar="N")
    parser.add_argument("--reuse", action="store_true", help="reuse an APK built with this script")
    args = parser.parse_args()
    if not args.reuse:
        assemble(args.ndk.resolve(), args.abi)
    if args.serial:
        measure(args.serial, args.abi, args.group, args.idle, args.repeats, OUT / (args.group + ".json"),
                args.rounds, args.seconds)
