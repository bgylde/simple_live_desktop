# Simple Live Android 手机与 TV

Android 工程位于 [apps/android/](../apps/android/)，通过 UniFFI 复用根 Rust 工作区中的站点解析、账号、弹幕排版与过滤、FLV 解封装、SQLite 存储及同步能力。根工作区默认构建目标仍为桌面客户端。

## 模块与标识

| 模块 | 包名 / 职责 |
| --- | --- |
| `app-tv` | `com.simple_live.tv`（调试包 `.debug`），最低 API 23，Kotlin + 系统 View / RecyclerView，面向遥控器与 Leanback / 盒子桌面入口 |
| `app-mobile` | `com.simple_live.app`（调试包 `.debug`），最低 API 24，Kotlin + Compose Material 3，适配手机、平板、分屏与画中画（API 26+） |
| `shared` | 手机与 TV 共用的应用层代码与图标资源 |
| `core-bridge` | 构建时调用 [tools/android/native.py](../tools/android/native.py) 生成 UniFFI Kotlin 绑定及各 ABI 的 `libsimple_live_ffi.so` |
| `core-player` | Media3、MediaCodec（AVC/AAC FLV）与 Rust FLV + MediaCodec（AVC/HEVC）播放后端、缓冲档位、音频焦点与故障恢复 |
| `core-danmaku` | 弹幕与聊天列表、刷新率调度、自适应节能绘制与斗鱼 WebSocket 传输 |

`versionName` 默认同步根目录 [Cargo.toml](../Cargo.toml) 的 `[workspace.package].version`（可通过 `-PsimpleLiveVersionName` 覆盖）；`app-mobile` 与 `app-tv` 在 [gradle.properties](../apps/android/gradle.properties) 分别维护递增的 `simpleLiveMobileVersionCode` 与 `simpleLiveTvVersionCode`。新版应用标识与旧版 Flutter 应用独立安装，私有数据不会自动迁移。

## 环境要求

- [rust-toolchain.toml](../rust-toolchain.toml) 固定的 Rust 工具链及对应目标：`aarch64-linux-android`、`armv7-linux-androideabi`、`i686-linux-android`、`x86_64-linux-android`
- Python 3.11+（构建脚本、许可收集与 APK 校验）
- JDK 21+、`ANDROID_HOME`、Android SDK 36、Build Tools 36.0.0、NDK 28.2.13676358
- 构建 Debug 包时，`PATH` 需提供支持 `libx264`、AAC 与 HLS 的 `ffmpeg`（用于生成本地调试样片）

## 构建与校验

从仓库根目录执行。Windows 先运行 `& ./tools/prepare-windows.ps1`，将命令中的 `sh apps/android/gradlew` 换为 `& ./apps/android/gradlew.bat`。

```sh
# 添加 Rust Android 目标（首次）
rustup target add aarch64-linux-android armv7-linux-androideabi i686-linux-android x86_64-linux-android

# 仅构建单个 ABI 时可加 -Pabis=arm64-v8a；构建正式优化 Rust 库加 -PoptimizedRust=true
sh apps/android/gradlew -p apps/android -PoptimizedRust=true \
  :app-tv:assembleDebug :app-mobile:assembleDebug \
  :app-tv:assembleRelease :app-mobile:assembleRelease \
  testDebugUnitTest lintDebug
```

产物输出至 `target/android/build/<module>/outputs/apk/<variant>/`。可使用 [tools/android/verify.py](../tools/android/verify.py) 离线校验 APK 入口、ABI、16 KiB ELF 对齐、随包许可、调试样片隔离与构建信息：

```sh
# 离线单测校验工具本身
python3 -B -X utf8 tools/android/test_verify.py

# 校验单个 APK（单架构包传入相同 --abis）
python3 -X utf8 tools/android/verify.py --app app-tv --variant debug --abis arm64-v8a
python3 -X utf8 tools/android/verify.py --app app-mobile --variant release --abis arm64-v8a
```

Debug 包可通过 `--es demo flv`、`--es demo hls`（TV 另支持 `danmaku` 和 `channels`）进入本地合成演示；Release 包不包含任何媒体样片。

## 本地正式签名与 CI 发布

`app-tv` 与 `app-mobile` 使用独立签名密钥。Gradle 优先从环境变量读取正式签名（按模块前缀 `ANDROID_MOBILE_` / `ANDROID_TV_` 或通用前缀 `SIMPLE_LIVE_ANDROID_`，含 `KEYSTORE_PATH`、`KEYSTORE_PASSWORD`、`KEY_ALIAS`、`KEY_PASSWORD`；任一项非空时要求全部齐备且密钥库文件存在）。未设置环境变量时，若本地存在 `apps/android/signing/release.properties`（UTF-8，已被 Git 忽略）则作为兜底读取：

- `app-tv.storeFile` / `app-tv.keyAlias`
- `app-mobile.storeFile` / `app-mobile.keyAlias`
- 共享口令 `storePassword`，或分别配置 `<模块名>.storePassword`、`<模块名>.keyPassword`

