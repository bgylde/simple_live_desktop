#!/bin/sh
# 仅使用新的会话总线和临时默认密钥环。Ubuntu 需要 dbus、libglib2.0-bin、
# gnome-keyring 和 libsecret-tools，无需图形桌面或真实账号。
set -eu
[ "$(uname -s)" = Linux ] || { echo "请在 Linux 上运行"; exit 1; }
cd "$(dirname "$0")/.."
for tool in dbus-daemon gnome-keyring-daemon gdbus secret-tool cargo; do
    command -v "$tool" >/dev/null || { echo "未找到 $tool"; exit 1; }
done

umask 077
target=${CARGO_TARGET_DIR:-"$PWD/target"}
mkdir -p "$target"
target=$(cd "$target" && pwd -P)
case "$target" in
    *','*|*';'*|*'%'*|*'='*) echo "请将 CARGO_TARGET_DIR 设为不含 D-Bus 地址分隔符的路径"; exit 1 ;;
esac
dir=$(mktemp -d "$target/live-keyring.XXXXXXXX")
ring=''
bus=''
cleanup() {
    if [ -n "$ring" ]; then kill "$ring" 2>/dev/null || :; fi
    if [ -n "$bus" ]; then kill "$bus" 2>/dev/null || :; fi
    wait
    case "$dir" in "$target"/live-keyring.????????) rm -rf -- "$dir" ;; esac
}
trap cleanup EXIT
trap 'exit 1' INT HUP TERM

export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}" RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
unset DISPLAY WAYLAND_DISPLAY GNOME_KEYRING_CONTROL DBUS_STARTER_ADDRESS DBUS_STARTER_BUS_TYPE
export HOME="$dir" TMPDIR="$dir" XDG_RUNTIME_DIR="$dir" LC_ALL=C.UTF-8
export XDG_DATA_HOME="$dir/data" XDG_CONFIG_HOME="$dir/config" XDG_CACHE_HOME="$dir/cache"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$dir/bus"
dbus-daemon --session --nofork --address="$DBUS_SESSION_BUS_ADDRESS" &
bus=$!
while [ ! -S "$dir/bus" ]; do kill -0 "$bus"; sleep 0.05; done
head -c 32 /dev/urandom | base64 | gnome-keyring-daemon --foreground --unlock \
    --components=secrets --control-directory="$dir/keyring" >/dev/null &
ring=$!
gdbus wait --session --timeout 8 org.freedesktop.secrets
kill -0 "$ring"
export SIMPLE_LIVE_TEST_KEYRING="$dir"
cargo test --locked --release --lib -p simple_live_sites -p simple_live_sync \
    isolated_linux_keyring -- --ignored
