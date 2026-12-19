#!/bin/sh
# Run after build-ffmpeg-macos.sh and
# cargo build --locked --release -p simple_live_desktop with the same FFMPEG_DIR.
# Stdout contains the new .app path. This does not notarize or publish it.
set -eu

fail() { printf '%s\n' "$*" >&2; exit 1; }
[ "$(uname -s)" = Darwin ] || fail "Requires macOS"
[ "$#" -eq 0 ] || fail "Usage: sh tools/package-macos.sh"
cd "$(dirname "$0")/.."
sdk=${FFMPEG_DIR:-"$PWD/target/ffmpeg-macos-$(uname -m)"}
case "$sdk" in /*) ;; *) fail "FFMPEG_DIR must be absolute" ;; esac
binary="$PWD/target/release/simple_live_desktop"
logo="$PWD/crates/player-ui/assets/simple_live_desktop_macos.png"
libs="libavformat.62.dylib libavcodec.62.dylib libavutil.60.dylib libswresample.6.dylib"
[ -x "$binary" ] || fail "Build $binary first"
[ -f "$logo" ] || fail "Missing $logo"
for lib in $libs; do
    [ -f "$sdk/lib/$lib" ] || fail "Missing $sdk/lib/$lib"
done
version=$(awk -F '"' '/^\[workspace\.package\]/ { pkg=1; next }
    /^\[/ { pkg=0 } pkg && /^version *=/ { print $2; exit }' Cargo.toml)
case "$version" in ''|*[!0-9.]*) fail "Expected a numeric workspace version" ;; esac

# Never modify the Cargo binary, SDK symlinks or an earlier bundle.
out=$(mktemp -d "$PWD/target/simple_live_desktop-macos.XXXXXX")
app_name="Simple Live"
app="$out/image/$app_name.app"
contents="$app/Contents"
exe="$contents/MacOS/$app_name"
frameworks="$contents/Frameworks"
icons="$out/simple_live_desktop.iconset"
mkdir -p "$contents/MacOS" "$frameworks" "$contents/Resources" "$icons"
install -m 755 "$binary" "$exe"
python3 -I -B tools/package/notices.py "$contents/Resources" --macos >&2
notice="$contents/Resources/licenses/ffmpeg"
mkdir -p "$notice"
for file in COPYING.LGPLv2.1 LICENSE.md build-ffmpeg-macos.sh SOURCE.txt; do
    install -m 644 "$sdk/share/licenses/ffmpeg/$file" "$notice/$file"
done
for lib in $libs; do
    install -m 755 "$sdk/lib/$lib" "$frameworks/$lib"
done

cat > "$contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
    <key>CFBundleExecutable</key><string>$app_name</string>
    <key>CFBundleIconFile</key><string>simple_live_desktop.icns</string>
    <key>CFBundleIdentifier</key><string>io.github.xiaoyaocz.simple-live-desktop</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>CFBundleName</key><string>$app_name</string>
    <key>CFBundleDisplayName</key><string>$app_name</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$version</string>
    <key>CFBundleVersion</key><string>$version</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.entertainment</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSLocalNetworkUsageDescription</key><string>用于发现局域网内的 Simple Live 设备，收发关注、标签、历史与屏蔽词。</string>
</dict>
</plist>
EOF
plutil -lint "$contents/Info.plist" >&2
for size in 16 32 128 256 512; do
    name="$icons/icon_${size}x${size}"
    double=$((size * 2))
    sips -z "$size" "$size" "$logo" --out "$name.png" >/dev/null
    sips -z "$double" "$double" "$logo" --out "$name@2x.png" >/dev/null
done
iconutil -c icns "$icons" -o "$contents/Resources/simple_live_desktop.icns"
rm "$icons"/icon_*.png
rmdir "$icons"

# Read load commands without splitting SDK paths that contain spaces.
dependencies() {
    otool -L "$1" > "$out/otool.txt"
    sed -E '1d; s/^[[:space:]]+//; s/ \(compatibility version .*$//' \
        "$out/otool.txt" > "$out/dependencies.txt"
}

for file in "$exe" "$frameworks"/*.dylib; do
    if [ "$file" = "$exe" ]; then
        relative=@executable_path/../Frameworks
        set --
    else
        relative=@loader_path
        set -- -id "@rpath/${file##*/}"
    fi
    dependencies "$file"
    while IFS= read -r dep; do
        case "$dep" in /usr/lib/*|/System/Library/*) continue ;; esac
        name=${dep##*/}
        case " $libs " in *" $name "*) ;; *) fail "Unexpected dependency in $file: $dep" ;; esac
        # A dylib's first entry is its install ID, handled by -id above.
        [ "$file" != "$frameworks/$name" ] || continue
        set -- "$@" -change "$dep" "$relative/$name"
    done < "$out/dependencies.txt"
    if [ "$#" -gt 0 ]; then
        install_name_tool "$@" "$file"
    fi
    dependencies "$file"
    while IFS= read -r dep; do
        case "$dep" in
            /usr/lib/*|/System/Library/*) continue ;;
            "@rpath/${file##*/}") [ "$file" != "$exe" ] && continue ;;
            "$relative/${dep##*/}") [ -f "$frameworks/${dep##*/}" ] && continue ;;
        esac
        fail "Unresolved dependency in $file: $dep"
    done < "$out/dependencies.txt"
done
rm "$out/otool.txt" "$out/dependencies.txt"

# Sign nested code first, then verify and exercise dyld without SDK overrides.
otool -L "$frameworks/libavcodec.62.dylib" | grep -q '/VideoToolbox.framework/' ||
    fail "FFmpeg lacks VideoToolbox. Rebuild with sh tools/build-ffmpeg-macos.sh"
for lib in "$frameworks"/*.dylib; do
    codesign --force --sign - --timestamp=none "$lib"
done
codesign --force --sign - --timestamp=none "$app"
codesign --verify --deep --strict --verbose=2 "$app"
help=$(env -i HOME="$HOME" PATH=/usr/bin:/bin:/usr/sbin:/sbin "$exe" --help)
[ "$(printf '%s\n' "$help" | head -n 1)" = "$app_name $version" ] || fail "Unexpected application name or version"
printf '%s\n' "$app"
