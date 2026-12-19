#!/bin/sh
# Linux x86_64。与桌面其他平台使用同一份 FFmpeg 源码。
set -eu
[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || { echo "请在 x86_64 Linux 上执行"; exit 1; }
cd "$(dirname "$0")/.."
builder="$PWD/tools/build-ffmpeg-linux.sh"
prefix=${FFMPEG_DIR:-"$PWD/target/ffmpeg-linux"}
case "$prefix" in /*) ;; *) echo "FFMPEG_DIR 必须是绝对路径"; exit 1 ;; esac
commit=989534991c8d2367cceb9754ac572b8dfb6723a6
hash=a6bee51a50591e82561efd448282d839ae0cc6206cede770ab1b1ebd79f0682e
url="https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/$commit"
archive=${FFMPEG_ARCHIVE:-"$PWD/target/ffmpeg-linux-source.tar.gz"}
mkdir -p target "$prefix"
if [ ! -f "$archive" ]; then
    curl -fL --retry 2 "$url" -o "$archive.part"
    printf '%s  %s\n' "$hash" "$archive.part" | sha256sum -c -
    mv "$archive.part" "$archive"
else
    printf '%s  %s\n' "$hash" "$archive" | sha256sum -c -
fi
work=$(mktemp -d "$(dirname "$prefix")/ffmpeg-build.XXXXXX")
tar -xzf "$archive" --strip-components 1 -C "$work"
cd "$work"
./configure --prefix="$prefix" --enable-shared --disable-static \
    --disable-debug --disable-doc --disable-programs --disable-autodetect \
    --disable-everything --disable-gpl --disable-nonfree --disable-network \
    --disable-avdevice --disable-avfilter --enable-swscale --enable-swresample \
    --enable-avutil --enable-avformat --enable-avcodec --enable-pthreads \
    --enable-vaapi --enable-ffnvcodec --enable-nvdec \
    --enable-hwaccel=h264_nvdec,hevc_nvdec,h264_vaapi,hevc_vaapi \
    --enable-decoder=h264,hevc,aac --enable-parser=h264,hevc,aac,aac_latm \
    --enable-demuxer=flv,mov,matroska,mpegts --enable-protocol=file
for codec in H264 HEVC; do
    for backend in NVDEC VAAPI; do
        grep -q "^#define CONFIG_${codec}_${backend}_HWACCEL 1$" config_components.h || {
            echo "未启用 $codec $backend"
            exit 1
        }
    done
done
# 与 macOS 一样，避免将构建机的 SDK 绝对路径写入共享库。
sed -E 's|^(#define FFMPEG_CONFIGURATION ")--prefix=.* --enable-shared |\1--enable-shared |' config.h > config.h.tmp
mv config.h.tmp config.h
make -j "${JOBS:-4}"
make install
notice="$prefix/share/licenses/ffmpeg"
mkdir -p "$notice"
install -m 644 COPYING.LGPLv2.1 LICENSE.md "$builder" "$notice/"
cat > "$notice/SOURCE.txt" <<EOF
Simple Live 动态链接 FFmpeg，许可见 COPYING.LGPLv2.1。
上游源码 $url
发行附件 ffmpeg-linux-source.tar.gz
SHA-256 $hash
源码未修改，仅从生成的配置记录移除本机安装目录。
在项目根目录执行 FFMPEG_ARCHIVE=/path/to/ffmpeg-linux-source.tar.gz sh tools/build-ffmpeg-linux.sh
即可重建。应用加载可执行文件旁 lib/ 目录中的动态库。
EOF
printf 'FFMPEG_DIR=%s\n' "$prefix"
