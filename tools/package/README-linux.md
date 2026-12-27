# Simple Live · Linux x86_64

使用 Debian 安装包时，从应用菜单启动 Simple Live，或在终端运行 `simple_live_desktop`。使用便携包时，完整解压后在解压目录运行 `./simple_live_desktop`。请保留同目录下的 `lib/`。两种方式默认都将用户数据保存到 `$XDG_DATA_HOME/simple_live_desktop`，默认位置是 `~/.local/share/simple_live_desktop`。

如需启用便携模式，请在程序目录新建 `data` 文件夹或空文件 `.portable`，数据库与配置文件将保存在程序目录下的 `data` 中。账号与 WebDAV 凭据主密钥仍由本机 Secret Service 密钥环保护，跨电脑拷贝目录时收藏、历史与设置会保留，账号与 WebDAV 密码需在新机器重新登录。

桌面需要 Wayland 或 X11、可用的 Vulkan 或 OpenGL 驱动、中文字体和 PulseAudio 兼容服务。请安装适用于显卡的解码驱动并检查设备访问权限。按 **I** 查看实际解码器。如果硬解不可用，自动模式可回退到软件解码。保存登录状态和使用 WebDAV 凭据需要已解锁的 Secret Service 密钥环。

按 **Ctrl+F** 搜索主播或粘贴公开直播间链接。播放时按 **空格** 暂停或继续，**Q** 选择清晰度，**N** 切换线路，**D** 切换弹幕，**F** 全屏，**T** 小窗，**Esc** 关闭面板或返回。

## 许可与来源

- [项目源码和构建指南](https://github.com/xiaoyaocz/simple_live_app) · [项目许可证](LICENSE) · [第三方声明](THIRD_PARTY_NOTICES.md)
- 程序动态链接 FFmpeg，按 GNU LGPL 2.1 或更高版本授权。对应源码见同一 Release 的 `ffmpeg-linux-source.tar.gz`。可按[构建说明](licenses/ffmpeg/SOURCE.txt)重新生成 ABI 兼容的共享库并替换便携包中的同名文件。另附[许可](licenses/ffmpeg/COPYING.LGPLv2.1)与[构建配置](licenses/ffmpeg/so-runtime.json)。
- [Rust 依赖索引](licenses/rust/index.json)列出了第三方库及其许可文件，另附 [Rust 标准库版权](licenses/rust/COPYRIGHT-library.html)与[待复核清单](licenses/review.json)。
