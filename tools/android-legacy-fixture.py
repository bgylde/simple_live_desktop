"""在 target 下的旧 Flutter TV 隔离副本中生成合成 Hive 2.2.3 测试文件。"""
import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[1]
BASE = ROOT / "target/flutter-baseline"
REVISION = "613574f161cc248c97f25c529400c21a8da500fc"
SOURCE_SHA256 = "f89033bb06740be3acfd77cfaabbab55291a5bbf2c4df0a149ce5d501dad954b"
TV = BASE / ("dart_simple_live-" + REVISION) / "simple_live_tv_app"
TV_TEST = ROOT / "tools/fixtures/legacy_tv_test.dart"
OUTPUT = ROOT / "target/android/legacy-tv-fixture"
REFERENCE = ROOT / "apps/android/app-tv/src/androidTest/assets/legacy-tv.json"
BOXES = ("tvfollowuser.hive", "tvhostiry.hive", "tvdanmushield.hive")


def with_mobile_models(directory: Path) -> Path:
    # 归档固定到旧手机 1.11.4+11104。只写这四个文件的原始字节，不解压归档中的路径。
    prefix = f"dart_simple_live-{REVISION}/simple_live_app/lib/models/db/"
    with (BASE / "source.zip").open("rb") as source:
        if hashlib.sha256(source.read()).hexdigest() != SOURCE_SHA256:
            raise ValueError("旧版源码归档 SHA-256 与 docs/BASELINE.md 不符")
        with zipfile.ZipFile(source) as archive:
            for name in ("follow_user.dart", "follow_user.g.dart", "history.dart", "history.g.dart"):
                (directory / name).write_bytes(archive.read(prefix + name))
    # 同一 Flutter 测试进程中复用 TV 的离线依赖。手机端只验证模型，不注册 Hive 适配器。
    entry = directory / "legacy_models_test.dart"
    entry.write_text(f"""import '{TV_TEST.as_uri()}' as tv;
import 'follow_user.dart';
import 'history.dart';

void main() {{
  tv.main();
  tv.checkLegacyJson('旧手机 1.11.4 关注', 'addTime',
      (row) => FollowUser.fromJson(row).toJson(), keepTag: true);
  tv.checkLegacyJson('旧手机 1.11.4 历史', 'updateTime',
      (row) => History.fromJson(row).toJson());
}}
""", encoding="utf-8")
    return entry


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--flutter", default="flutter", help="Flutter 3.38.3 的 flutter 命令路径")
    parser.add_argument("--with-mobile-models", action="store_true",
                        help="另用 target/flutter-baseline/source.zip 核对旧手机 1.11.4 的 JSON 模型")
    args = parser.parse_args()
    if not (TV / ".dart_tool/package_config.json").is_file():
        parser.error("请先按 docs/BASELINE.md 在 target/flutter-baseline 中准备锁定的旧 TV 副本")
    flutter = shutil.which(args.flutter)
    if not flutter:
        parser.error("未找到 Flutter")
    OUTPUT.mkdir(parents=True, exist_ok=True)
    boxes = OUTPUT / "boxes"
    env = dict(os.environ, CI="true", FLUTTER_SUPPRESS_ANALYTICS="true", DART_SUPPRESS_ANALYTICS="true")
    if os.name == "nt":
        env.update(APPDATA=str(BASE / "appdata"), USERPROFILE=str(BASE / "home"),
                   ANDROID_USER_HOME=str(BASE / "android"), GRADLE_USER_HOME=str(BASE / "gradle"))
    with tempfile.TemporaryDirectory(dir=OUTPUT) as tmp:
        entry = with_mobile_models(Path(tmp)) if args.with_mobile_models else TV_TEST
        directory = Path(tmp) / "boxes"
        directory.mkdir()
        env["SIMPLE_LIVE_FIXTURE"] = str(directory)
        subprocess.run([flutter, "test", "--no-pub", "--reporter=expanded",
                        str(entry)], cwd=TV, env=env, check=True)
        reference = json.loads(REFERENCE.read_text(encoding="utf-8"))
        for name in BOXES:
            data = (directory / name).read_bytes()
            if not 4 <= len(data) <= 4096:
                raise ValueError("意外的合成文件尺寸")
            if base64.b64decode(reference[name], validate=True) != data:
                raise ValueError("Dart 写入内容与 Android 测试夹具不一致")
            previous = boxes / name
            if previous.exists() and previous.read_bytes() != data:
                raise ValueError("目标夹具已存在且不同，请单独保留并检查版本")
        boxes.mkdir(exist_ok=True)
        for name in BOXES:
            data = (directory / name).read_bytes()
            if not (boxes / name).exists():
                (boxes / name).write_bytes(data)
            print(name, len(data), hashlib.sha256(data).hexdigest())


if __name__ == "__main__":
    main()
