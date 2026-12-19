#!/usr/bin/env bash
# Launched by build-ffmpeg-minimal.ps1 in an isolated staging directory.
set -euo pipefail
export PATH="$PWD/tools/usr/bin:$PWD/tools/mingw64/bin:/mingw64/bin:/usr/bin"
export LC_ALL=C
export REVISION=n8.1.4-42-g989534991c
export SOURCE_DATE_EPOCH=1796498739
export TMPDIR="$PWD/tmp"
mkdir -p "$TMPDIR" build
cd build
options=(
    --prefix=../sdk
    --target-os=mingw32 --arch=x86_64 --cc=gcc
    --enable-shared --disable-static --disable-debug --disable-doc --disable-programs
    --disable-autodetect --disable-everything --disable-gpl --disable-nonfree
    --disable-avdevice --disable-avfilter --disable-swscale
    --enable-avutil --enable-avformat --enable-avcodec --enable-swresample
    --disable-pthreads --enable-w32threads --enable-x86asm --x86asmexe=nasm
    --enable-d3d11va --enable-hwaccel=h264_d3d11va,h264_d3d11va2,hevc_d3d11va,hevc_d3d11va2
    --enable-decoder=h264,hevc,aac --enable-parser=h264,hevc,aac,aac_latm
    --enable-demuxer=flv,mov,matroska,mpegts --enable-bsf=aac_adtstoasc,h264_mp4toannexb,hevc_mp4toannexb
    --enable-network --enable-schannel --enable-protocol=file,http,https,tcp,tls
    "--extra-ldflags=-static-libgcc -Wl,--no-insert-timestamp"
)
printf '%s\n' "${options[@]}" > ../configure-options.txt
../src/configure "${options[@]}" 2>&1 | tee ../configure.log
# MinGW provides clock_gettime64 and nanosleep64 via winpthreads, even with
# FFmpeg's native Win32 threads. Keep those helpers inside avutil.
# Apply via make, since configure embeds its own options in av*_configuration().
# GCC expands __FILE__ using the native absolute source path on MSYS2.
flags=("ECFLAGS=-ffile-prefix-map=$(cygpath -am ../src)=ffmpeg" EXTRALIBS=-l:libwinpthread.a)
make -j"$1" "${flags[@]}" 2>&1 | tee ../make.log
make -j"$1" "${flags[@]}" install 2>&1 | tee ../install.log
