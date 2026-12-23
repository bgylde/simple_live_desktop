#!/bin/sh
# Native build and DMG. Stdout contains the path to the local .app only.
set -eu
[ "$(uname -s)" = Darwin ] || { echo '需要在 macOS 上构建' >&2; exit 1; }
cd "$(dirname "$0")/.."
test "$#" -eq 0 || { echo 'Usage: sh tools/release-macos.sh' >&2; exit 2; }
command -v cargo >/dev/null || { echo '请先配置 rustup' >&2; exit 1; }
export CARGO_TARGET_DIR="$PWD/target"
export LIBCLANG_PATH="${LIBCLANG_PATH:-$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain/usr/lib}"
[ -f "$LIBCLANG_PATH/libclang.dylib" ] || { echo '找不到 Xcode 的 libclang.dylib' >&2; exit 1; }
python3 -I -c 'import tomllib' || { echo '需要 Python 3.11 或更新版本' >&2; exit 1; }
test -s "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" ||
    { echo '请执行 rustup component add rust-docs' >&2; exit 1; }
arch=$(uname -m)
export FFMPEG_DIR="$CARGO_TARGET_DIR/ffmpeg-macos-$arch"
export FFMPEG_ARCHIVE="${FFMPEG_ARCHIVE:-$CARGO_TARGET_DIR/ffmpeg-macos-source.tar.gz}"
# Offline cargo tree can need manifests outside the final target's dependency graph.
cargo fetch --locked >&2
sh tools/build-ffmpeg-macos.sh >&2
if [ "${SIMPLE_LIVE_DESKTOP_VERIFY:-1}" = 1 ]; then
    cargo test --locked --release --workspace --no-fail-fast >&2
    if [ -n "${SIMPLE_LIVE_DESKTOP_VT_FIXTURE:-}" ]; then
        cargo test --locked --release -p player-ffmpeg --lib fixture_videotoolbox -- --ignored --nocapture >&2
    fi
fi
if [ "${SIMPLE_LIVE_DESKTOP_VERIFY_UI:-0}" = 1 ]; then
    cargo build --locked --release -p simple_live_desktop --features ui-checks >&2
    dir=$(mktemp -d "$CARGO_TARGET_DIR/scenes.XXXXXX")
    SIMPLE_LIVE_DESKTOP_CHECK_CATALOG=1 SIMPLE_LIVE_DESKTOP_CHECK_SCENES=1 target/release/simple_live_desktop \
        --offline --muted --data-dir "$dir" --metrics "$dir/metrics.json" >&2
    for file in home search sidebar dark settings narrow catalog; do test -s "$dir/$file.png"; done
    if cmp -s "$dir/home.png" "$dir/settings.png"; then
        echo '界面场景未切换' >&2
        exit 1
    fi
    if [ -n "${SIMPLE_LIVE_DESKTOP_CHECK_VIDEO:-}" ]; then
        for file in video window-fill window-idle restored info mini mini-controls mini-info \
                    mini-idle mini-fill mini-return fill-restored mini-restored; do
            test -s "$dir/$file.png"
        done
        grep -Eq '"submitted_frames":[1-9][0-9]*' "$dir/metrics.json"
        if [ "${SIMPLE_LIVE_DESKTOP_CHECK_FULLSCREEN:-0}" = 1 ]; then
            for file in fullscreen-controls fullscreen window-return mini-fullscreen fullscreen-mini; do
                test -s "$dir/$file.png"
            done
        fi
    fi
    printf '界面检查目录 %s\n' "$dir" >&2
fi
# The UI test feature must not reach the packaged release.
cargo build --locked --release -p simple_live_desktop >&2
app=$(sh tools/package-macos.sh)
stage=$(dirname "$app")
out=$(dirname "$stage")
app_name=$(basename "$app" .app)
version=$(plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist")
release_version="${SIMPLE_LIVE_RELEASE_VERSION:-$version}"
python3 -I -c '
import re, sys
ver, rel = sys.argv[1], sys.argv[2]
m = re.fullmatch(r"([0-9]+\.[0-9]+\.[0-9]+)(?:-[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?", rel)
if not m or m.group(1) != ver:
    sys.exit(f"发布版本 {rel} 与应用版本 {ver} 不一致")
' "$version" "$release_version"
dmg="simple_live_desktop-$release_version-macos-$arch.dmg"
ln -s /Applications "$stage/Applications"
hdiutil create -srcfolder "$stage" -volname "$app_name" -fs HFS+ -format UDZO "$out/$dmg" >&2
hdiutil verify "$out/$dmg" >&2
(
    volume=$(mktemp -d "$out/verify.XXXXXX")
    hdiutil attach -nobrowse -readonly -mountpoint "$volume" "$out/$dmg" >&2
    trap 'hdiutil detach "$volume" >&2' 0
    test "$(readlink "$volume/Applications")" = /Applications
    copy="$volume/$app_name.app"
    for key in CFBundleName CFBundleDisplayName CFBundleExecutable; do
        test "$(plutil -extract "$key" raw "$copy/Contents/Info.plist")" = "$app_name"
    done
    codesign --verify --deep --strict "$copy"
    cmp "$app/Contents/MacOS/$app_name" "$copy/Contents/MacOS/$app_name"
    env -i HOME="$HOME" PATH=/usr/bin:/bin:/usr/sbin:/sbin "$copy/Contents/MacOS/$app_name" --help >/dev/null
)
packages="$CARGO_TARGET_DIR/packages"
mkdir -p "$packages"
install -m 644 "$out/$dmg" "$packages/$dmg"
archive=ffmpeg-macos-source.tar.gz
if [ ! "$FFMPEG_ARCHIVE" -ef "$packages/$archive" ]; then
    install -m 644 "$FFMPEG_ARCHIVE" "$packages/$archive"
fi
(
    cd "$packages"
    for file in "$dmg" "$archive"; do
        shasum -a 256 "$file" > "$file.sha256"
        shasum -a 256 -c "$file.sha256" >&2
    done
)
printf '已创建 %s/%s\n' "$packages" "$dmg" >&2
printf '%s\n' "$app"
