<h1 align="center"><img src="crates/player-ui/assets/simple_live_desktop.png" width="36" alt="" align="top"> Simple Live</h1>

<p align="center">Rust+原生构建的全新聚合直播客户端</p>

<p align="center">
  <a href="https://github.com/xiaoyaocz/simple_live_app/releases"><strong>下载应用</strong></a> ·
  <a href="#支持平台">支持平台</a> ·
  <a href="#从源码构建">从源码构建</a> ·
  <a href="https://github.com/xiaoyaocz/simple_live_app/issues/new/choose">反馈问题</a>
</p>

![Simple Live 在 Windows、iPhone、Android TV、鸿蒙手机和 Android 平板上的推荐、分类与直播间界面](docs/images/simple-live.webp)

- **找直播**　浏览推荐和分类，搜索主播、房间号，或直接粘贴直播间链接。
- **看直播**　切换清晰度和线路，调整弹幕大小、速度和透明度，按关键词屏蔽弹幕。
- **同步与迁移**　通过可信局域网或 WebDAV 同步关注、历史和屏蔽词，也可导入旧版备份。

## 支持平台

| 平台 | 适用版本 | 设备与架构 |
| --- | :---: | --- |
| <img src="docs/images/platforms/windows.svg" width="20" height="20" alt="" align="top"> Windows | 10 / 11 | x64，支持 Direct3D 11 |
| <img src="docs/images/platforms/apple.svg" width="20" height="20" alt="" align="top"> macOS | 15.0+ | Apple 芯片（arm64） |
| <img src="docs/images/platforms/linux.svg" width="20" height="20" alt="" align="top"> Linux | Ubuntu 24.04（构建基线） | x86_64，Wayland 或 X11 |
| <img src="docs/images/platforms/android.svg" width="20" height="20" alt="" align="top"> Android | 7.0+ | 手机、平板 |
| <img src="docs/images/platforms/android-tv.svg" width="20" height="20" alt="" align="top"> Android TV | 6.0+ | 电视、电视盒子 |
| <img src="docs/images/platforms/ios.svg" width="20" height="20" alt="" align="top"> iOS / iPadOS | 17.0+ | iPhone、iPad |
| <img src="docs/images/platforms/harmonyos.svg" width="20" height="20" alt="" align="top"> HarmonyOS | 5.0+ | 手机、折叠屏、平板、二合一电脑 |

## 下载与安装

各端可用的安装包以 [GitHub Releases](https://github.com/xiaoyaocz/simple_live_app/releases) 为准。

- **桌面**　Windows 选 `setup.exe` 或 `.zip`，macOS 选 `.dmg`，Linux 选 `.deb` 或 `.tar.gz`。便携包请完整解压。
- **Android**　手机和平板选 `android-universal.apk`，电视和盒子选 `android-tv-universal.apk`。
- **iOS 和鸿蒙**　`ios-nosign.ipa` 和 `harmonyos-nosign.hap` 安装前需自行签名。

## 从源码构建

各端共用 Rust 核心。构建和测试步骤见[桌面端](docs/build.md)、[Android 与 TV](docs/android.md)、[iOS](docs/ios.md) 和[鸿蒙](docs/harmonyos.md)。

## 许可与致谢

本项目采用 [GPL-3.0-only](LICENSE)。作者倡议非商业使用，该倡议不构成额外许可限制。

Simple Live 是独立的第三方客户端，直播内容和平台标志归各自权利人所有。感谢 [AllLive](https://github.com/xiaoyaocz/AllLive)、[Simple Live Flutter 版](https://github.com/xiaoyaocz/dart_simple_live) 和 [Streamlink](https://github.com/streamlink/streamlink)。详见[第三方声明](THIRD_PARTY_NOTICES.md)。
