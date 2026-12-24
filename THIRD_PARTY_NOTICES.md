# 第三方许可与素材来源

Simple Live 桌面版、Android 版和鸿蒙版沿用 [dart_simple_live 的图标设计](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/assets/logo_400.png)，为蓝色图形加入渐变和波浪折面，macOS、Android 手机和 Android TV 的启动图标另加白色圆角底。原项目采用 [GPL-3.0 许可](https://github.com/xiaoyaocz/dart_simple_live/blob/613574f161cc248c97f25c529400c21a8da500fc/LICENSE)。

本项目沿用了 [AllLive](https://github.com/xiaoyaocz/AllLive) 的部分界面素材和协议实现。原项目的 MIT 许可全文附在下方。站点名称、标志和截图中的直播封面归相应权利人所有，使用这些标志仅用于识别支持的平台。项目许可不授予第三方商标或直播内容的使用权。

README 中的系统图标取自 [Simple Icons 11.15.0](https://github.com/simple-icons/simple-icons/tree/11.15.0/icons)（[CC0 1.0](https://github.com/simple-icons/simple-icons/blob/11.15.0/LICENSE.md)）。本项目调整了配色和尺寸，并为 Android TV 和 iOS 图标添加了外框或底色。各平台商标归相应权利人所有。

## 桌面版组件

- 界面使用 [GPUI](https://github.com/zed-industries/gpui)。Windows 版对 D3D11 合成层做了小幅修改，见 [修改说明](vendor/gpui_renderer_d3d11/NOTICE.txt) 和 [Apache-2.0 许可](vendor/gpui_renderer_d3d11/LICENSE-APACHE)。
- 桌面端网页登录助手使用 [wry](https://github.com/tauri-apps/wry)（选用 Apache-2.0 或 MIT）和 [tao](https://github.com/tauri-apps/tao)（Apache-2.0）复用系统原生 WebView2、WKWebView 或 WebKitGTK，不打包 Chromium。
- 播放器动态链接 [FFmpeg](https://ffmpeg.org/)。发行版使用 LGPL-2.1-or-later 构建，随包附上构建脚本与许可，匹配的源码归档与安装包在同一 Release 提供。
- Linux 的 [FFmpeg 构建脚本](tools/build-ffmpeg-linux.sh) 使用同一份上游源码，并启用 libswscale、NVDEC 和 VA-API。构建使用系统的 [nv-codec-headers](https://github.com/FFmpeg/nv-codec-headers) 和 [libva](https://github.com/intel/libva) 开发文件。显卡驱动由系统提供。
- Linux 窗口通过 GPUI 的 wgpu 后端绘制，音频通过 [libpulse-binding](https://crates.io/crates/libpulse-binding) 连接系统 PulseAudio 服务，系统密钥环通过 [oo7](https://crates.io/crates/oo7) 访问。便携包的许可位于 `licenses/`，Debian 安装包的许可位于 `/usr/share/doc/simple-live-desktop/licenses/`。FFmpeg 对应源码附件为 `ffmpeg-linux-source.tar.gz`。
- 斗鱼弹幕通过 [native-tls](https://crates.io/crates/native-tls) 使用 Windows 的 Schannel、macOS 的 Security Framework 或 Linux 的系统 [OpenSSL](https://openssl-library.org/)。
- 局域网传输与备份格式参考 [Simple Live Flutter 版](https://github.com/xiaoyaocz/dart_simple_live/tree/613574f161cc248c97f25c529400c21a8da500fc/simple_live_app/lib)。网卡枚举使用 [if-addrs](https://github.com/messense/if-addrs)，ZIP 读写使用 [zip](https://github.com/zip-rs/zip2)，两者均提供 MIT 许可。
- 各平台安装包中的 `licenses/` 目录包含 Rust 运行依赖清单、许可文本和原生运行库说明。macOS 对应目录位于应用包的 `Contents/Resources/` 下。

## Android TV 与手机本地构建

- Android TV 通过 [desugar_jdk_libs 2.1.5](https://dl.google.com/dl/android/maven2/com/android/tools/desugar_jdk_libs/2.1.5/desugar_jdk_libs-2.1.5.pom) 提供 Android 6 缺少的 Java API。随包附带 GPL-2.0 与 Classpath 例外的[许可正文](tools/package/notices/upstream/desugar_jdk_libs/LICENSE.txt)，另见[上游源码](https://github.com/google/desugar_jdk_libs)。

- 跨语言接口使用 [UniFFI 0.30.0](https://github.com/mozilla/uniffi-rs/tree/47cb43774d7d4dc2fb13225fb95fb1eb24efa893)（MPL-2.0）和 [JNA 5.17.0](https://github.com/java-native-access/jna/tree/5.17.0)（选用 Apache-2.0）。另附 JNA 所含 [libffi 的版权与许可](https://github.com/java-native-access/jna/blob/5.17.0/native/libffi/LICENSE)。
- 界面、图像与播放使用 AndroidX Activity、RecyclerView、[Coil](https://github.com/coil-kt/coil/tree/2.7.0) 和 [AndroidX Media3](https://github.com/androidx/media/tree/1.6.1)。运行依赖还包括 Kotlin 标准库、协程、Guava、[OkHttp](https://github.com/square/okhttp/tree/parent-4.12.0) 和 Okio，以上组件均附 Apache-2.0 许可。OkHttp 内含的 [Public Suffix List](https://publicsuffix.org/list/) 另适用 MPL-2.0，保留其原始 NOTICE。
- 手机界面使用 Jetpack Compose、Material 3、Material Icons Core 与 Extended、AndroidX WindowManager 和 Coil Compose。界面运行依赖包括 AndroidX Graphics Path、Accompanist Drawable Painter 和 JSpecify，以上组件均附 Apache-2.0 许可。两个应用分别按各自的运行依赖生成清单。
- 手机端同步二维码使用 [ZXing Core 3.5.3](https://github.com/zxing/zxing/tree/zxing-3.5.3/core) 和 [ZXing Android Embedded 4.3.0](https://github.com/journeyapps/zxing-android-embedded/tree/v4.3.0)，附 Apache-2.0 许可。
- MediaCodec 和 AudioTrack 由 Android 系统提供。当前 APK 未包含 FFmpeg。调试与测试中的 FLV、HLS 由构建机 FFmpeg 从内置图案和正弦波合成，不含直播录制内容。
- APK 的 `assets/licenses/` 下有项目许可、本声明、`rust/index.json`、`gradle/index.json` 及各索引指向的许可文件。完整版本、来源和核对范围见[收集说明](docs/android-notices.md)。对外分发前还需核对 `review.json` 的事项和实际打包内容。

## 鸿蒙版组件

鸿蒙版使用系统提供的 AVCodec、OHAudio 和 HUKS。HAP 的 `resources/rawfile/licenses/` 目录包含项目许可、本声明、Rust 依赖索引及许可文件，分发前需核对其中的 `review.json` 和实际打包内容。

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
