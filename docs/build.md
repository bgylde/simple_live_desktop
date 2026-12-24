# 构建与发布

从包含 `Cargo.toml` 的仓库根目录执行命令。工作区使用 [rustup](https://rustup.rs/) 和 [rust-toolchain.toml](../rust-toolchain.toml) 中的 Rust 版本。首次构建需要联网下载工具链、Cargo 依赖和 FFmpeg 源码。版本号由根目录的 `[workspace.package].version` 统一管理。

[Android 手机与 TV](android.md) 共用独立的 Gradle 工程，[iOS 应用](ios.md) 使用原生 SwiftUI 与 XcodeGen 工程，均由同一根工作区生成共享库。下文的安装与发布流程适用于桌面版。

## Windows x64

准备 PowerShell 7.2 或更新版本、Visual Studio 的“使用 C++ 的桌面开发”、MSVC x64、Windows SDK 和 C++ Clang 工具。若单独安装 LLVM，可将 `LIBCLANG_PATH` 设为同时含有 `libclang.dll` 与 `clang.exe` 的目录。

在 [MSYS2](https://www.msys2.org/) 的 MINGW64 终端准备构建工具。

```sh
pacman -Syu
pacman -S --needed mingw-w64-x86_64-gcc mingw-w64-x86_64-binutils mingw-w64-x86_64-winpthreads bsdtar
```

若更新需要重启终端，请按 MSYS2 提示完成剩余更新。回到仓库根目录，在 PowerShell 中构建。

```powershell
# 首次构建精简 SDK，默认 MSYS2 位于 C:\msys64
& ./tools/build-ffmpeg-minimal.ps1

# 每次打开新终端后配置当前会话
& ./tools/prepare-windows.ps1
cargo run --release --locked
```

可用 `-MsysRoot` 指定其他安装位置。SDK 保存在 `target/ffmpeg-windows/sdk`，日常开发可重复使用。重建时可用 `-WorkDir` 指定新目录，随后向 `prepare-windows.ps1` 传入 `-Sdk 新目录/sdk`。配置与源码校验详见 [FFmpeg 重建说明](../tools/build-ffmpeg-minimal.md)。

### 安装包和便携版

另需 Python 3.11+、Visual C++ 可再发行文件及 Inno Setup 6.3+。在已经运行 `prepare-windows.ps1` 的 PowerShell 中执行以下命令。

```powershell
rustup component add rust-docs
cargo fetch --locked
cargo test --workspace --release --locked --offline
cargo build --release --locked --offline -p simple_live_desktop
& ./tools/package-windows.ps1
```

默认输出到 `target/packages/windows-*/dist/`。可用 `-IsccPath` 指定 `ISCC.exe`，或用 `-SkipInstaller` 只制作便携版与源码附件。使用 `-OutputDir` 时需要指定尚不存在的目录。

安装版和便携版共用同一套文件。启动器 `Simple Live.exe` 校验主程序与 DLL。命令行调试、查看完整错误或测试兼容的动态库时，可在应用目录中运行 `& '.\Simple Live CLI.exe' --help`。仅复制单个 EXE 无法启动客户端。

## 应用图标

[主图标](../crates/player-ui/assets/simple_live_desktop.svg) 使用透明底，供 README、Windows 标题栏、程序和安装器使用。[macOS 图标](../crates/player-ui/assets/simple_live_desktop_macos.svg) 引用同一份主图标，另加白色圆角底。

修改任一 SVG 后，从仓库根目录执行 `cargo run --locked --release -p simple_live_fluent --example build-icons`，将生成的三张 PNG 和多尺寸 ICO 一并提交。标题栏使用 64 像素 PNG，README 使用 1024 像素透明底 PNG。macOS 打包脚本从 1024 像素的 `simple_live_desktop_macos.png` 生成应用包内的 ICNS。

Android 手机和 TV 共用透明底的 [logo.png](../apps/android/shared/src/main/res/drawable-nodpi/logo.png)，重新生成后用 `simple_live_desktop.png` 更新。Android 7 手机上将 `crates/player-ui/assets/simple_live_desktop_macos.png` 同步到[手机启动图标](../apps/android/app-mobile/src/main/res/mipmap-nodpi/ic_launcher.png)。Android 7 的 [TV 启动图标](../apps/android/app-tv/src/main/res/mipmap-anydpi/ic_launcher.xml)将标志居中放在铺满画布的白色圆角底上，避免桌面图标因透明外边距缩小。Android 8 及以上共用[自适应图标](../apps/android/shared/src/main/res/mipmap-anydpi-v26/ic_launcher.xml)，外形由[系统启动器](https://developer.android.com/develop/ui/compose/system/icon_design_adaptive)决定。应用内标志和电视横幅仍使用透明底图。

## macOS · Apple Silicon

安装完整 Xcode 并完成首次启动，确认 `xcode-select -p` 指向其开发目录。准备 rustup 与 Python 3.11+。在终端中执行以下命令。

```sh
export LIBCLANG_PATH="$(xcode-select -p)/Toolchains/XcodeDefault.xctoolchain/usr/lib"
export FFMPEG_DIR="$PWD/target/ffmpeg-macos-$(uname -m)"
sh tools/build-ffmpeg-macos.sh
cargo run --locked --release
```

日常开发可复用 SDK，新终端需重新导出两个环境变量。制作 DMG 时可直接运行下列命令，脚本会准备 FFmpeg、执行工作区测试、收集许可、签名、生成并重新挂载磁盘映像进行检查。

```sh
rustup component add rust-docs
sh tools/release-macos.sh
```

输出位于 `target/packages/`。默认使用本机临时签名，未接入 Developer ID 或 Apple 公证。当前 GitHub 工作流只生成 Apple Silicon 的 macOS 安装包。

## Linux x86_64

Linux 版使用 GPUI 的 Wayland 或 X11 后端，音频连接 PulseAudio 或 PipeWire 的 PulseAudio 兼容服务。桌面环境需要安装中文字体。以下以 Ubuntu 24.04 为例，适用于原生 Ubuntu 和 Windows 上已启用 WSLg 的 WSL2 Ubuntu。请在 Linux 终端中操作。

### 使用安装包

在仅包含本次下载的目录中，运行 `sudo apt install ./simple_live_desktop-*-linux-x64.deb` 后可在应用菜单中找到 Simple Live，终端命令为 `simple_live_desktop`。便携版可用 `tar -xzf simple_live_desktop-*-linux-x64.tar.gz` 解压，再运行 `./simple_live_desktop/simple_live_desktop`。两种包都自带私有 FFmpeg 库。保留便携版的 `lib/` 目录，无需自行设置 `LD_LIBRARY_PATH`。

发行构建以 Ubuntu 24.04 的 glibc 和 OpenSSL 3 为基线。较旧系统可以尝试从源码构建。便携包依赖系统的 libpulse、libva、字体、Wayland 和 X11 客户端库以及 Vulkan 或 OpenGL 图形驱动。依赖列表见[打包脚本](../tools/package-linux.sh)内的 `Depends`。

### 从源码构建

```sh
sudo apt update
sudo apt install build-essential pkg-config curl ca-certificates clang llvm libclang-dev nasm libssl-dev \
    libva-dev libffmpeg-nvenc-dev libpulse-dev libfontconfig1-dev libfreetype-dev \
    libwayland-dev libxcb1-dev libxkbcommon-dev libxkbcommon-x11-dev \
    libegl1 libgl1-mesa-dri libvulkan1 mesa-vulkan-drivers fonts-noto-cjk libwebkit2gtk-4.1-dev
```

安装 [rustup](https://rustup.rs/) 后从仓库根目录构建。脚本校验与其他平台同一版本的 FFmpeg 源码，构建包含 libswscale、NVDEC 和 VA-API 的共享库。构建不需要连接显卡，运行时硬解依赖主机的驱动和设备权限。

```sh
export FFMPEG_DIR="$PWD/target/ffmpeg-linux"
export LIBCLANG_PATH="$(llvm-config --libdir)"
export LD_LIBRARY_PATH="$FFMPEG_DIR/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
sh tools/build-ffmpeg-linux.sh
cargo build --locked --release --workspace
cargo run --locked --release -- --offline --data-dir target/test-profile
```

新终端中重新执行三个 `export` 即可复用 SDK。若没有 `llvm-config`，可直接将 `LIBCLANG_PATH` 设为包含 `libclang.so` 的目录，例如 `/usr/lib/llvm-18/lib`。也可以用 `FFMPEG_ARCHIVE` 指定已下载的同一份源代码归档。运行时要能找到与构建头文件版本匹配的动态库。

### 在 WSL2 中运行

在 WSL2 中建议将仓库或至少编译缓存放在 Linux 文件系统中。Windows 挂载目录中的工作区可在上述构建步骤前设置 `CARGO_TARGET_DIR="$HOME/.cache/simple_live_desktop/target/build"` 并导出，`FFMPEG_DIR` 同样可以指向 Linux 文件系统中的绝对路径。

如果默认窗口使用 `llvmpipe`，在具备 `/dev/dxg` 和 Mesa D3D12 的 WSLg 上可对单个进程尝试 X11 加速。双显卡可将 `NVIDIA` 换成 `AMD`，此变量只选择 Mesa 的渲染设备。原生 Linux 通常无需指定这些变量。

```sh
env -u WAYLAND_DISPLAY GALLIUM_DRIVER=d3d12 MESA_D3D12_DEFAULT_ADAPTER_NAME=NVIDIA \
    cargo run --locked --release -- --offline --data-dir target/test-profile
```

WSLg 刚启动或音频通道中断时，播放器会自动尝试重连并跳过已过时的音频。退出时 `audio_failed` 为真表示当时仍无可用音频。以下静音测试检查输出时钟、暂停恢复、连续断开、流停读和取消，无需媒体文件。

```sh
cargo test --locked --release -p player-ui --lib playback::audio::tests -- --ignored
```

### 播放验证

使用本地 H.264 或 HEVC Main 8 位 4:2:0 文件，带 AAC 音轨时可一并检查声音。以下示例假定文件位于 `target/fixtures/video.mp4`。

```sh
export SIMPLE_LIVE_DESKTOP_LINUX_FIXTURE="$PWD/target/fixtures/video.mp4"
cargo run --locked --release -p player-ui --bin player-demo -- \
    --input "$SIMPLE_LIVE_DESKTOP_LINUX_FIXTURE" --decoder auto --muted --seconds 10
cargo test --locked --release -p player-ffmpeg fixture_linux_hardware -- --ignored --nocapture
```

按 I 查看解码器、渲染设备和跳帧数，空格暂停或恢复，F 切换全屏，T 切换紧凑小窗，Esc 返回，Ctrl+W 关闭窗口。小窗是否置顶由窗口管理器控制。自动模式会先尝试 NVDEC 和 VA-API，硬解不可用时可回退软件解码。`--decoder hardware` 要求硬解成功，`--decoder software` 强制软解。VA-API 需要能访问 DRM 渲染节点和匹配的驱动。解码器将硬解帧回读至内存，swscale 直接将 NV12 缩放并转成 BGRA，再由 GPUI 合成视频与弹幕。退出时检查 `decoder`、`hardware_frames`、`gpu`、`software_renderer` 和 `submitted_frames`，分别确认解码与窗口渲染路径。

### 打包与离线验收

在上述依赖基础上，准备 Python 3.11 或更新版本、Rust 标准库许可和打包工具。脚本会构建 FFmpeg，测试工作区，构建默认特性的客户端，在副本中写入相对动态库路径，验证两种成品，并将包、FFmpeg 源码及 SHA-256 校验文件写入 `target/packages/`。可设置 `FFMPEG_ARCHIVE` 复用源码归档。只想重新打包已构建的同版本程序和 SDK 时，运行 `sh tools/package-linux.sh`。

```sh
sudo apt install python3 binutils dpkg gzip patchelf desktop-file-utils
rustup component add rust-docs
sh tools/release-linux.sh
```

下列检查使用隔离的 D-Bus 和临时密钥环，并在虚拟 X11 桌面上分别从两种包启动客户端，播放合成视频、暂停恢复、打开信息面板、返回目录及关闭。测试不连接直播站点，无需登录。使用系统 Python 以加载 Ubuntu 的 Xlib 模块。

```sh
sudo apt install dbus libglib2.0-bin gnome-keyring libsecret-tools xvfb xauth xdotool python3-xlib ffmpeg
sh tools/check-linux-keyring.sh
xvfb-run -a -s '-noreset -screen 0 1600x900x24' /usr/bin/python3 -I -B tools/check-linux-player.py
```

### 本地数据与凭据

默认数据目录为 `$XDG_DATA_HOME/simple_live_desktop`。若该变量为空或使用相对路径，则回退到 `~/.local/share/simple_live_desktop`。测试时可指定独立的 `--data-dir`。

保存登录和使用 WebDAV 系统凭据需要会话 D-Bus、Secret Service 及已解锁的默认密钥环。各平台账号凭据通过 AES-256-GCM 密封文件存于数据目录 `accounts/*.sealed`，默认密钥环仅保存 1 把 32 字节主密钥。缺少密钥环时仍可完成本次会话登录，退出后不持久保存。WebDAV 可使用 `libsecret-tools` 提供的 `secret-tool`，将下方示例的服务名替换为界面复制的凭据名称，再按提示输入密码。每个 HTTPS 来源只保留一条凭据。

```sh
secret-tool store --label='Simple Live WebDAV' \
    service 'simple_live_desktop/WebDAV/https://dav.example' username '用户名'
```

## 测试与本地数据

```sh
cargo fmt --all --check
cargo test --locked --release --workspace
cargo clippy --locked --release --workspace --all-targets --all-features -- -D warnings
cargo run --locked --release -p player-ui --bin player-demo -- --self-test
cargo run --locked --release -- --offline --data-dir target/test-profile
```

- Windows 打包后可执行 `python -I -B -X utf8 tools/check-uwp-settings.py --demo "target/windows-release/files/Simple Live CLI.exe"`，将路径替换为实际打包目录，验证合成设置快照的预览、提交和拒绝行为。
- 在 PATH 里另有支持 AAC 编码的 `ffmpeg` 命令时，可运行 `python -I -B -X utf8 tools/check-aac-resume.py`，脚本会用合成音频验证恢复播放。
- 默认测试不需要旧仓库。少数标有 `#[ignore]` 的旧版互通测试还需要本地 UWP x64 构建，运行时将 `SIMPLE_LIVE_DESKTOP_UWP_DIR` 指向原 UWP 项目目录。媒体样本测试约定从 `target/fixtures/` 读取输入。
- 客户端默认在 Windows 的 `%LOCALAPPDATA%\simple_live_desktop` 或 macOS 的 `~/Library/Application Support/simple_live_desktop` 存储 `simple_live_desktop.sqlite3`。旧版 Rust 开发目录和系统凭据不会自动迁移。可先从旧版本导出列表，再在新版导入。

## 发布流程

[发布工作流](../.github/workflows/release.yml) 使用 `workflow_dispatch` 作为统一入口，不再响应标签推送。日常分支推送和拉取请求不会触发发布。Windows、macOS、Linux、Android（手机/TV）、iOS 和 [HarmonyOS](harmonyos.md) 通过[可复用工作流](../.github/workflows/)并行构建，发布逻辑由 [tools/release.py](../tools/release.py) 校验与生成。

1. 修改根 [Cargo.toml](../Cargo.toml) 的 `[workspace.package].version`，运行 `cargo check`（或 `cargo metadata`）更新本地包的锁文件版本。若本次包含 Android 正式包，按需在 [gradle.properties](../apps/android/gradle.properties) 递增对应应用的 `simpleLiveMobileVersionCode` 或 `simpleLiveTvVersionCode`。若包含 iOS 包，同步更新 [apps/ios/project.yml](../apps/ios/project.yml) 与 `project.pbxproj` 中的 `MARKETING_VERSION` 并递增 `CURRENT_PROJECT_VERSION`。若包含鸿蒙包，同步更新 [AppScope/app.json5](../apps/harmonyos/AppScope/app.json5) 中的 `versionName` 并递增 `versionCode`。检查 `Cargo.lock` 及依赖许可变动并完成测试。
2. 确认准备发行的提交已推送至目标仓库，仓库已启用 GitHub Actions 并允许发布任务使用 `contents: write`（构建任务仅需只读权限）。发布 Android 前需配置 [Android 签名 Secrets](android.md#本地正式签名与-ci-发布)（CI 通过环境变量注入，不写入仓库文件）。iOS 和 HarmonyOS 分别输出未签名 IPA 和 HAP，无需证书 Secrets。
3. 在 GitHub Actions 的 **Run workflow** 中选择目标分支（通常为 `main`），填写版本号（正式版如 `1.1.0`，预发布如 `1.1.0-beta.1`）和更新说明，勾选本次需要构建的平台。正式发布前建议先勾选 `dry_run` 试跑全部所选平台，核验产物、Release 正文与清单预览而不写入标签/Release/`updates` 分支；确认无误后取消 `dry_run` 正式发布。预发布勾选 `prerelease`（只更新 `updates` 分支的 `beta.json`）；旧版过渡期内局部正式发布可取消勾选 `mark_latest`（使用 `--latest=false`）。

各平台全部通过后，发布任务在同一固定提交上校验产物与 SHA-256、创建 Release 草稿、合并对应渠道清单并生成包含全平台下载表的正文，核对远端附件均为 `uploaded` 且大小非零后再公开 Release 并推送 `updates` 分支。若清单写入失败，保留原清单，核对同一标签与附件后重跑发布阶段即可。

### 发布前复核

- 检查安装包内的 `licenses/review.json` 和 `licenses/rust/review.json`。工具按 Cargo 的运行依赖收集许可，部分上游包只提供声明或引用其他项目的文本，需结合实际构建检查。
- 保留 GPL 正文、第三方声明、FFmpeg 重建脚本与对应源码。Windows 还需核对使用的 MSVC 可再发行文件。macOS 的 FFmpeg 构建补丁在 `tools/build-ffmpeg-macos.sh` 中。
- 用户可在 Windows 用 `Get-FileHash -Algorithm SHA256 -LiteralPath <文件>` 核对附件，或在 macOS 下载同名校验文件后运行 `shasum -a 256 -c <文件>.sha256`。校验值用于检查文件是否完整。
