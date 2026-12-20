# Simple Live 迁移基线

2026-12-20，P0-01。这里的“源码”表示已阅读对应实现，“实测”表示执行过本节所列检查。非目标平台的编译计划和性能数据均不作通过结论。仓库地址和桌面升级路径另见[仓库迁移](repository-migration.md)。

[功率对照](../benchmarks/power.md)提供 B0～B7 的空白记录和同机交错采样汇总。当前缺少同一实体设备上旧、新客户端的校准读数，未给出整机节电百分比。

## 源码和版本

| 对象 | 依据 | 结论 |
| --- | --- | --- |
| Rust 主工作区 | 本机 `main`、标签 `1.0.2` 均指向 [e7644f6](https://github.com/xiaoyaocz/simple_live_desktop/tree/e7644f6f3ed234f23bdd7bf23544dcf0170ae3ea) | 实测。开始时工作区干净，桌面应用、13 个原有库和唯一根锁文件。新增移动绑定后共 15 个成员，默认目标仍只有桌面。 |
| Flutter 功能基线 | [dart_simple_live 的 613574f](https://github.com/xiaoyaocz/dart_simple_live/tree/613574f161cc248c97f25c529400c21a8da500fc) | 源码。TV 版本 [1.6.5+10605](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_tv_app/pubspec.yaml)。手机应用位于该仓库的 `simple_live_app/`。 |
| 本机 Flutter 工作树 | `dev`，`f9bf80ab3d8a1dce2152af1e0c1fc7a949757357`，TV 清单 1.5.5+10505 | 实测。存在本地修改，TV 播放控制器文件为零字节，读取 HEAD 的对应 Git 对象时报告空对象，未能解析上述基线提交。保留原目录。独立归档的调试包已构建，见[旧版 TV 隔离构建](#旧版-tv-隔离构建)。 |

## 功能对照

| 范围 | Flutter 源码 | Rust 与 Android 的检查点 |
| --- | --- | --- |
| 站点和页面 | TV 有推荐、分类、搜索、关注、历史、账号和同步入口，使用 GetX、Hive | 四站业务沿用 `simple_live_sites`，经 UniFFI 在后台请求。TV 的 View 焦点、快速切台、应用退后台与恢复需用遥控器回归。 |
| 播放 | [TV 播放控制器](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_tv_app/lib/modules/live_room/player/player_controller.dart) 使用 media_kit，兼容模式已选 MediaCodec，其他路径有硬解设置 | 桌面经 player-net、player-ffmpeg 和 player-ui 输出，Windows 使用 D3D11，macOS/Linux 各有独立后端。Android 复用网络规则和匿名流句柄，Media3 作为参考。分别采集实际解码器、首帧和丢帧，不能据设置推断硬解已生效。 |
| 互动和重试 | [TV 房间控制器](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_tv_app/lib/modules/live_room/live_room_controller.dart) 处理重试、切台、按消息解析正则及每秒时钟，配合 canvas_danmaku | `simple_live_chat` 按房间建连接，`simple_live_danmaku` 管理过滤、队列和轨道，Android 侧测量与绘制。需对照静止、突发、切台取消和低端设备负载。 |
| 手机和平板 | [Flutter 控制器](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/lib/modules/live_room/player/player_controller.dart) 包含亮度、音量和画中画处理 | [Android 触屏开发版](android-mobile.md)已在模拟器验证旋转、分屏、画中画和听直播。Apple 与 HarmonyOS 平台行为未验证。 |
| 数据与账号 | 旧端 Hive，列表、局域网与备份有历史格式 | `simple_live_store` 统一管理 SQLite，`simple_live_exchange` 和 `simple_live_sync` 保留旧协议。新应用不能直接假定可读旧沙盒。Android 扫码授权默认仅在进程内使用，用户可显式加密保存。真实账号授权和覆盖升级未验证。 |

## 工具与实测

| 环境 | 当前状态 |
| --- | --- |
| Windows x64 | PowerShell 7.7、Visual Studio 2026、Rust/Cargo 1.100.1。仓库的 `tools/prepare-windows.ps1` 已验证本地 FFmpeg SDK、LLVM 和 Windows SDK。 |
| Android | 本机可用 JBR 25.0.2，工程 Gradle 9.6.0、AGP 9.3.1、compileSdk 36、minSdk 24、NDK 28.2.13676358、UniFFI 0.30.0、JNA 5.17.0。已安装 Rust 的 arm64、armv7、x86、x86_64 Android 目标。安装目标不等同于完成链接或启动。 |
| TV 模拟器 | Android Emulator 36.2.12，隔离的 SimpleLiveTV，API 34、x86、1920×1080、320 dpi。另有 API 24 x86、1280×720。详见[TV 回归记录](android-tv.md)，覆盖遥控、播放、弹幕和共享接口。 |
| 触屏模拟器 | Android 15 API 35，x86_64，1080×2340、440 dpi。另用 1280×800、160 dpi 检查平板布局与分屏。 |
| 旧 TV | 本机 FVM 记录 Flutter 3.38.3、Dart 3.10.1。核对到旧应用包名为 `com.xycz.simple_live_tv`。正式升级前核验原签名、已分发的最大 versionCode 与数据迁移。 |
| Apple | [共享工程与播放示例](apple.md)已生成 Swift 绑定并检查 C 头文件。本机未找到 Swift 编译器，未做 Swift 语法检查、Apple 链接或设备验证。 |
| HarmonyOS | 已完成[工具链与依赖盘点](harmonyos.md)，缺少对应 Native SDK 和 Rust 目标标准库，未验证装载。 |

从根目录复核，Windows 先运行 `& ./tools/prepare-windows.ps1`。

```sh
git rev-parse HEAD
cargo metadata --locked --no-deps --format-version 1
cargo tree --locked -p simple_live_desktop --depth 1
cargo tree --locked -p simple_live_ffi --target aarch64-linux-android --depth 1
cargo test --locked --release -p simple_live_ffi -p simple_live_chat
cargo test --locked --release -p simple_live_ffi -p simple_live_sites
cargo clippy --locked --release -p simple_live_ffi -p simple_live_chat --all-targets --all-features -- -D warnings
```

实测桌面树包含 GPUI 和 player-ui。Android 绑定直接依赖 player-net、站点、聊天、弹幕、交换、存储、同步、qrcode 与 UniFFI。主机契约和聊天测试通过，联网测试按默认配置跳过。生成 Kotlin 与 Swift 成功，未在 Apple 设备运行 Swift。低端盒子、四站完整可用性、百次真实切台、同机旧版及系统播放器对照、长稳、外接功率计数据均待采集。记录输入、设备、热状态和时间窗口后再比较。

## 旧版 TV 隔离构建

旧工作树无法使用，因此另取[固定提交的源码归档](https://codeload.github.com/xiaoyaocz/dart_simple_live/zip/613574f161cc248c97f25c529400c21a8da500fc)，只解出 `simple_live_tv_app` 与相邻的 `simple_live_core` 到 `target/flutter-baseline/`。本次下载归档的 SHA-256 为 `F89033BB06740BE3ACFD77CFAABBAB55291A5BBF2C4DF0A149CE5D501DAD954B`。未向旧仓库写入文件。

- 对照工程使用其 `.fvmrc` 中的 Flutter 3.38.3、Dart 3.10.1、JDK 17.0.16、Gradle 8.12、AGP 8.9.1。Flutter 配置、Android 用户目录与 Gradle 写缓存均在隔离目录，使用本地 Pub 包缓存。
- `flutter pub get --offline --enforce-lockfile` 成功，未升级依赖。Android 脚本在配置阶段就会将 release 签名字段强转为字符串，仅在隔离目录的 `android/key.properties` 中给字符串字段留空，未配置发布密钥。
- 首次冷构建时 Kotlin 增量缓存报告 Pub 源码与 Gradle 工程分属不同盘符，八分钟后超时。仅在隔离的 `GRADLE_USER_HOME/gradle.properties` 写入 `org.gradle.workers.max=3`、`kotlin.incremental=false` 和 `kotlin.compiler.execution.strategy=in-process`。
- 复测 `flutter build apk --debug --target-platform android-arm64 --no-pub` 成功，耗时 241.3 秒。输出在隔离工程的 `build/app/outputs/flutter-apk/app-debug.apk`，129,211,696 字节。本次本地调试产物的 SHA-256 为 `7D25D67FC1A2346B57C281F3BDE75C2E3DEF7316920F9A917BBE2E61F81F1722`。
- `aapt dump badging` 确认包名 `com.xycz.simple_live_tv` 和版本 1.6.5+10605。压缩包仅在 `arm64-v8a` 同时包含 `libflutter.so`、`libdart_quickjs.so` 和 `libmpv.so`，其他 ABI 只有部分库。后续[升级验证](android-tv-upgrade.md)仅在独立模拟器安装该 APK，未启动旧版。仍需在独立 ARM64 设备上用同等优化的构建对照，调试包未产生功率或首帧数据。

## Swift 绑定预检

Windows 主机的 `target/debug/simple_live_ffi.dll` 和已编译的 Android x86 `target/i686-linux-android/debug/libsimple_live_ffi.so` 分别输入同版本的 `simple-live-bindgen`。两次生成的三个文件逐一比较 SHA-256，结果一致。生成文件和检查输出留在 `target/android/bridge-check/`。

| 产物 | 作用 |
| --- | --- |
| `simple_live_ffi.swift` | 引入 Foundation，条件导入 `simple_live_ffiFFI`。包含 `contractSample()`、`SiteRequest`、`PlaybackTicket`、`ChatReader` 和平台安全存储回调 `BiliVault`。 |
| `simple_live_ffiFFI.h` | C 声明。以包含该头文件的最小翻译单元运行本机 Clang 的 C11 和 C++17 语法检查，均通过。 |
| `simple_live_ffiFFI.modulemap` | 声明 Clang 模块 `simple_live_ffiFFI`，引用同目录头文件及 Darwin 模块。 |

复测时使用同一次构建的库与生成器。以下命令以已存在的 Windows 调试产物为输入。

```powershell
$out = 'target/android/bridge-check'
& ./target/debug/simple-live-bindgen.exe generate --library ./target/debug/simple_live_ffi.dll --language swift --no-format --metadata-no-deps --out-dir $out
& ./target/debug/simple-live-bindgen.exe generate --library ./target/i686-linux-android/debug/libsimple_live_ffi.so --language swift --no-format --metadata-no-deps --out-dir "$out/android-x86"
Get-ChildItem -LiteralPath $out -File -Filter 'simple_live_ffi*' | ForEach-Object {
    if ((Get-FileHash -LiteralPath $_.FullName).Hash -ne (Get-FileHash -LiteralPath "$out/android-x86/$($_.Name)").Hash) { throw $_.Name }
}
'#include "simple_live_ffiFFI.h"' | clang -I"$out" -std=c11 -fsyntax-only -x c -Werror -
'#include "simple_live_ffiFFI.h"' | clang -I"$out" -std=c++17 -fsyntax-only -x c++ -Werror -
```

离线检查 `cargo tree --frozen -p simple_live_ffi --target aarch64-apple-ios -e normal` 和 `aarch64-apple-ios-sim` 两个目标，未见 GPUI、player-ui 或桌面密钥环。后续在 Mac 上分别链接真机与模拟器静态库，显式加载模块映射，运行同一个 `contractSample()` 并接入 Keychain。WebDAV 凭据仍需独立平台适配，不能复用站点登录保存项。

## TV 账号测试边界

Android 的“保存登录”将站点层已有的账号 ID 和凭据封装加密后，写入应用私有的 `noBackupFilesDir`。使用 [Android Keystore](https://developer.android.com/privacy-and-security/keystore) 管理设备内密钥，按 [Android 加密参考](https://developer.android.com/privacy-and-security/cryptography) 使用 AES-GCM。每次写入使用新的 IV 和 [AtomicFile](https://developer.android.com/reference/android/util/AtomicFile)。用户主动恢复时，Rust 仍通过原站核验身份，完成验证且页面仍有效才能接收会话。退出仅撤销当前会话，确认删除才清理保存项并退出。测试仅使用独立别名和合成数据，不读取本机真实账号。
