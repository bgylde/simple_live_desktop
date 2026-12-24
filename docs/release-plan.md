# Simple Live 多平台发布与更新方案

**六端代码、工作流与发布工具已实现，当前统一版本目标为 `1.1.0`。** 待在 GitHub 配置 Android 手机/TV 签名 Secrets 后，先通过 `dry_run=true` 在 `main` 分支试跑全部六端，再正式发布首个全平台统一版 `1.1.0`。发版入口与操作步骤见[构建指南](build.md#发布流程)。

每次发版使用一个版本号、一个 Git 标签和一个 GitHub Release。维护者选择本次更新的平台，客户端只检查本平台已发布的版本。Release 正文提供全平台下载入口，附件只放本次构建的文件。

## 版本与发布范围

正式版沿用根目录 [Cargo.toml](../Cargo.toml) 的 `[workspace.package].version`，按 `X.Y.Z` 递增。即使只更新一个平台，也使用新的全局版本号。标签与发布提交、包内版本一致，同一版本只打一次标签。历史 `vX.Y.Z` 标签继续兼容。

各平台允许跳过版本。下表模拟六次发版，每行列出发版后各平台可下载的最新正式版。粗体表示本次实际构建的包。

| 标签 | 更新内容 | Windows | macOS | Linux | Android 手机和平板 | Android TV |
| --- | --- | --- | --- | --- | --- | --- |
| 1.1.0 | 全平台发布 | **1.1.0** | **1.1.0** | **1.1.0** | **1.1.0** | **1.1.0** |
| 1.1.1 | 修复 Windows 硬解 | **1.1.1** | 1.1.0 | 1.1.0 | 1.1.0 | 1.1.0 |
| 1.1.2 | 优化手机界面 | 1.1.1 | 1.1.0 | 1.1.0 | **1.1.2** | 1.1.0 |
| 1.1.3 | 修复 Android 播放 | 1.1.1 | 1.1.0 | 1.1.0 | **1.1.3** | **1.1.3** |
| 1.1.4 | 修复 macOS 闪退 | 1.1.1 | **1.1.4** | 1.1.0 | 1.1.3 | 1.1.3 |
| 1.1.5 | 修复各端共用的直播源 | **1.1.5** | **1.1.5** | **1.1.5** | **1.1.5** | **1.1.5** |

维护者按改动的实际影响选择平台。涉及共用的站点、播放器、存储或同步代码时，逐项确认哪些客户端使用了相关功能。构建范围和回归测试范围分别判断。

## GitHub Actions

将[现有发布工作流](../.github/workflows/release.yml)改为统一入口。维护者在 **Run workflow** 选择发布提交所在的分支，填写版本，勾选平台、是否预发布以及是否 `dry_run` 演练。各平台通过[可复用工作流](https://docs.github.com/en/actions/how-tos/reuse-automations/reuse-workflows)独立构建。Windows、macOS、Linux、iOS 各一个，Android 手机和平板与 TV 共用一个（通过环境变量注入各自签名密钥），按应用分别调用。

1. **确认发布范围。** 固定本次运行的提交 SHA，校验工作区版本、锁文件、所选平台和渠道。未选择平台、版本已占用或标签指向其他提交时停止。切换到手动入口时移除原有的标签推送发布触发器，避免一次发版启动两套流程。
2. **并行构建。** 所选任务从同一提交构建、测试并暂存产物。构建任务只读仓库，只有统一发布任务可以写入标签、Release 和更新清单。某个平台失败时可重跑该任务。
3. **核对产物。** 按所选平台逐项核对版本、架构、安装包、校验文件、适用的签名、许可和对应源码。桌面端保留现有附件命名和各平台的 FFmpeg 源码归档。Android 正式包按应用核对包名、签名和版本码，拒绝调试包和未签名包。iOS 打包并核对 `nosign` 未签名 IPA（拒绝签名目录、描述文件与调试样片）。
4. **发布。** 所选任务全部通过后，若勾选 `dry_run` 则只输出 Release 正文和清单合并预览并结束，不写入标签、Release 或 `updates` 分支；正式发布时在固定提交上创建标签和 Release 草稿，读取最新清单，合并本次平台记录，生成正文和下载表，上传后确认预期附件全部存在、状态为 `uploaded` 且大小非零，再公开 Release。
5. **更新下载入口。** 确认公开版本及附件可访问后，写入对应渠道的清单，刷新统一下载页。未选平台的版本、说明和链接保持原样。

不同批次可以并行构建，但同一时间只允许一个批次执行第 4、5 步。进入发布阶段后重新读取清单并检查版本顺序，防止较早启动的任务覆盖新版本。上传失败时，核对提交和标签后复用原草稿。若 Release 已公开但清单写入失败，保留上一份可用清单，核对同一标签和附件后重试同步，无需重新打包或创建第二个 Release。

## 更新清单

计划在同一仓库的 `updates` 分支维护 `stable.json` 和 `beta.json`。正式版客户端默认读取 `stable.json`。预发布使用单独的预发布标签和 GitHub Pre-release，只更新 `beta.json`，不影响正式版下载表和 Latest。

以下为发布 `1.1.4` 后的 `stable.json` 示例。版本、更新说明和移动端文件名仅用于说明格式。

```json
{
  "schema": 1,
  "platforms": {
    "windows": {
      "version": "1.1.1",
      "tag": "1.1.1",
      "notes": "修复部分设备硬解异常",
      "assets": { "x64": ["simple_live_desktop-1.1.1-windows-x64-setup.exe", "simple_live_desktop-1.1.1-windows-x64.zip"] }
    },
    "macos": {
      "version": "1.1.4",
      "tag": "1.1.4",
      "notes": "修复启动时闪退",
      "assets": { "arm64": ["simple_live_desktop-1.1.4-macos-arm64.dmg"] }
    },
    "linux": {
      "version": "1.1.0",
      "tag": "1.1.0",
      "notes": "全平台正式版",
      "assets": { "x64": ["simple_live_desktop-1.1.0-linux-x64.deb", "simple_live_desktop-1.1.0-linux-x64.tar.gz"] }
    },
    "android": {
      "version": "1.1.3",
      "versionCode": 10103,
      "tag": "1.1.3",
      "notes": "修复 Android 播放问题",
      "assets": { "universal": ["simple_live-1.1.3-android-universal.apk"] }
    },
    "android-tv": {
      "version": "1.1.3",
      "versionCode": 10103,
      "tag": "1.1.3",
      "notes": "修复 Android TV 播放问题",
      "assets": { "universal": ["simple_live-1.1.3-android-tv-universal.apk"] }
    },
    "ios": {
      "version": "1.1.0",
      "versionCode": 10100,
      "tag": "1.1.0",
      "notes": "全平台正式版",
      "assets": { "arm64": ["simple_live-1.1.0-ios-nosign.ipa"] }
    }
  }
}
```

- `version` 是包内展示的版本，`tag` 保留实际标签写法，`assets` 按架构列出可安装或解压运行的文件。校验文件和源码归档留在对应 Release。
- Android 手机和平板使用 `android`（`com.simple_live.app`），电视使用 `android-tv`（`com.simple_live.tv`）。两者分别维护[签名](android.md#本地正式签名与-ci-发布)和递增的 [`versionCode`](https://developer.android.com/studio/publish/versioning)，`versionName` 对齐全局版本。示例中的版本码不限定计算公式。
- iOS 使用 `ios`（`com.simple-live.app`），当前通过 GitHub Actions 生成未签名侧载包 `simple_live-{version}-ios-nosign.ipa`（客户端更新校验同时兼容未签名 `ios-nosign.ipa` 与未来签名包 `ios.ipa`），`CURRENT_PROJECT_VERSION` 对齐全局版本码递增规则。HarmonyOS 待正式分发渠道确定后接入。

## 客户端检查更新

1. 沿用离线模式和启动检查开关。离线时不请求网络，关闭自动检查后仍可在线手动检查。
2. 各端直接访问 [xiaoyaocz/simple_live_app](https://github.com/xiaoyaocz/simple_live_app)，旧仓库地址在请求前转换为新地址。核对仓库 ID、所有者 ID 和仓库全名后，从 GitHub Raw 读取 `updates` 分支的 `stable.json`，失败时改用 jsDelivr。请求不跟随重定向，并限制超时和响应大小。
3. 按本机平台和架构选择记录。桌面端按语义化版本比较，Android 按当前应用的 `versionCode` 比较。本机版本等于或高于该记录时不弹窗。其他平台的版本不参与判断。
4. 发现更高版本时，按清单中的标签核对该 Release 的渠道、附件名称、状态和大小。通过后展示本平台版本及更新说明。用户点击「更新」打开对应版本的发布页。地址由已核实的仓库和标签拼出。
5. 清单不可用、格式不兼容、缺少本机记录或无法核实附件时，不弹出更新提示。手动检查说明无法确认，并在仓库身份已验证时提供人工核对入口。仅有镜像标签不能证明安装包已发布。

例如仓库已发布 `1.1.4` 时，Windows `1.1.0` 提示升级到 `1.1.1`，Windows `1.1.1` 和 Linux `1.1.0` 均已是各自的最新版。

## Release 页面与下载入口

每次正式发布都在正文顶部生成当时的全平台下载表，标出本次更新的平台。下面以 `1.1.4` 为例，实际发布时每个下载项直接链接到对应版本的附件。

> ### Simple Live 1.1.4 · macOS 更新
>
> 本次修复 macOS 启动闪退。其他平台无需更新。
>
> | 平台 | 版本 | 下载 |
> | --- | --- | --- |
> | Windows x64 | 1.1.1 | 安装版 · 便携版 |
> | **macOS Apple Silicon** | **1.1.4（本次更新）** | **DMG** |
> | Linux x64 | 1.1.0 | DEB · TAR.GZ |
> | Android 手机和平板 | 1.1.3 | APK |
> | Android TV | 1.1.3 | APK |
>
> 查看各平台当前最新版 · 安装说明 · 反馈问题

表格下方按平台列出本次更新内容。附件区仅上传本次 macOS 的 DMG、FFmpeg 源码归档及各自的校验文件。Windows 安装版仍链接至 `releases/download/1.1.1/simple_live_desktop-1.1.1-windows-x64-setup.exe`，无需重复上传。

历史 Release 保留发布时的表格快照。每页的「查看各平台当前最新版」统一指向 [README 下载区](../README.md#下载与安装)，后续可迁至 GitHub Pages。当前下载表和客户端共用 `stable.json`，避免手工维护多份版本信息。

## 旧版过渡与实施顺序

已发布的桌面版 `1.0.1` 和 `1.0.2` 读取仓库级 `releases/latest`，无法判断是否有本机安装包。此前开发分支仅按平台和架构筛选最近 8 条 Release；移动端连续发版后，低频更新的桌面平台可能超出查询范围。当前工作区已将校验逻辑收敛至 [simple_live_sync/src/updates.rs](../crates/simple_live_sync/src/updates.rs)，并由桌面端、[simple_live_ffi](../crates/simple_live_ffi/src/updates.rs) 与 Android 共用。

1. 用已核实的正式版附件初始化清单，先实现读取清单的客户端和统一下载表。覆盖[现有更新检查测试](../crates/simple_live_sync/src/updates/tests.rs)和[桌面映射测试](../apps/simple_live_desktop/src/updates/release/tests.rs)中的仓库身份、版本和附件校验。（本地已完成）
2. 推送 `updates` 分支后，先发布一次包含新版检查逻辑的 Windows、macOS、Linux 过渡版，并将它设为 Latest。
3. 切换到按需发布。兼容期内局部发布取消勾选 `mark_latest`（使用 [`--latest=false`](https://cli.github.com/manual/gh_release_create)），让旧客户端优先找到过渡版。旧版的 jsDelivr 标签回退仍可能误报，因此每个发布页都要保留其他平台的下载入口。
4. Android 手机和平板、TV 分别完成正式签名和升级验证后接入。过渡期结束后恢复将最新正式发布设为 Latest，客户端继续以平台清单为准。

## 实施验收

| 场景 | 预期结果 |
| --- | --- |
| 过渡版后仅发布 Windows | 只运行 Windows 构建。新版 macOS 不误报，旧版 macOS 用户仍能找到过渡包。 |
| 连续 9 次仅更新其他平台 | Linux 旧版仍能找到最新 Linux 包，已更新用户不弹窗。 |
| 仅更新 Android 手机或发布测试版 | TV 的版本码和下载链接不变。预发布不改动稳定版清单。 |
| 同批选择两端，一端构建失败或缺包 | 不公开不完整的 Release，不更新清单。重试成功后同一标签只有一个 Release。 |
| 发布任务重叠或清单写入失败 | 重试保留其他平台的记录，旧任务不能覆盖更高版本。清单与公开附件最终一致。 |
| 清单损坏、镜像过期或附件与本机不符 | 不提示降级，不引导用户下载错误的包。无法核实时允许手动核对。 |
| 全平台再次发版 | 跳过中间版本的客户端可以直接更新，新版下载表覆盖所有已发布平台，历史页面保留快照。 |
