#!/bin/sh
# Shared FFmpeg libraries for the native macOS architecture.
set -eu
[ "$(uname -s)" = Darwin ] || { echo "Requires macOS" >&2; exit 1; }
cd "$(dirname "$0")/.."
builder="$PWD/tools/build-ffmpeg-macos.sh"
prefix=${FFMPEG_DIR:-"$PWD/target/ffmpeg-macos-$(uname -m)"}
case "$prefix" in /*) ;; *) echo "FFMPEG_DIR must be absolute" >&2; exit 1 ;; esac
commit=989534991c8d2367cceb9754ac572b8dfb6723a6
hash=a6bee51a50591e82561efd448282d839ae0cc6206cede770ab1b1ebd79f0682e
mkdir -p target
url="https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/$commit"
archive=${FFMPEG_ARCHIVE:-"$PWD/target/ffmpeg-macos-source.tar.gz"}
if [ ! -f "$archive" ]; then
    curl -fL --retry 2 "$url" -o "$archive.part"
    printf '%s  %s\n' "$hash" "$archive.part" | shasum -a 256 -c -
    mv "$archive.part" "$archive"
else
    printf '%s  %s\n' "$hash" "$archive" | shasum -a 256 -c -
fi
work=$(mktemp -d "$PWD/target/ffmpeg-build.XXXXXX")
tar -xzf "$archive" --strip-components 1 -C "$work"
cd "$work"
# The pinned FFmpeg tree only *prefers* hardware when creating HEVC sessions.
# Require it like H.264 so a successful VideoToolbox frame really denotes hardware.
# This modifies only the unpacked build copy. Auto can still negotiate software.
vt=libavcodec/videotoolbox.c
grep -q 'kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder :' "$vt" || exit 1
sed 's/kVTVideoDecoderSpecification_EnableHardwareAcceleratedVideoDecoder :/kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder :/' \
    "$vt" > "$vt.tmp"
mv "$vt.tmp" "$vt"
./configure --prefix="$prefix" --enable-shared --disable-static \
    --disable-debug --disable-doc --disable-programs --disable-autodetect \
    --disable-everything --disable-gpl --disable-nonfree --disable-network \
    --disable-avdevice --disable-avfilter --disable-swscale --disable-x86asm \
    --enable-avutil --enable-avformat --enable-avcodec --enable-swresample \
    --enable-pthreads --enable-videotoolbox --enable-hwaccel=h264_videotoolbox,hevc_videotoolbox \
    --enable-decoder=h264,hevc,aac --enable-parser=h264,hevc,aac,aac_latm \
    --enable-demuxer=flv,mov,matroska,mpegts --enable-protocol=file
for codec in H264 HEVC; do
    grep -q "^#define CONFIG_${codec}_VIDEOTOOLBOX_HWACCEL 1$" config_components.h || {
        echo "FFmpeg did not enable $codec VideoToolbox decoding" >&2
        exit 1
    }
done
# Keep the user's SDK path out of avcodec_configuration() in the shared libraries.
sed -E 's|^(#define FFMPEG_CONFIGURATION ")--prefix=.* --enable-shared |\1--enable-shared |' config.h > config.h.tmp
mv config.h.tmp config.h
make -j "${JOBS:-4}"
make install
notice="$prefix/share/licenses/ffmpeg"
mkdir -p "$notice"
install -m 644 COPYING.LGPLv2.1 LICENSE.md "$builder" "$notice/"
cat > "$notice/SOURCE.txt" <<EOF
simple_live_desktop 使用 FFmpeg 动态库。许可正文见 COPYING.LGPLv2.1。
上游源码 $url
发行附件 ffmpeg-macos-source.tar.gz
SHA-256 $hash

构建时修改了 libavcodec/videotoolbox.c 的 HEVC 硬解要求，并移除配置记录中的本机安装目录。
在项目根目录执行 FFMPEG_ARCHIVE=/path/to/ffmpeg-macos-source.tar.gz sh tools/build-ffmpeg-macos.sh
即可重建。修改和构建选项见随附脚本。应用使用的动态库位于 Contents/Frameworks/。
EOF
printf 'FFMPEG_DIR=%s\n' "$prefix"
