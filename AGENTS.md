# Simple Live 开发约定

本仓库是独立的 Rust 工作区。所有命令从仓库根目录执行，默认目标是桌面客户端。中文用于文档和界面，Rust 标识符沿用英文。优先阅读本次变更所涉及模块的测试。

## 代码位置

| 路径 | 职责 |
| --- | --- |
| `apps/simple_live_desktop/src/` | GPUI 启动、命令行、导航、目录、关注、历史、设置与同步页面 |
| `apps/android/` | Android 手机（`app-mobile`）、TV（`app-tv`）及共享模块（`shared`、`core-bridge`、`core-player`、`core-danmaku`），构建与校验见 [docs/android.md](docs/android.md) |
| `apps/ios/` | 原生 SwiftUI iOS 客户端（iPhone / iPad / iPhone Duo），经 UniFFI 复用根 Rust 工作区，构建与未签名 IPA 校验见 [docs/ios.md](docs/ios.md) |
| `apps/harmonyos/` | 原生 ArkTS + C++ NDK 鸿蒙客户端（手机 / 折叠屏 / 平板 / 2in1 PC），经 `crates/simple_live_ohos/` C-ABI 复用根 Rust 工作区，构建与 HAP 校验见 [docs/harmonyos.md](docs/harmonyos.md) |
| `crates/simple_live_ohos/` | HarmonyOS C-ABI 桥接层与统一增量解封装器（FLV / MPEG-TS / fMP4） |
| `crates/simple_live_sites/` | 站点适配、房间解析、播放线路与账号 |
| `crates/simple_live_chat/`、`simple_live_danmaku/` | 站点消息协议、弹幕排版与过滤 |
| `crates/simple_live_ffi/`、`simple_live_flv/` | 移动端 UniFFI 共享接口与增量 FLV 解封装 |
| `crates/simple_live_fluent/` | 桌面平台共享的控件、主题、窗口标题栏 |
| `crates/simple_live_store/`、`simple_live_exchange/`、`simple_live_sync/` | SQLite、列表交换、旧版迁移、局域网同步与 WebDAV 备份 |
| `crates/player-ui/` | 播放器界面及独立诊断程序 `player-demo`，Windows 从 `room.rs` 进入，macOS 和 Linux 共用 `playback/mod.rs` |
| `crates/player-core/`、`player-net/`、`player-ffmpeg/` | 播放状态、流传输和解码 |
| `crates/player-audio/`、`player-renderer/` | Windows 音频和 D3D11 渲染。macOS 和 Linux 的音视频输出分别在 `player-ui/src/macos/` 和 `player-ui/src/linux/` |
| `tools/`、`tools/android/`、`.github/workflows/` | 桌面依赖与打包脚本、发布工具 `tools/release.py`、Android 构建/许可/校验脚本与 CI 工作流 |
| `vendor/gpui_renderer_d3d11/` | 本地 GPUI 补丁，保留上层界面与底层视频的合成顺序 |

## 构建与检查

先按 [docs/build.md](docs/build.md) 准备原生工具和 FFmpeg。Windows 每次打开新终端后运行 `& ./tools/prepare-windows.ps1`。macOS 和 Linux 需设置 `FFMPEG_DIR` 和 `LIBCLANG_PATH`，Linux 源码构建还需将 FFmpeg 库目录放入 `LD_LIBRARY_PATH`。使用 `rust-toolchain.toml` 固定的工具链。

```sh
cargo fmt --all --check
cargo test --locked --release -p simple_live_sites
cargo test --locked --release --workspace
cargo clippy --locked --release --workspace --all-targets --all-features -- -D warnings
```

- 开发时优先运行相关包的测试，跨模块改动跑完整工作区。报告实际验证的平台、命令和遗漏的测试。硬件、联网、屏幕捕获和旧端互通测试有各自前提，按单个测试的 `#[ignore]` 说明选择运行。
- 手测时可用 `cargo run --locked --release -- --offline --data-dir target/test-profile`。发布构建使用默认特性，`ui-checks` 和 `dpi-test` 仅用于本机检查。
- 大型单元测试可拆分到同名模块的 `tests.rs`，协议样本只保留最少的合成字段。变更播放器需覆盖关闭、取消、暂停恢复及软硬解回退中受影响的路径。

## 修改边界

- 对外显示名为 Simple Live，桌面界面使用 `simple_live_fluent::APP_NAME`。Cargo 包名、安装标识、凭据键和数据目录保持稳定。更新应用图标时，按[构建指南](docs/build.md)同步生成 ICO 和界面小图标。
- 不为单次排错、阶段验收或模拟器回归在 `docs/` 新增文档；仅维护长期有效的构建、架构和发布文档。
- 不将基准采样 JSON、测试日志、临时验证脚本或未编译验证的平台原型提交进仓库；一次性排查脚本和输出放在 `target/`。
- 优先使用各语言原生测试（`cargo test`、JUnit），不为临时辅助脚本额外维护一套单元测试。
- 共享依赖及版本在根 `Cargo.toml` 维护，新增依赖时一并更新 `Cargo.lock`。保留平台条件编译，避免在界面线程进行阻塞网络请求或解码。
- 存储变更需保留旧数据并测试迁移。兼容旧客户端时保留协议中的历史名称、字段拼写和时间格式。不要把真实用户配置当作测试夹具。
- 同步协议对照 `dart_simple_live/simple_live_app/lib`。局域网仅在进入局域网同步页面期间监听，V2 双向无损合并默认自动生效并提供撤销（「写入前先询问」可选，默认关闭）；覆盖、账号切换及 WebDAV 配置推送均保留一次明确确认。WebDAV 支持 HTTPS 与内网局域网 HTTP（公网明文 HTTP 拒绝），凭据加密保存在本机，支持一键双向同步与可选自动同步；ZIP 支持一键合并全部或逐项预览，单列表 JSON 仍先预览再条件上传。可在安装 Dart SDK 后运行 `cargo test --locked --release -p simple_live_sync dart_sdk_http_interop -- --ignored` 验证回环互通。
- 不记录账号凭据、Cookie、二维码、带参数的媒体直链、同步口令或原始响应。外网测试使用公开房间并遵守站点的访问限制。
- 修改 `vendor/` 时同步更新来源和修改说明。调整依赖、素材或 FFmpeg 时核对 [第三方声明](THIRD_PARTY_NOTICES.md)、随包许可及对应源码。GPL-3.0-only 的非商用倡议仅表达作者意愿。
- 编译缓存、临时数据、截图原稿和安装包均放在 `target/`。README 使用的截图放在 `docs/images/`，确认没有私人信息。
- 发布入口为 `.github/workflows/release.yml` 的 `workflow_dispatch`，推送标签不再触发公开发布。仅在明确要求发版时执行发布流程或推送版本标签，同一版本只使用一种标签写法。
