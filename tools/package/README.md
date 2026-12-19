# simple_live_desktop · Windows x64

从开始菜单启动，或在完整解压的目录中双击 `simple_live_desktop.exe`。播放需要可用的 D3D11 图形设备。若启动器提示文件缺失或校验失败，请重新安装或完整解压。

按 **Ctrl+F** 搜索主播或粘贴公开直播间链接。播放时按 **空格** 暂停或继续，**Q** 选择清晰度，**N** 切换线路，**D** 切换弹幕，**F** 全屏，**T** 小窗。按 **Esc** 退出当前面板或返回。

## 许可与来源

- 可在 GitHub 查阅[项目源码](https://github.com/xiaoyaocz/simple_live_desktop)，程序目录下附有[项目许可证](LICENSE)及[第三方声明](THIRD_PARTY_NOTICES.md)。请勿公开分享账号凭据、直播流地址或包含个人记录的数据文件。
- 本程序使用 [FFmpeg](https://ffmpeg.org/) 动态库，按 GNU LGPL 2.1 或更高版本授权。对应源码见同一 Release 的 `ffmpeg-windows-x64.tar.gz`，构建方法及许可见 [FFmpeg 说明](licenses/ffmpeg/README.md)。如需替换或调试 ABI 兼容的动态库，请直接运行 `simple_live_desktop-cli.exe`。
- [Rust 依赖索引](licenses/rust/index.json)列出了第三方库及其许可文件，另附 [Rust 标准库版权](licenses/rust/COPYRIGHT-library.html)与[待复核清单](licenses/review.json)。
- Microsoft Visual C++ 运行库版权归 Microsoft Corporation 所有，详见 [msvc.json](licenses/msvc.json)。
- [文件清单](manifest.json)包含程序和运行库的导入项、文件大小及 SHA-256。校验值可用于核对内容，无法证明发布者身份。
