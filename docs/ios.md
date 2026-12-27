# Simple Live iOS（iPhone / iPad / iPhone Duo）

iOS 工程位于 [apps/ios/](../apps/ios/)，使用纯原生 SwiftUI 与 Apple 媒体框架（零第三方 Swift 依赖），通过 UniFFI 复用根 Rust 工作区中的站点解析、账号、弹幕排版与过滤、FLV 解封装、SQLite 存储及同步能力。

## 模块与标识

- **应用标识**：Release `com.simple-live.app`（Debug `com.simple-live.app.debug`），最低部署目标 **iOS 17.0**，使用最新 iOS SDK 编译以原生启用 iPad 多任务与 iPhone Duo 动态缩放。
- **版本号**：`MARKETING_VERSION` 同步根目录 [Cargo.toml](../Cargo.toml) 的 `[workspace.package].version`（`apps/ios/project.yml` 与 `project.pbxproj` 保持一致），`CURRENT_PROJECT_VERSION` 独立递增（当前 `10100`，与 Android 版本码对齐），并由 [tools/release.py](../tools/release.py) 在发布前核验。
- **原生桥接**：[tools/ios/native.py](../tools/ios/native.py) 编译 `aarch64-apple-ios` 与 `aarch64-apple-ios-sim`（可选 `x86_64-apple-ios`）静态库，生成 `target/ios/SimpleLiveFFI.xcframework` 及 `target/ios/generated/SimpleLiveFFI.swift`。
- **随包许可**：[tools/ios/notices.py](../tools/ios/notices.py) 离线收集 Rust 运行依赖声明、根目录 `LICENSE` 与 `THIRD_PARTY_NOTICES.md`。
- **调试样片**：[tools/ios/fixtures.py](../tools/ios/fixtures.py) 仅在 Debug 构建阶段将合成 FLV / MPEG-TS 样本拷入 App Bundle；Release 包不包含任何媒体样片。

## 环境要求（macOS）

- Apple Silicon Mac 与完整 Xcode（建议 Xcode 27.1+ / iOS 27.1+ SDK 以支持 iPhone Duo API，首次安装后需执行 `sudo xcodebuild -runFirstLaunch` 与 `sudo xcodebuild -license accept`）
- [rust-toolchain.toml](../rust-toolchain.toml) 固定的 Rust 工具链及 iOS 目标：`aarch64-apple-ios`、`aarch64-apple-ios-sim`（可选 `x86_64-apple-ios`）
- `xcodegen`、`python3`（3.11+，用于许可收集脚本）、`ffmpeg`（仅 Debug 调试样片需要）

## 构建与测试

从仓库根目录在 macOS 终端执行：

```sh
rustup target add aarch64-apple-ios aarch64-apple-ios-sim
sh tools/ios/build.sh --profile debug --test
```

仅构建 Release 真机包并输出未签名侧载 IPA（`simple_live-{version}-ios-nosign.ipa`）：

```sh
sh tools/ios/build.sh --profile release --targets device --require-docs \
  --version 1.1.0 --ipa target/ios-dist/simple_live-1.1.0-ios-nosign.ipa
python3 -X utf8 tools/ios/verify.py \
  --ipa target/ios-dist/simple_live-1.1.0-ios-nosign.ipa \
  --expected-version 1.1.0 --require-unsigned --require-build-info
```

离线校验工具单测可在任意系统（Windows/Linux/macOS）直接运行：`python3 -B -X utf8 tools/ios/test_verify.py`。GitHub Actions 通过 [.github/workflows/build-ios.yml](../.github/workflows/build-ios.yml)（固定 `macos-15` runner）构建并校验未签名 IPA，供统一发布工作流收集发布。

生成产物与 XCFramework 均位于 `target/ios/`，不提交进 Git。

## 功能与架构要点

- **iPhone / iPad / iPhone Duo 适配**：不依赖 `userInterfaceIdiom` 或 `UIScreen.main.bounds`，也不设置 `UIRequiresFullScreen`。在 iPad 和 iPhone Duo 展开内屏下启用自适应侧边栏导航、「我的」双栏主从视图与左右分栏播放页；在 iOS 27.1+ 上通过 `GeometryProxy.reservedRegions(kind: .division)` 与 `ArrangementView` 动态避让折痕（书本态左右分屏、桌面态上下分屏），相关代码由显式编译宏 `SIMPLE_LIVE_IOS_27_1_SDK` 守卫，确保在未包含 iOS 27.1 SDK 的 Xcode 16 / Xcode 26 环境下仍可正常编译。
- **原生媒体播放**：FLV 经 Rust `FlvDemuxer` 解封装，HLS 的 MPEG-TS / fMP4 由原生 Swift 增量解封装，通过 `AVSampleBufferDisplayLayer` + `AVSampleBufferAudioRenderer` + `AVSampleBufferRenderSynchronizer` 渲染，支持全屏/旋转/折叠过程复用同一视频层、原生画中画（PiP）、后台听直播（`MPNowPlayingInfoCenter` / `MPRemoteCommandCenter`）、VideoToolbox 单帧截图与故障自动恢复（重试、换线、降档、过期刷新）。
- **弹幕与聊天**：Rust 负责过滤与排版，`CoreText` + `CADisplayLink` 预光栅化绘制，支持 ProMotion 高刷、自适应节能、普通聊天与 B 站 SuperChat 置顶。斗鱼弹幕在 iOS 上通过 `URLSessionWebSocketTask` 走系统 TLS。
- **账号与安全**：已统一支持哔哩哔哩、斗鱼、虎牙和抖音四个平台账号管理，提供无痕隔离 `WKWebView` 网页登录与扫码登录（哔哩哔哩、斗鱼、虎牙使用原生二维码，抖音使用桌面版创作者中心）、掩码 Cookie 输入弹框（抖音亦兼容单个访客 `ttwid`）及四平台局域网同步（接收端需手动确认核验）。登录后自动写入本机 Keychain（`AfterFirstUnlockThisDeviceOnly`，不同步 iCloud），每次启动自动完成验证，退出登录一步清空，不会随备份或列表导出。临时播放直链复制到剪贴板时标记 `localOnly` 与 2 分钟过期。
- **同步与更新**：支持局域网 V2 双向同步（进页启动、离页或退后台即停，含二维码扫码与展示，默认自动合并无损同步并提供撤销，可选「写入前先询问」，覆盖、四平台账号及 WebDAV 配置推送保留一次确认）、WebDAV 双向同步（支持 HTTPS 与内网 HTTP、密码存 Keychain、一键双向同步及可选启动/变更自动同步）、ZIP 一键合并全部或逐项预览、JSON 列表预览导入导出与撤销。更新检查通过 `ENABLE_GITHUB_UPDATE_CHECK` 编译开关控制，便于侧载 IPA 与 App Store/TestFlight 分发切换。
