#!/usr/bin/env sh
set -eu

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

PROFILE="debug"
TARGETS="device,sim-arm64"
RUN_TEST=0
SKIP_NATIVE=0
REQUIRE_DOCS=0
VERSION=""
IPA_OUT=""
DEST=""
DERIVED_DATA="${DERIVED_DATA:-}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --profile)
      PROFILE="$2"
      shift 2
      ;;
    --targets)
      TARGETS="$2"
      shift 2
      ;;
    --test)
      RUN_TEST=1
      shift
      ;;
    --skip-native)
      SKIP_NATIVE=1
      shift
      ;;
    --require-docs)
      REQUIRE_DOCS=1
      shift
      ;;
    --version)
      VERSION="$2"
      shift 2
      ;;
    --ipa)
      IPA_OUT="$2"
      shift 2
      ;;
    --destination)
      DEST="$2"
      shift 2
      ;;
    *)
      echo "未知参数：$1" >&2
      exit 2
      ;;
  esac
done

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"
DERIVED_DATA="${DERIVED_DATA:-$ROOT/target/ios/DerivedData}"

PYTHON="python3"
for candidate in python3.13 python3.12 python3.11 /opt/homebrew/bin/python3.13 /opt/homebrew/bin/python3.12 /opt/homebrew/bin/python3.11; do
  if command -v "$candidate" >/dev/null 2>&1; then
    PYTHON="$candidate"
    break
  fi
done

if [ "$SKIP_NATIVE" -eq 0 ]; then
  # 许可收集使用 cargo metadata --offline，需预拉取全工作区锁定依赖元数据。
  cargo fetch --locked
  "$PYTHON" -X utf8 tools/ios/native.py --profile "$PROFILE" --targets "$TARGETS"
  if [ "$REQUIRE_DOCS" -eq 1 ]; then
    "$PYTHON" -X utf8 tools/ios/notices.py --targets "$TARGETS" --require-docs
  else
    "$PYTHON" -X utf8 tools/ios/notices.py --targets "$TARGETS"
  fi
fi

if [ "$PROFILE" = "debug" ] && command -v ffmpeg >/dev/null 2>&1; then
  "$PYTHON" -X utf8 tools/ios/fixtures.py
fi

xcodegen generate --spec apps/ios/project.yml

CONFIG="Debug"
if [ "$PROFILE" = "release" ]; then
  CONFIG="Release"
fi

BUILD_ROOT="$DERIVED_DATA/Build"

set -- \
  -project apps/ios/SimpleLive.xcodeproj \
  -scheme SimpleLive \
  -configuration "$CONFIG" \
  -destination 'generic/platform=iOS' \
  -derivedDataPath "$DERIVED_DATA" \
  SYMROOT="$BUILD_ROOT/Products" \
  OBJROOT="$BUILD_ROOT/Intermediates.noindex" \
  SHARED_PRECOMPS_DIR="$BUILD_ROOT/Intermediates.noindex/PrecompiledHeaders" \
  CODE_SIGNING_ALLOWED=NO \
  CODE_SIGNING_REQUIRED=NO \
  CODE_SIGN_IDENTITY="" \
  DEVELOPMENT_TEAM=""

if [ -n "$VERSION" ]; then
  set -- "$@" "MARKETING_VERSION=$VERSION"
fi

xcodebuild build "$@"

if [ -n "$IPA_OUT" ]; then
  APP_PATH="$BUILD_ROOT/Products/${CONFIG}-iphoneos/Simple Live.app"
  if [ ! -d "$APP_PATH" ]; then
    echo "未找到构建产物：$APP_PATH" >&2
    exit 1
  fi
  if [ -d "$APP_PATH/_CodeSignature" ] || [ -f "$APP_PATH/embedded.mobileprovision" ]; then
    echo "构建产物包含签名或描述文件，拒绝封装 nosign IPA：$APP_PATH" >&2
    exit 1
  fi
  case "$IPA_OUT" in
    /*) IPA_ABS="$IPA_OUT" ;;
    *) IPA_ABS="$ROOT/$IPA_OUT" ;;
  esac
  mkdir -p "$(dirname "$IPA_ABS")"
  STAGE="$(mktemp -d "${TMPDIR:-/tmp}/simple-live-ipa.XXXXXX")"
  trap 'rm -rf "$STAGE"' EXIT
  mkdir -p "$STAGE/Payload"
  if command -v ditto >/dev/null 2>&1; then
    ditto --norsrc "$APP_PATH" "$STAGE/Payload/Simple Live.app"
  else
    cp -R "$APP_PATH" "$STAGE/Payload/Simple Live.app"
  fi
  rm -f "$IPA_ABS"
  (cd "$STAGE" && zip -r -y -q "$IPA_ABS" Payload)
  rm -rf "$STAGE"
  trap - EXIT
  echo "已生成未签名 IPA：$IPA_ABS"
fi

if [ "$RUN_TEST" -eq 1 ]; then
  if [ -z "$DEST" ]; then
    SIM_UDID="$("$PYTHON" -c '
import json, subprocess, sys
data = json.loads(subprocess.check_output(["xcrun", "simctl", "list", "devices", "available", "--json"], text=True))
candidates = []
for runtime, devices in data.get("devices", {}).items():
    if "iOS" not in runtime:
        continue
    for d in devices:
        if d.get("isAvailable") and d.get("name", "").startswith("iPhone"):
            candidates.append((runtime, d["name"], d["udid"]))
if not candidates:
    sys.exit("未找到可用的 iPhone 模拟器")
candidates.sort(key=lambda item: (item[0], item[1]), reverse=True)
print(candidates[0][2])
')"
    DEST="platform=iOS Simulator,id=$SIM_UDID"
  fi
  xcodebuild test \
    -project apps/ios/SimpleLive.xcodeproj \
    -scheme SimpleLive \
    -configuration Debug \
    -destination "$DEST" \
    -derivedDataPath "$DERIVED_DATA" \
    SYMROOT="$BUILD_ROOT/Products" \
    OBJROOT="$BUILD_ROOT/Intermediates.noindex" \
    SHARED_PRECOMPS_DIR="$BUILD_ROOT/Intermediates.noindex/PrecompiledHeaders" \
    CODE_SIGNING_ALLOWED=NO
fi
