#!/bin/sh
# 在 Linux 原生工具链构建和验证 .deb 与便携包，不发布。
set -eu
[ "$(uname -s)-$(uname -m)" = Linux-x86_64 ] || { echo '请在 x86_64 Linux 上执行' >&2; exit 1; }
[ "$#" -eq 0 ] || { echo '用法 sh tools/release-linux.sh' >&2; exit 2; }
cd "$(dirname "$0")/.."
for tool in cargo rustc python3 patchelf dpkg-deb desktop-file-validate readelf strip; do
    command -v "$tool" >/dev/null || { echo "缺少 $tool" >&2; exit 1; }
done
python3 -I -c 'import tomllib' || { echo '需要 Python 3.11 或更新版本' >&2; exit 1; }
test -s "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" ||
    { echo '请执行 rustup component add rust-docs' >&2; exit 1; }
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
export FFMPEG_DIR="${FFMPEG_DIR:-$PWD/target/ffmpeg-linux}"
export FFMPEG_ARCHIVE="${FFMPEG_ARCHIVE:-$PWD/target/ffmpeg-linux-source.tar.gz}"
export LIBCLANG_PATH="${LIBCLANG_PATH:-$(llvm-config --libdir)}"
export LD_LIBRARY_PATH="$FFMPEG_DIR/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
cargo fetch --locked
sh tools/build-ffmpeg-linux.sh
if [ "${SIMPLE_LIVE_DESKTOP_VERIFY:-1}" = 1 ]; then
    cargo test --locked --release --workspace --no-fail-fast
    if [ -n "${SIMPLE_LIVE_DESKTOP_LINUX_FIXTURE:-}" ]; then
        cargo test --locked --release -p player-ffmpeg --lib fixture_linux_hardware -- --ignored --nocapture
    fi
fi
cargo build --locked --release -p simple_live_desktop
sh tools/package-linux.sh
