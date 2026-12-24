# 鸿蒙客户端构建与校验

[鸿蒙工程](../apps/harmonyos/) 使用 ArkTS 和 C++ NDK，通过 [Rust 桥接层](../crates/simple_live_ohos/) 复用共享核心。编译 SDK 为 26.0.1，最低兼容 HarmonyOS 5.0.0（API 12）。

## 环境准备

- 安装 Python 3.11 或更高版本、[仓库指定的 Rust 工具链](../rust-toolchain.toml) 和 HarmonyOS Command Line Tools。
- 将命令行工具的 `bin` 目录加入 `PATH`，确保能运行 `hvigorw` 和 `ohpm`。将 `DEVECO_SDK_HOME` 指向 SDK 目录，`OHOS_NDK_HOME` 指向其下的 `default/openharmony/native`。
- 安装两个 Rust 目标，分别在 Cargo 配置中设置对应的 NDK Clang 链接器和 C/C++ 交叉编译工具。Clang 需要指定对应的 OHOS 目标和 NDK 的 `sysroot`。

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
