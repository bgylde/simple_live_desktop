<div align="center">

<img src="crates/player-ui/assets/simple_live_desktop.png" width="112" height="112" alt="Simple Live 图标">

# Simple Live

**用 Rust 重写的桌面直播客户端，支持 Windows、macOS 和 Linux**

[Android 手机与 TV](docs/android.md) · [iOS（iPhone / iPad）](docs/ios.md) · [多平台发布方案](docs/release-plan.md)

[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D4)](#下载与安装)
[![macOS Apple Silicon](https://img.shields.io/badge/macOS-Apple%20Silicon-333333?logo=apple)](#下载与安装)
[![Linux x86_64](https://img.shields.io/badge/Linux-x86__64-32658a?logo=linux&logoColor=white)](#下载与安装)
[![Android & TV](https://img.shields.io/badge/Android%20%26%20TV-universal-3DDC84?logo=android&logoColor=white)](#下载与安装)
[![iOS](https://img.shields.io/badge/iOS-arm64%20nosign-000000?logo=apple&logoColor=white)](#下载与安装)
[![Rust](https://img.shields.io/badge/Rust-GPUI-B75735?logo=rust&logoColor=white)](Cargo.toml)
[![GPL](https://img.shields.io/badge/License-GPL--3.0--only-8A3891?logo=gnu&logoColor=white)](LICENSE)

[下载安装包](https://github.com/xiaoyaocz/simple_live_desktop/releases) · [性能实测](#性能实测) · [使用指南](#快速上手) · [从源码构建](docs/build.md) · [反馈问题](https://github.com/xiaoyaocz/simple_live_desktop/issues)

</div>

Simple Live 桌面版由 AI 使用 Rust 编写。在 Windows x64、macOS（Apple Silicon）和 Linux x86_64 上，你都可以浏览直播、搜索主播、管理关注，并在观看时查看实时弹幕。

三个平台都使用 GPUI 绘制界面，通过 FFmpeg 调用系统硬件解码。性能优化的目标是缩短启动时间，让高帧率直播和弹幕同时流畅显示，并降低长时间观看时的 CPU 和内存占用。

## 🖥️ 界面截图

<table>
  <tr>
    <th width="50%">Mac · 首页</th>
    <th width="50%">Windows · 首页</th>
  </tr>
  <tr>
    <td valign="top">
      <a href="docs/images/macos-home.png"><img src="docs/images/macos-home.png" width="100%" alt="Mac 首页，浏览虎牙推荐直播"></a>
    </td>
    <td valign="top">
      <a href="docs/images/windows-home.png"><img src="docs/images/windows-home.png" width="100%" alt="Windows 首页，浏览哔哩哔哩推荐直播"></a>
    </td>
  </tr>
  <tr>
    <th>Mac · 直播间</th>
    <th>Windows · 直播间</th>
  </tr>
  <tr>
    <td valign="top">
      <a href="docs/images/macos-room.png"><img src="docs/images/macos-room.png" width="100%" alt="Mac 直播间，观看虎牙游戏直播并查看实时弹幕"></a>
    </td>
    <td valign="top">
      <a href="docs/images/windows-room.png"><img src="docs/images/windows-room.png" width="100%" alt="Windows 直播间，观看哔哩哔哩赛事直播并查看互动消息"></a>
    </td>
  </tr>
</table>

## ✨ 功能

- **找直播**　浏览推荐和分类，搜索主播，或直接粘贴直播间链接。返回列表时可以接着上次的位置浏览。
- **看直播**　在主窗口播放，也可以为不同直播间打开独立窗口。支持切换清晰度、线路、全屏和小窗。Linux 上的小窗置顶由窗口管理器控制。
- **看弹幕**　调整弹幕大小、速度和透明度，按关键词屏蔽消息。暂停视频时仍可阅读互动列表。
- **管关注**　按开播状态查看关注，找回最近看过的房间。关注、历史和屏蔽词可以分别导出，合并前可预览。

<a id="性能实测"></a>

## ⚡ 性能实测

### Windows 11

在同一台电脑上，三款客户端进入同一直播间，选择相同2K清晰度和线路，最大化窗口并开启弹幕和聊天栏。每款播放稳定后连续采样 **5 分钟**。

| 客户端 | 启动时间 | 平均 CPU | CPU P95 | 平均内存 | 峰值内存 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Simple Live 0.1.0（Rust） | 782 ms | 2.15% | 2.64% | 150.8 MiB | 156.0 MiB |
| 聚合直播 UWP 2.3.6 | 862 ms | 2.38% | 6.54% | 364.7 MiB | 393.9 MiB |
| Simple Live 1.11.5（Flutter） | 1583 ms | 6.00% | 7.03% | 542.4 MiB | 602.6 MiB |

这次测试中，Rust 版平均工作集比 UWP 版低约 **59%**，比 Flutter 版低约 **72%**。

**Rust 版播放表现**　这 5 分钟内，播放器使用硬件解码播放 2560 × 1440 的 H.264 直播流，平均每秒提交 **60.13 个独立视频帧**，因超时丢弃的帧数为 **0**。

<a id="下载与安装"></a>

## 📦 下载与安装

在 [GitHub Releases](https://github.com/xiaoyaocz/simple_live_desktop/releases) 选择对应系统的附件，也可按[构建指南](docs/build.md)自行编译。

| 系统 | 下载文件 | 使用方式 |
| --- | --- | --- |
| Windows x64 | `*-windows-x64-setup.exe` | 运行安装程序，从开始菜单打开 Simple Live |
| Windows x64 免安装版 | `*-windows-x64.zip` | 完整解压，双击 `Simple Live.exe` |
| macOS · Apple Silicon | `*-macos-arm64.dmg` | 打开磁盘映像，将 `Simple Live.app` 拖入“应用程序” |
| Linux x86_64 · Debian 格式 | `*-linux-x64.deb` | 在下载目录执行 `sudo apt install ./simple_live_desktop-*-linux-x64.deb` |
| Linux x86_64 · 便携版 | `*-linux-x64.tar.gz` | 完整解压后运行 `./simple_live_desktop/simple_live_desktop` |
| Android 手机和平板 | `*-android-universal.apk` | 正式签名通用包，直接安装（最低 Android 7.0） |
| Android TV | `*-android-tv-universal.apk` | 正式签名通用包，适配遥控器与盒子（最低 Android 6.0） |
| iOS（iPhone / iPad） | `*-ios-nosign.ipa` | 未签名 IPA（最低 iOS 17.0），需自行签名或侧载安装 |
| HarmonyOS（手机、平板、2in1） | `*-harmonyos-nosign.hap` | 未签名双架构 HAP（最低 HarmonyOS 5.0.0），安装前需要自行签名 |

Linux 支持 Wayland 和 X11。安装包以 Ubuntu 24.04 为构建基线，需要兼容的系统库和 PulseAudio 或 PipeWire 的 PulseAudio 服务。各版本的可用附件以发布页为准。原生 Linux 与 WSL2 的使用和构建步骤见 [Linux 构建指南](docs/build.md#linux-x86_64)。

Windows 安装版可直接覆盖升级，安装程序会更新旧快捷方式。macOS 上的 Flutter 版与 Rust 版同名，若要同时保留，请将两版放在不同文件夹中。

Simple Live 启动后会在后台检查桌面版更新。客户端通过已核实身份的 GitHub 仓库读取 `updates` 分支的 `stable.json`（jsDelivr 同源清单作为备用），并核对当前平台及架构的 Release 附件后提示更新。点击「更新」即可在浏览器打开对应发布页。你也可以在「设置 → 关于」中手动检查或关闭启动检查；清单或附件无法核实时，仅提供发布页入口供人工核对。离线模式不会联网检查。

三个平台的安装包均包含所需的 FFmpeg 动态库。Windows 需要支持 D3D11 的图形设备。播放器在 Windows 上优先使用 D3D11VA，在 macOS 上使用 VideoToolbox，在 Linux 上依次尝试 NVDEC 和 VA-API。遇到兼容性问题可以在设置里切换到软件解码。

Windows 安装包未进行代码签名，macOS 应用使用临时签名，未经 Apple 公证。请从可信来源下载，可用同名 `.sha256` 文件核对下载完整性。

<a id="快速上手"></a>

## ⌨️ 快速上手

在首页选择平台，点击搜索按钮并输入主播名、房间号或直播间链接。若某个平台限制匿名搜索，可尝试直接打开公开房间链接。部分房间需要登录或在原站完成验证，清晰度、线路和互动消息以平台实际提供的内容为准。

| 操作 | 快捷键 |
| --- | --- |
| 搜索 | Windows 和 Linux `Ctrl + F` · macOS `⌘ + F` |
| 暂停或重新连接直播 | `空格` |
| 静音、调节音量 | `M`、`↑` / `↓` |
| 清晰度、线路 | `Q`、`N` |
| 弹幕、播放信息 | `D`、`I` |
| 铺满窗口、全屏、小窗 | `W`、`F`、`T`，Linux 的小窗置顶由窗口管理器控制 |
| 关闭面板、退出全屏或返回 | `Esc` |

### 账号登录与自动验证

桌面版（Windows、macOS、Linux）、Android（手机与 TV）及 iOS 均已统一支持哔哩哔哩、斗鱼、虎牙和抖音四个平台的账号管理：

- **Web 登录**：通过临时隔离的原生 WebView（WebView2 / WKWebView / WebKitGTK / Android WebView）访问官方登录页并采集必备 Cookie，关闭即销毁临时会话目录（Android TV 不内嵌 WebView，可通过 B 站扫码、四平台 Cookie 弹框或局域网同步登录）。
- **扫码登录**：哔哩哔哩使用原生二维码轮询协议；斗鱼、虎牙和抖音在桌面、Android 手机与 iOS 端打开隔离官方登录页扫码。
- **Cookie 登录**：各端均通过掩码输入弹框手动输入或粘贴本人账号的 Cookie（抖音亦兼容单个访客 `ttwid`），不会直接静默读取剪贴板，也不会回显内容。
- **自动保存与验证**：登录成功后自动加密保存至本机（桌面端使用系统凭据库中的 32 字节主密钥配合 AES-256-GCM 密封文件 `accounts/*.sealed`，Android 使用 AndroidKeyStore，iOS 使用本机 Keychain），每次启动或回到前台自动核验，退出登录一步清空。

Cookie 等同于登录凭据，请勿分享给他人；提交问题时也不要附带登录二维码或 Cookie。

### 备份、迁移与同步

在侧栏打开「同步」，可以与 [Simple Live Flutter 版](https://github.com/xiaoyaocz/dart_simple_live) 交换数据。桌面端使用独立数据库，导入前会显示预览。ZIP、JSON 和 WebDAV 备份均不会包含账号或 Cookie；在可信局域网内，可通过「局域网同步」向对方发送四个平台的账号，接收端需手动确认核验后才会写入。

| 需要做什么 | 操作 |
| --- | --- |
| 迁移关注列表 | 在「关注」页导入 JSON 文件，或复制另一端导出的文本后点「粘贴导入」。已有标签会随关注一起迁移 |
| 备份或恢复多份列表 | 在「本地」导出 ZIP，或打开 `backup.zip` 一键合并全部（也可逐项预览恢复）。空标签与删除状态也会保留 |
| 迁移设置 | 在「本地」导入或导出 `simple_live_config.json`，迁移兼容的界面、播放、弹幕设置与屏蔽词 |
| 同一网络内传输 | 进入「局域网同步」自动开启监听，选择发现的设备、输入 IP 或扫码后点「一键双向同步」（默认自动合并并支持撤销；覆盖、账号与 WebDAV 配置保留一次确认） |
| 使用自己的 WebDAV | 填写 HTTPS 或内网局域网 HTTP 地址（凭据加密保存），一键双向同步 `simple_live_app/backup.zip`，并可开启启动/变更自动同步 |
| 迁移聚合直播 UWP 数据 | 关闭旧应用，备份数据库或 `settings.dat`，在 Windows 的「设置 → 导入 UWP 数据」中选择快照 |

合并观看历史时保留时间较新的记录。屏蔽词最多 256 个，超出上限时请先精简词表。整表覆盖会移除来源中没有的记录，确认前请核对数量。最近一次本地列表合并或覆盖可在「本地」撤销。配置导入和其他设备上的修改无法通过此操作撤销。

局域网传输使用明文 HTTP，请只在可信网络中开启。离开局域网页面会停止接收。如未发现设备，请检查系统的本地网络权限、UDP `23235` 和 TCP `23234` 端口，或手动输入 IP。

**跨端备份注意事项**　桌面版不会将账号、Cookie 或 WebDAV 密码写入备份。上传 ZIP 会替换整个远端文件，包括原 Flutter 备份中的账号和设置。Flutter 版导入配置时也会重建原设置，请先另存原文件。WebDAV 的用户名和密码可在 Windows 凭据管理器、macOS 钥匙串或 [Linux 系统密钥环](docs/build.md#本地数据与凭据)中按页面提示配置。

## 🛠 开发与反馈

项目使用 Rust、[GPUI](https://github.com/zed-industries/gpui) 和 [FFmpeg](https://ffmpeg.org/)。安装对应平台的依赖并配置 FFmpeg 后，在仓库根目录执行以下命令即可启动。

```sh
cargo run --locked --release
```

- [构建、测试和发布](docs/build.md) · [仓库结构与协作约定](AGENTS.md)
- [提交问题](https://github.com/xiaoyaocz/simple_live_desktop/issues/new/choose)时请附上客户端版本、系统、平台和复现步骤。请勿上传登录二维码、Cookie、带签名的直链、数据库或设置快照。
- 感谢 [AllLive](https://github.com/xiaoyaocz/AllLive)、[Simple Live](https://github.com/xiaoyaocz/dart_simple_live) 以及 [Streamlink](https://github.com/streamlink/streamlink) 等项目提供的实现与参考。完整许可说明见[第三方声明](THIRD_PARTY_NOTICES.md)。

## 📄 许可与声明

本项目采用 [GNU GPL 第 3 版](LICENSE)（`GPL-3.0-only`）。作者倡议将项目用于个人使用、学习和交流，不鼓励商用。该倡议不构成额外的许可限制，GPL 授予的商业使用权不受影响。

本项目是独立的第三方客户端，与各直播平台无隶属关系。直播内容、平台标志及截图中的封面归相应权利人所有。使用时请遵守各平台规则并尊重内容创作者的权益。
