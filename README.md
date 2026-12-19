<div align="center">

<img src="crates/player-ui/assets/simple_live_desktop.png" width="112" height="112" alt="simple_live_desktop 图标">

# Simple Live Desktop

**用 Rust 重写的聚合直播客户端，专注于快速启动和流畅播放**

[![Windows x64](https://img.shields.io/badge/Windows-x64-0078D4)](#下载与安装)
[![macOS Apple Silicon](https://img.shields.io/badge/macOS-Apple%20Silicon-333333?logo=apple)](#下载与安装)
[![Rust](https://img.shields.io/badge/Rust-GPUI-B75735?logo=rust&logoColor=white)](Cargo.toml)
[![GPL](https://img.shields.io/badge/License-GPL--3.0--only-8A3891?logo=gnu&logoColor=white)](LICENSE)

[下载安装包](https://github.com/xiaoyaocz/simple_live_desktop/releases) · [性能实测](#性能实测) · [使用指南](#快速上手) · [从源码构建](docs/build.md) · [反馈问题](https://github.com/xiaoyaocz/simple_live_desktop/issues)

</div>

Simple Live Desktop 由AI使用Rust编写。

桌面端用 Rust 重写后，界面由 GPUI 绘制，播放器通过 FFmpeg 调用系统硬件解码。性能优化的目标是缩短启动时间，让高帧率直播和弹幕同时流畅显示，并降低长时间观看时的 CPU 和内存占用。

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
- **看直播**　在主窗口播放，也可以为不同直播间打开独立窗口。支持切换清晰度、线路、全屏和置顶小窗。
- **看弹幕**　调整弹幕大小、速度和透明度，按关键词屏蔽消息。暂停视频时仍可阅读互动列表。
- **管关注**　按开播状态查看关注，找回最近看过的房间。关注、历史和屏蔽词可以分别导出，合并前可预览。

<a id="性能实测"></a>

## ⚡ 性能实测

### Windows 11

在同一台电脑上，三款客户端进入同一直播间，选择相同2K清晰度和线路，最大化窗口并开启弹幕和聊天栏。每款播放稳定后连续采样 **5 分钟**。

| 客户端 | 启动时间 | 平均 CPU | CPU P95 | 平均内存 | 峰值内存 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Simple Live Desktop 0.1.0（Rust） | 782 ms | 2.15% | 2.64% | 150.8 MiB | 156.0 MiB |
| 聚合直播 UWP 2.3.6 | 862 ms | 2.38% | 6.54% | 364.7 MiB | 393.9 MiB |
| Simple Live 1.11.5（Flutter） | 1583 ms | 6.00% | 7.03% | 542.4 MiB | 602.6 MiB |

这次测试中，Rust 版平均工作集比 UWP 版低约 **59%**，比 Flutter 版低约 **72%**。

**Rust 版播放表现**　这 5 分钟内，播放器使用硬件解码播放 2560 × 1440 的 H.264 直播流，平均每秒提交 **60.13 个独立视频帧**，因超时丢弃的帧数为 **0**。

<a id="下载与安装"></a>

## 📦 下载与安装

在 [GitHub Releases](https://github.com/xiaoyaocz/simple_live_desktop/releases) 选择对应系统的附件，也可按[构建指南](docs/build.md)自行编译。

| 系统 | 下载文件 | 使用方式 |
| --- | --- | --- |
| Windows x64 | `*-windows-x64-setup.exe` | 运行安装程序，从开始菜单打开 |
| Windows x64 免安装版 | `*-windows-x64.zip` | 完整解压，双击 `simple_live_desktop.exe` |
| macOS · Apple Silicon | `*-macos-arm64.dmg` | 打开磁盘映像，将应用拖入“应用程序” |

Windows 需要支持 D3D11 的图形设备。播放器优先使用 Windows D3D11VA 或 macOS VideoToolbox，遇到兼容性问题可以在设置里切换到软件解码。安装包已包含所需的 FFmpeg 动态库。

Windows 安装包未进行代码签名，macOS 应用使用临时签名，未经 Apple 公证。请从可信来源下载，可用同名 `.sha256` 文件核对下载完整性。

<a id="快速上手"></a>

## ⌨️ 快速上手

在首页选择平台，点击搜索按钮并输入主播名、房间号或直播间链接。若某个平台限制匿名搜索，可尝试直接打开公开房间链接。部分房间需要登录或在原站完成验证，清晰度、线路和互动消息以平台实际提供的内容为准。

| 操作 | 快捷键 |
| --- | --- |
| 搜索 | Windows `Ctrl + F` · macOS `⌘ + F` |
| 暂停或重新连接直播 | `空格` |
| 静音、调节音量 | `M`、`↑` / `↓` |
| 清晰度、线路 | `Q`、`N` |
| 弹幕、播放信息 | `D`、`I` |
| 铺满窗口、全屏、置顶小窗 | `W`、`F`、`T` |
| 关闭面板、退出全屏或返回 | `Esc` |

### 从旧版本迁移

新版使用独立的数据目录，不会自动读取旧版的账号和数据库。已有 Simple Live 用户可在“数据同步”中导入导出的列表。Windows 版也可在“设置 → 导入 UWP 数据”中选择关闭旧应用后备份的数据库或 `settings.dat`，预览并确认后再导入。账号需要重新登录。

## 🛠 开发与反馈

项目使用 Rust、[GPUI](https://github.com/zed-industries/gpui) 和 [FFmpeg](https://ffmpeg.org/)。安装对应平台的依赖并配置 FFmpeg 后，在仓库根目录执行以下命令即可启动。

```sh
cargo run --locked --release
```

- [构建、测试和标签发布](docs/build.md) · [仓库结构与协作约定](AGENTS.md)
- [提交问题](https://github.com/xiaoyaocz/simple_live_desktop/issues/new/choose)时请附上客户端版本、系统、平台和复现步骤。请勿上传登录二维码、Cookie、带签名的直链、数据库或设置快照。
- 感谢 [AllLive](https://github.com/xiaoyaocz/AllLive)、[Simple Live](https://github.com/xiaoyaocz/dart_simple_live) 以及 [Streamlink](https://github.com/streamlink/streamlink) 等项目提供的实现与参考。完整许可说明见[第三方声明](THIRD_PARTY_NOTICES.md)。

## 📄 许可与声明

本项目采用 [GNU GPL 第 3 版](LICENSE)（`GPL-3.0-only`）。作者倡议将项目用于个人使用、学习和交流，不鼓励商用。该倡议不构成额外的许可限制，GPL 授予的商业使用权不受影响。

本项目是独立的第三方客户端，与各直播平台无隶属关系。直播内容、平台标志及截图中的封面归相应权利人所有。使用时请遵守各平台规则并尊重内容创作者的权益。
