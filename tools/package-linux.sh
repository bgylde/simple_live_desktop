#!/bin/sh
# 对已构建的 Linux 客户端离线打包。只修补副本，不改 Cargo 或 FFmpeg 的原件。
set -eu
umask 022
fail() { printf '%s\n' "$*" >&2; exit 1; }
[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || fail "请在 x86_64 Linux 上执行"
[ "$#" -eq 0 ] || fail "用法 sh tools/package-linux.sh"
cd "$(dirname "$0")/.."
export LC_ALL=C.UTF-8

app=simple_live_desktop
pkg=simple-live-desktop
sdk=${FFMPEG_DIR:-"$PWD/target/ffmpeg-linux"}
archive=${FFMPEG_ARCHIVE:-"$PWD/target/ffmpeg-linux-source.tar.gz"}
target=${CARGO_TARGET_DIR:-"$PWD/target"}
binary="$target/release/$app"
packages="$PWD/target/packages"
[ -x "$binary" ] || fail "请先构建 $binary"
[ -f "$archive" ] || fail "缺少 FFmpeg 对应源码 $archive"
version=$(python3 -I -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["workspace"]["package"]["version"])')
printf '%s\n' "$version" | grep -Eq '^[0-9]+\.[0-9]+\.[0-9]+$' || fail "需要三段式工作区版本"
release_version="${SIMPLE_LIVE_RELEASE_VERSION:-$version}"
deb_version=$(python3 -I -c '
import re, sys
ver, rel = sys.argv[1], sys.argv[2]
m = re.fullmatch(r"([0-9]+\.[0-9]+\.[0-9]+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?", rel)
if not m or m.group(1) != ver:
    sys.exit(f"发布版本 {rel} 与工作区版本 {ver} 不一致")
print(f"{m.group(1)}~{m.group(2)}" if m.group(2) else m.group(1))
' "$version" "$release_version")
base=$app-$release_version-linux-x64
source=ffmpeg-linux-source.tar.gz
libs="libavformat.so.62 libavcodec.so.62 libavutil.so.60 libswresample.so.6 libswscale.so.9"

# WSL 挂载盘可能不保留 mode 位和符号链接，在 Linux 文件系统创建打包目录。
case $(stat -f -c %T "$target") in
    9p|v9fs|drvfs) target="$HOME/.cache/simple_live_desktop/target" ;;
esac
mkdir -p "$target"
out=$(mktemp -d "$(realpath "$target")/linux-package.XXXXXX")
trap 'rm -rf -- "$out"' EXIT
bundle="$out/$app"
notice="$bundle/licenses/ffmpeg"
mkdir -p "$bundle/lib" "$notice"
install -m 755 "$binary" "$bundle/$app"
strip --strip-unneeded "$bundle/$app"
origin=\$ORIGIN
patchelf --set-rpath "$origin/lib" "$bundle/$app"
for lib in $libs; do
    file="$bundle/lib/$lib"
    install -m 644 "$sdk/lib/$lib" "$file"
    [ "$(patchelf --print-soname "$file")" = "$lib" ] || fail "共享库名称与 ABI 不符 $lib"
    patchelf --set-rpath "$origin" "$file"
done
for name in COPYING.LGPLv2.1 LICENSE.md build-ffmpeg-linux.sh SOURCE.txt; do
    install -m 644 "$sdk/share/licenses/ffmpeg/$name" "$notice/$name"
done
cmp tools/build-ffmpeg-linux.sh "$notice/build-ffmpeg-linux.sh" || fail "请按当前脚本重新构建 FFmpeg"
hash=$(sed -n 's/^hash=//p' tools/build-ffmpeg-linux.sh)
grep -Fxq "SHA-256 $hash" "$notice/SOURCE.txt" || fail "FFmpeg 版本与上游源码不符"
printf '%s  %s\n' "$hash" "$archive" | sha256sum --check --strict -
for header in libffmpeg-nvenc-dev libva-dev; do
    install -m 644 "/usr/share/doc/$header/copyright" "$notice/$header.txt"
done
env -u LD_LIBRARY_PATH python3 -I -B tools/package/notices.py "$bundle" --linux
install -m 644 tools/package/README-linux.md "$bundle/README.md"
install -m 644 "crates/player-ui/assets/$app.png" "$bundle/$app.png"
install -m 644 "tools/package/$app.desktop" "$bundle/$app.desktop"
desktop-file-validate "$bundle/$app.desktop"
tar -czf "$out/$base.tar.gz" --sort=name --owner=0 --group=0 --numeric-owner -C "$out" "$app"

# 共享库仅供本程序加载，不覆盖系统的 FFmpeg。
root="$out/debian"
appdir="$root/usr/lib/$pkg"
doc="$root/usr/share/doc/$pkg"
mkdir -p "$root/DEBIAN" "$root/usr/bin" "$appdir" "$doc"
cp -a "$bundle/lib" "$bundle/$app" "$appdir/"
ln -s "../lib/$pkg/$app" "$root/usr/bin/$app"
cp -a "$bundle/licenses" "$bundle/vendor" "$bundle/LICENSE" "$bundle/"*.md "$doc/"
ln -s LICENSE "$doc/copyright"
install -Dm644 "$bundle/$app.desktop" "$root/usr/share/applications/$app.desktop"
install -Dm644 "$bundle/$app.png" "$root/usr/share/pixmaps/$app.png"
install -Dm644 "crates/simple_live_fluent/src/$app.png" "$root/usr/share/icons/hicolor/64x64/apps/$app.png"

# 编译器与构建系统版本可改变最低 glibc 要求。
readelf --version-info "$appdir/$app" "$appdir/lib/"* > "$out/versions"
glibc=$(sed -n 's/.* Name: GLIBC_\([0-9.]*\) .*/\1/p' "$out/versions" | sort -V | tail -1)
[ -n "$glibc" ] || fail "无法识别 glibc 依赖"
cat > "$root/DEBIAN/control" <<EOF
Package: $pkg
Version: $deb_version
Section: video
Priority: optional
Architecture: amd64
Maintainer: xiaoyaocz <xiaoyaocz@users.noreply.github.com>
Homepage: https://github.com/xiaoyaocz/simple_live_desktop
Installed-Size: $(du -sk "$root/usr" | cut -f1)
Depends: libc6 (>= $glibc), libgcc-s1, libssl3t64 | libssl3, ca-certificates,
 libxcb1, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0,
 libfontconfig1, libfreetype6, libegl1, libvulkan1, libva2, libva-drm2, libpulse0,
 libgtk-3-0t64 | libgtk-3-0, libwebkit2gtk-4.1-0
Recommends: fonts-noto-cjk, libsecret-tools, xdg-utils, xdg-desktop-portal, hicolor-icon-theme
Description: Simple Live 直播播放器
 浏览直播间、收看直播和弹幕，支持多平台搜索、关注与观看历史。
EOF
dpkg-deb --build --root-owner-group -Zgzip -z6 "$root" "$out/$base.deb"

# 从两种成品解出后在隔离环境运行，核对五个 FFmpeg 库均来自包内。
verify() {
    # ldd 由解释器代为装载，先解析 deb 的命令软链接，随后从原入口实际启动。
    exe=$(realpath "$1")
    dir=$(dirname "$exe")
    env -i PATH=/usr/bin:/bin LC_ALL=C ldd "$exe" > "$out/ldd"
    if grep -F 'not found' "$out/ldd"; then fail "运行库不完整"; fi
    for lib in $libs; do
        grep -Fq "$lib => $dir/lib/$lib " "$out/ldd" || fail "未加载包内运行库 $lib"
    done
    help=$(env -i HOME="$out/home" PATH=/usr/bin:/bin "$1" --help)
    [ "$(printf '%s\n' "$help" | head -1)" = "Simple Live $version" ] || fail "客户端名称或版本不符"
}
mkdir "$out/home" "$out/unpacked"
tar -xzf "$out/$base.tar.gz" -C "$out/unpacked"
verify "$out/unpacked/$app/$app"
dpkg-deb -x "$out/$base.deb" "$out/deb"
verify "$out/deb/usr/bin/$app"
cmp "$out/deb/usr/share/applications/$app.desktop" "$out/unpacked/$app/$app.desktop"
cmp "$out/deb/usr/share/doc/$pkg/licenses/rust/index.json" "$out/unpacked/$app/licenses/rust/index.json"

mkdir -p "$packages"
for file in "$base.tar.gz" "$base.deb" "$source"; do
    src="$out/$file"
    if [ "$file" = "$source" ]; then src="$archive"; fi
    if [ "$(realpath "$src")" != "$(realpath -m "$packages/$file")" ]; then
        install -m 644 "$src" "$packages/$file"
    fi
    (cd "$packages" && sha256sum "$file" > "$file.sha256" && sha256sum --check --strict "$file.sha256")
done
printf '已验证 Linux 安装包和便携包，见 %s\n' "$packages"
