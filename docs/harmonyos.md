# 鸿蒙客户端构建与校验

[鸿蒙工程](../apps/harmonyos/) 使用 ArkTS 和 C++ NDK，通过 [Rust 桥接层](../crates/simple_live_ohos/) 复用共享核心。编译 SDK 为 26.0.1，最低兼容 HarmonyOS 5.0.0（API 12）。

## 环境准备

- 安装 Python 3.11 或更高版本、[仓库指定的 Rust 工具链](../rust-toolchain.toml) 和 HarmonyOS Command Line Tools。
- 将命令行工具的 `bin` 目录加入 `PATH`，确保能运行 `hvigorw` 和 `ohpm`。将 `DEVECO_SDK_HOME` 指向 SDK 目录，`OHOS_NDK_HOME` 指向其下的 `default/openharmony/native`。
- 安装两个 Rust 目标。Windows 可在当前 PowerShell 会话中运行 `& ./tools/harmonyos/setup-windows.ps1 -CommandLineTools 'D:\command-line-tools'` 设置工具路径和交叉编译环境。其他系统请为两个目标分别配置 NDK Clang 链接器和 C/C++ 交叉编译工具，并指定对应的 OHOS 目标和 NDK 的 `sysroot`。

```sh
rustup target add aarch64-unknown-linux-ohos x86_64-unknown-linux-ohos
```

## 构建与校验

在仓库根目录运行以下命令。构建脚本会编译两个架构的 Rust 动态库，收集许可文件，并调用 Hvigor 打包。

```sh
python -X utf8 tools/harmonyos/build.py --mode release --abis arm64-v8a,x86_64
python -X utf8 tools/harmonyos/verify.py --hap target/harmonyos/dist/simple_live-1.1.0-harmonyos-universal-release.hap --expected-version 1.1.0 --abis arm64-v8a,x86_64
```

校验时将文件名和 `--expected-version` 中的版本替换为当前版本。使用 `--mode debug` 可构建调试包。未签名 HAP 输出到 `target/harmonyos/dist/`，安装前需签名。

## GitHub Actions 发布

在[统一发布工作流](../.github/workflows/release.yml)中勾选 `harmonyos`。仅构建和检查时同时勾选 `dry_run`，从本次运行的 `packages-harmonyos` 下载产物。正式发布只上传 `simple_live-{版本}-harmonyos-nosign.hap` 和对应的 `.sha256`，无需签名密钥。

[构建工作流](../.github/workflows/build-harmonyos.yml) 在 Windows 2025 上使用 [HarmonyOS Command Line Tools](https://developer.huawei.com/consumer/cn/doc/HarmonyOS-Guides/ide-commandline-get/) 26.0.1.450。工作流从[固定版本镜像](https://github.com/ErBWs/ohos-sdk/releases/tag/26.0.1.450)获取分卷，合并后用仓库固定的华为原始 ZIP 摘要校验。升级时需同步核对 SDK、工具版本和 SHA-256。

发布前将 [AppScope/app.json5](../apps/harmonyos/AppScope/app.json5) 的 `versionName` 与工作区版本对齐，按发布渠道递增 `versionCode`。预发布后缀由构建参数 `--version` 注入。校验器检查包名、版本、Release 模式、未签名状态、两个架构的原生库、许可、提交号和锁文件。更新清单使用 `platforms.harmonyos.assets.universal`。
