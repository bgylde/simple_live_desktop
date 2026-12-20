# 桌面仓库迁移核对表

2026-12-20，R0 只读盘点。尚未改名、发布、修改远端或推送标签。桌面与旧版源码基准见 [BASELINE.md](BASELINE.md)。

## 可复核的身份与附件

- 本地分支 `main`，基线 `e7644f6f3ed234f23bdd7bf23544dcf0170ae3ea`，版本与标签均为 `1.0.2`。origin 读写 URL 均为 `https://github.com/xiaoyaocz/simple_live_desktop.git`。
- [仓库元数据](https://api.github.com/repos/xiaoyaocz/simple_live_desktop) 与[按编号查询](https://api.github.com/repositories/1503085661) 均返回仓库 ID `1503085661`、所有者 ID `16559082`。候选 `xiaoyaocz/simple_live_app` 查询返回 404，仅表示本次未找到可见仓库。能否使用名称须在正式操作前由维护者核实。
- [GitHub 发布列表](https://github.com/xiaoyaocz/simple_live_desktop/releases) 当前有 1.0.2、1.0.1、1.0.0 三个正式版本。[1.0.2](https://github.com/xiaoyaocz/simple_live_desktop/releases/tag/1.0.2) 有 16 个状态为 uploaded 的非空附件。仅核对名称、状态和大小，未下载二进制或验证签名。[jsDelivr](https://data.jsdelivr.com/v1/packages/gh/xiaoyaocz/simple_live_desktop) 同期列出三个版本标签。

| 构建 | 工作流和打包入口 | 1.0.2 成品后缀 |
| --- | --- | --- |
| Windows x64 | windows-2025，`tools/package-windows.ps1`，`target/windows-release/dist` | `windows-x64-setup.exe`、`windows-x64.zip` |
| macOS ARM64 | macos-15，`tools/release-macos.sh`，`target/packages` | `macos-arm64.dmg` |
| Linux x64 | ubuntu-24.04，`tools/release-linux.sh`，`target/packages` | `linux-x64.tar.gz`、`linux-x64.deb` |

以上成品共用 `simple_live_desktop-1.0.2-` 前缀。另有 `ffmpeg-windows-x64.tar.gz`、`ffmpeg-macos-source.tar.gz`、`ffmpeg-linux-source.tar.gz`。八份文件各附一份同名 `.sha256`。[发布工作流](../.github/workflows/release.yml) 仅接收 `X.Y.Z` 或 `vX.Y.Z`，核对根清单版本与附件后方可发布。任何移动标签均不应触发该流程。

## 旧名分类

按 `git grep -n -E 'simple_live_desktop|SIMPLE_LIVE_DESKTOP|CARGO_PKG_REPOSITORY|releases/latest|jsdelivr' HEAD` 的基线结果核对。

| 分类 | 路径或标识 | 操作 |
| --- | --- | --- |
| 仓库地址 | 根 Cargo.toml 的 repository，README 下载、反馈、问题链接，`tools/package-linux.sh` 的 Homepage，`tools/package/windows.iss` 的发布者和更新链接，`tools/package/README*.md` | 正式改名窗口内逐项更新。同步核对 `settings/editor.rs` 项目主页和 `updates/release.rs` 编译期地址。 |
| 持久身份 | 桌面路径、Cargo 包名、可执行文件、图标资源名、附件名、Windows AppId `simple_live_desktop`、macOS bundle ID `io.github.xiaoyaocz.simple-live-desktop`、Linux 包名 `simple-live-desktop`、环境变量 `SIMPLE_LIVE_DESKTOP_*` | 全部保留。 |
| 持久身份 | 默认数据根分别为 `%LOCALAPPDATA%`、`~/Library/Application Support`、`$XDG_DATA_HOME` 或 `~/.local/share`。均追加 `simple_live_desktop/simple_live_desktop.sqlite3`。凭据键 `simple_live_desktop/Bilibili/v1`、`simple_live_desktop/WebDAV/<origin>` | 保留路径、服务名与旧交换字段。使用隔离数据做升级回归。 |
| 历史来源 | 固定提交、旧 Flutter 目录及包名、第三方补丁和许可、协议兼容样例 | 保留原有语义，逐条验证链接。 |
| 待验证 | 外部自动化、Git 远端、徽章、文档站、镜像缓存、历史安装包、依赖旧仓库的其他项目 | 由维护者清点外部引用，记录改名前后同一仓库编号、提交和附件。 |

## 更新与回退

1. 基线 1.0.2 嵌入 `CARGO_PKG_REPOSITORY`，先查 GitHub `releases/latest`，再查 jsDelivr。它禁用重定向，只接受 200。仓库改名后已安装版本可能无法得到新版本。旧镜像只含标签，不能证明对应安装包已发布。
2. R1 在本地验证受控地址、仓库身份、桌面标签和当前平台附件。检查命令为 `cargo test --locked --release -p simple_live_desktop updates::`。外网可达时，另运行 `cargo test --locked --release -p simple_live_desktop public_release_channels -- --ignored --nocapture`。
3. R2 是否在旧名下发布过渡版由维护者单独决定。兼容期把 Latest 留给桌面。跳过过渡发布时，需要在已验证的官方渠道公告手动升级路径。
4. R3 仅在明确授权后由维护者执行原仓 Rename。遵循 [GitHub 改名说明](https://docs.github.com/en/repositories/creating-and-managing-repositories/renaming-a-repository)，保留旧名映射，不复用旧名称。分别验证网页、Git fetch、API、附件、镜像和外部集成。
5. R4 在三种桌面系统上用隔离配置覆盖安装、离线启动、升级检查和本地打包，核对清单、数据、快捷方式与应用身份。此轮未执行真实改名及跨平台安装升级。出现问题时先暂停发布，保留旧附件和下载说明。代码回退不会自动撤销 Rename，再次改名需单独评估并获授权。

## R1 过渡版行为

| 场景 | 本地处理 |
| --- | --- |
| 离线，或自动检查关闭 | 离线时手动、自动检查均不请求。在线关闭自动检查后仍可手动检查。 |
| 旧仓元数据返回 301、308、404 | 忽略响应里的 Location，只尝试同一所有者下预定的新仓。新仓编译的客户端不反查旧名。 |
| 身份不符、限流或无法核实 | 仓库 ID、所有者 ID、完整名称均须吻合。无法核实时不展示更新链接，提示人工核实。 |
| 仓库已核实 | 使用 [Releases 列表](https://docs.github.com/en/rest/releases/releases#list-releases) 最近八项，过滤草稿、预发布、非稳定版本、移动标签以及缺少对应目标非空已上传附件的版本。按版本号选择最新值。下载页由本地仓库名与已验证标签拼出，忽略响应里的网页及下载 URL。 |
| 列表不可用或无匹配项 | 仅在已确认的仓库下查询 jsDelivr。镜像新旧标签均不触发更新弹窗。“设置 → 关于”显示手动核对入口，打开已确认的仓库发布列表。 |

每次 HTTPS 请求保留 3 秒连接超时、6 秒总超时与 256 KiB 响应上限。窗口外的旧版或超限响应需人工核对。客户端只打开浏览器，由用户选择下载和安装。

Windows x64 实测先复现旧逻辑会接收与标签版本不一致的附件。修复后 12 项离线回归通过，单独运行公开通道测试时 GitHub 和 jsDelivr 均返回 1.0.2。新名称、重定向和限流由回环服务器模拟，未在真实仓库做迁移演练。
