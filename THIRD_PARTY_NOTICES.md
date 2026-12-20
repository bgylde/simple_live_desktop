# 第三方许可与素材来源

Simple Live 桌面版沿用 [dart_simple_live 的图标设计](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/assets/logo_400.png)，为蓝色图形加入渐变和波浪折面，macOS 版另加白色圆角底。原项目采用 [GPL-3.0 许可](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/LICENSE)。

本项目沿用了 [AllLive](https://github.com/xiaoyaocz/AllLive) 的部分界面素材和协议实现。原项目的 MIT 许可全文附在下方。站点名称、标志和截图中的直播封面归相应权利人所有，使用这些标志仅用于识别支持的平台。项目许可不授予第三方商标或直播内容的使用权。

## 随程序分发的组件

- 界面使用 [GPUI](https://github.com/zed-industries/gpui)。Windows 版对 D3D11 合成层做了小幅修改，见 [修改说明](vendor/gpui_renderer_d3d11/NOTICE.txt) 和 [Apache-2.0 许可](vendor/gpui_renderer_d3d11/LICENSE-APACHE)。
- 播放器动态链接 [FFmpeg](https://ffmpeg.org/)。发行版使用 LGPL-2.1-or-later 构建，随包附上构建脚本与许可，匹配的源码归档与安装包在同一 Release 提供。
- Linux 的 [FFmpeg 构建脚本](tools/build-ffmpeg-linux.sh) 使用同一份上游源码，并启用 libswscale、NVDEC 和 VA-API。构建使用系统的 [nv-codec-headers](https://github.com/FFmpeg/nv-codec-headers) 和 [libva](https://github.com/intel/libva) 开发文件。显卡驱动由系统提供。
- Linux 窗口通过 GPUI 的 wgpu 后端绘制，音频通过 [libpulse-binding](https://crates.io/crates/libpulse-binding) 连接系统 PulseAudio 服务，系统密钥环通过 [oo7](https://crates.io/crates/oo7) 访问。便携包的许可位于 `licenses/`，Debian 安装包的许可位于 `/usr/share/doc/simple-live-desktop/licenses/`。FFmpeg 对应源码附件为 `ffmpeg-linux-source.tar.gz`。
- 斗鱼弹幕通过 [native-tls](https://crates.io/crates/native-tls) 使用 Windows 的 Schannel、macOS 的 Security Framework 或 Linux 的系统 [OpenSSL](https://openssl-library.org/)。
- 局域网传输与备份格式参考 [Simple Live Flutter 版](https://github.com/xiaoyaocz/dart_simple_live/tree/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/lib)。网卡枚举使用 [if-addrs](https://github.com/messense/if-addrs)，ZIP 读写使用 [zip](https://github.com/zip-rs/zip2)，两者均提供 MIT 许可。
- 各平台安装包中的 `licenses/` 目录包含 Rust 运行依赖清单、许可文本和原生运行库说明。macOS 对应目录位于应用包的 `Contents/Resources/` 下。

## AllLive 的 MIT 许可

~~~text
MIT License

Copyright (c) 2021 xiaoyaocz

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
~~~
