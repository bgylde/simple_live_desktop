#!/usr/bin/env sh
set -eu

export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"

PROFILE="debug"
TARGETS="device,sim-arm64"
RUN_TEST=0
SKIP_NATIVE=0
DEST="platform=iOS Simulator,name=iPhone 17 Pro,OS=26.0.1"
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
  "$PYTHON" -X utf8 tools/ios/native.py --profile "$PROFILE" --targets "$TARGETS"
  "$PYTHON" -X utf8 tools/ios/notices.py --targets "$TARGETS"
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

xcodebuild build \
  -project apps/ios/SimpleLive.xcodeproj \
  -scheme SimpleLive \
  -configuration "$CONFIG" \
  -destination 'generic/platform=iOS' \
  -derivedDataPath "$DERIVED_DATA" \
  SYMROOT="$BUILD_ROOT/Products" \
  OBJROOT="$BUILD_ROOT/Intermediates.noindex" \
  SHARED_PRECOMPS_DIR="$BUILD_ROOT/Intermediates.noindex/PrecompiledHeaders" \
  CODE_SIGNING_ALLOWED=NO

if [ "$RUN_TEST" -eq 1 ]; then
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
