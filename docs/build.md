# 构建与发布

从包含 `Cargo.toml` 的仓库根目录执行命令。工作区使用 [rustup](https://rustup.rs/) 和 [rust-toolchain.toml](../rust-toolchain.toml) 中的 Rust 版本。首次构建需要联网下载工具链、Cargo 依赖和 FFmpeg 源码。版本号由根目录的 `[workspace.package].version` 统一管理。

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

## 通过标签发布

[发布工作流](../.github/workflows/release.yml) 只响应推送的数字版本标签，例如 `1.0.0`。也兼容带 `v` 前缀的标签，同一版本只推送一种写法。日常分支推送和拉取请求不会触发发布。

1. 修改工作区版本，运行 `cargo check` 更新本地包的锁文件版本。检查 `Cargo.lock` 及依赖许可变动，完成测试。
2. 确认准备发行的提交已推送至目标仓库，仓库已启用 GitHub Actions，并允许发布任务使用 `contents: write`。构建任务只需要只读权限。
3. 在该提交上创建并推送同名版本标签。以下示例对应工作区版本 `1.0.0`，会触发公开发布。

```sh
git tag -a 1.0.0 -m "Simple Live 1.0.0"
git push origin 1.0.0
```

Windows 和 macOS 分别构建、测试并上传暂存附件。两端全部成功后，发布任务在 Linux 上校验安装包、便携 ZIP 和两份 FFmpeg 源码归档，再用 GitHub CLI 生成发布说明并创建 Release。标签与工作区版本不一致时，工作流会在编译前失败。

### 发布前复核

- 检查安装包内的 `licenses/review.json` 和 `licenses/rust/review.json`。工具按 Cargo 的运行依赖收集许可，部分上游包只提供声明或引用其他项目的文本，需结合实际构建检查。
- 保留 GPL 正文、第三方声明、FFmpeg 重建脚本与对应源码。Windows 还需核对使用的 MSVC 可再发行文件。macOS 的 FFmpeg 构建补丁在 `tools/build-ffmpeg-macos.sh` 中。
- 用户可在 Windows 用 `Get-FileHash -Algorithm SHA256 -LiteralPath <文件>` 核对附件，或在 macOS 下载同名校验文件后运行 `shasum -a 256 -c <文件>.sha256`。校验值用于检查文件是否完整。