密钥库路径相对于 `apps/android/signing/`。两者均未配置时，`assembleRelease` 输出未签名 APK。请限制本地文件权限并在仓库外安全备份，正式构建建议使用 `--no-daemon --no-configuration-cache`。

CI 通过 [.github/workflows/build-android.yml](../.github/workflows/build-android.yml) 将 Secret 中的密钥库解码到工作区外的 `$RUNNER_TEMP/simple-live-signing/release.keystore`，经 `SIMPLE_LIVE_ANDROID_*` 环境变量直接传给 Gradle（不向仓库写入任何 `signing/release.properties`），任务结束时强制清理临时目录。构建产物启用 R8 压缩与重定位压缩，产出分架构与通用签名 APK（`simple_live-{version}-android[-tv]-{arm64-v8a,armeabi-v7a,x86_64,universal}.apk`），并使用 `verify.py --require-signed --require-build-info` 拒绝未签名或调试包。运行前需在仓库 Actions Secrets 配置：

- 手机和平板：`ANDROID_MOBILE_KEYSTORE_BASE64`、`ANDROID_MOBILE_KEYSTORE_PASSWORD`、`ANDROID_MOBILE_KEY_ALIAS`、`ANDROID_MOBILE_KEY_PASSWORD`
- TV：`ANDROID_TV_KEYSTORE_BASE64`、`ANDROID_TV_KEYSTORE_PASSWORD`、`ANDROID_TV_KEY_ALIAS`、`ANDROID_TV_KEY_PASSWORD`

## 第三方声明与随包许可

构建时通过 [tools/android/notices.py](../tools/android/notices.py) 离线收集 Rust 与 Gradle 依赖声明并写入 APK 的 `assets/licenses/`（含 `review.json`、`rust/index.json`、`gradle/index.json` 与 `Cargo.lock`）。

- Rust 侧依赖来自 `Cargo.lock` 与当前工具链的 `rust-docs` 组件（可通过 `rustup component add rust-docs` 安装）。
- Gradle 侧对照 [tools/package/notices/android.json](../tools/package/notices/android.json) 核对制品摘要和许可正文。新增或升级依赖后需同步补充声明和校验摘要，否则生成或校验任务会失败。

## 功能与架构要点

- **TV 遥控器**：顶部依次为「关注」「推荐」「分类」「历史」，右侧为搜索与设置。观看时上下切台、左键开频道列表、右键/菜单开快捷设置、确认键呼出控制栏、长按确认切换弹幕。
- **播放器后端**：TV 默认 `MediaCodec`（AVC/AAC FLV），HLS 与手机默认 `Media3`，另可选 `Rust FLV + MediaCodec`（支持 AVC/HEVC，Android 10+ 可按会话手动允许受限的 HEVC 软解回退）。遇到不兼容线路可自动回退或降档。
- **弹幕与聊天**：Rust 负责过滤与排版，Android 负责字体测量与 Canvas 绘制；刷新率默认「自动」（跟随屏幕），开启自适应节能后可在省电/低电量/发热时临时降低绘制负载。
- **账号与同步**：手机与 TV 均已统一管理哔哩哔哩、斗鱼、虎牙和抖音四个平台账号——两端均支持扫码登录及掩码 Cookie 输入（抖音亦兼容单个访客 `ttwid`），手机端还支持独立会话 WebView 网页登录。哔哩哔哩、斗鱼、虎牙使用原生二维码。抖音需要系统 WebView，默认在原生界面内显示创作者中心的扫码区域，遇到身份验证时自动展开同一页面，也可手动展开。登录后自动通过 AndroidKeyStore AES-256-GCM 加密保存在 `noBackupFilesDir`，每次启动或回到前台自动核验，退出登录一步清空。局域网接收仅在停留同步页面期间监听，支持一键双向同步（基于墓碑与时间戳的 LWW 合并，默认自动生效并提供撤销，「写入前先询问」可选）、四平台账号及 WebDAV 配置推送（覆盖、账号与 WebDAV 配置均需一次确认）；WebDAV 支持 HTTPS 与内网局域网 HTTP 地址（凭据加密保存、一键双向同步及可选启动/变更自动同步）；ZIP 支持一键合并全部或逐项预览，单列表 JSON 先预览再确认。
- **数据安全**：播放直链、Cookie、同步口令不进入界面日志、历史记录或备份文件。核心业务契约版本（`core_api_version`）由 `simple_live_ffi` 管理，变更不兼容接口时需同步重建原生库与 Kotlin 绑定。
- **更新检查**：手机与 TV 共用 `shared` 模块的 `AppUpdates`，分别经 `simple_live_ffi::updates` 中的 `check_app_update` 和 `check_tv_update` 读取 `updates/stable.json`，按各自的 `versionCode` 和设备 ABI 核验正式 Release 附件。TV 可选择「下载并安装」，按返回键可取消下载。APK 下载到应用私有缓存，校验文件大小、Release 提供的 SHA-256 摘要（如有）、包名、版本号和签名后，由系统安装器确认更新。首次需要授权时，按提示允许 Simple Live 安装应用，返回后继续安装。发布页与二维码仍可用于手动更新。
