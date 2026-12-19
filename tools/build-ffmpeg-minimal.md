# simple_live_desktop 的 Windows FFmpeg 动态库

simple_live_desktop 使用 [FFmpeg](https://ffmpeg.org/) 的库，按 [GNU LGPL 2.1 或更高版本](https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html) 提供。安装后的许可证全文见同目录 `COPYING.LGPLv2.1`，上游组件说明见 `LICENSE.md`。这四个 DLL 可按相同 ABI 替换，替换后可直接运行 `simple_live_desktop-cli.exe`。此构建没有修改 FFmpeg 源码。

## 版本和源码

打包时固定 [上游提交](https://github.com/FFmpeg/FFmpeg/commit/989534991c8d2367cceb9754ac572b8dfb6723a6)，版本为 n8.1.4-42-g989534991c。匹配的原始源码包为同一 Release 下的 `ffmpeg-windows-x64.tar.gz`，也可以从 [FFmpeg 官方仓库下载该提交的完整源码](https://codeload.github.com/FFmpeg/FFmpeg/tar.gz/989534991c8d2367cceb9754ac572b8dfb6723a6)。SHA-256 为 `A6BEE51A50591E82561EFD448282D839AE0CC6206CEDE770AB1B1EBD79F0682E`。脚本会先校验压缩包，再解压编译。若上游更改压缩格式导致哈希变化，请将随版本提供的原始源码包重命名为 `ffmpeg.tar.gz` 并放到工作目录。

## 构建和核验

使用 Windows x64、PowerShell 7.2+ 和 MSYS2 MINGW64。需要 MSYS2 基础工具、`bsdtar`、`mingw-w64-x86_64-gcc`、`mingw-w64-x86_64-binutils` 和 `mingw-w64-x86_64-winpthreads`。仅编译时需要 MSYS2。在包含重建脚本的目录执行以下命令。

```powershell
& .\build-ffmpeg-minimal.ps1 -MsysRoot C:\msys64 -WorkDir "$PWD\ffmpeg-work" -Jobs 6
Get-Content -Raw .\ffmpeg-work\sdk\share\licenses\ffmpeg\build.json
```

在仓库根目录也可以执行 `& .\tools\build-ffmpeg-minimal.ps1`，使用默认工作目录 `target/ffmpeg-windows`。请使用没有既有 src、build、tools、sdk 子目录的新工作目录。全部下载均在其中缓存，可预置源码及以下三个 [MSYS2 归档包](https://repo.msys2.org/) 离线重建。包名、仓库路径和 SHA-256 均固定在脚本及构建清单中。

- GNU Make 4.4.1-2
- GNU diffutils 3.12-1
- NASM 2.16.03-1

输出目录为 `sdk/bin`、`sdk/include`、`sdk/lib`。构建日志为 `configure.log`、`make.log`、`install.log`。仅当已有同一脚本生成的受信任构建目录时，可以传 `-ReuseBuild` 重新运行探针、刷新交付资料。该选项不重新编译 FFmpeg，也不验证先前的源码目录是否被修改。

- 运行时只有 avcodec 62.28.104、avformat 62.12.104、avutil 60.26.104、swresample 6.3.104 四个 FFmpeg 库。保留 H.264 与 HEVC 软解及两者的 D3D11VA 路径、AAC、音频重采样、FLV、MOV/MP4、Matroska/WebM、MPEG-TS，以及 H.264、HEVC、AAC 和 AAC LATM parser。
- 启用 file、HTTP、HTTPS、TCP、TLS 与 Windows SChannel。该版 configure 在 SChannel 支持 DTLS 时还会启用 DTLS 和 UDP。播放器的网络入口使用受控 HTTP(S) 与自定义 AVIO，本地解封装只允许 file。
- 关闭 GPL、nonfree、编码器、输出封装、滤镜、采集设备、swscale 和命令行工具。构建工具及样本生成工具不随播放器运行。采用 Windows 线程与 x86 SIMD 运行时检测。
- MinGW 的计时和休眠函数会引入 winpthreads。make 指定 `EXTRALIBS=-l:libwinpthread.a`，将所需函数静态链入 avutil，随附 `COPYING.winpthreads`。GCC 运行库的例外条款及对应文本见 `COPYING.RUNTIME` 和 `COPYING3`。
- GCC 在 make 阶段用 `-ffile-prefix-map` 把构建机源码路径统一为 `ffmpeg`，避免将本机路径带入 DLL。此项经 ECFLAGS 传递，防止运行库中的 configure 参数嵌入绝对路径。升级后旧构建需重新编译。
- `build.json` 记录编译器、链接器、配置参数、运行时配置、DLL 文件大小、导入项与 SHA-256。探针检查版本、许可字符串、解码器、H.264 的 D3D11 设备及像素格式声明、文件和网络协议、输入格式、重采样器，以及编码器和输出封装为空。实际硬解输出、网络行为和播放器回归需另测。工具链版本变化可能改变 DLL 哈希。

## 分发前复核

按 [FFmpeg 官方许可说明](https://ffmpeg.org/legal.html) 复核发行材料。同一发布位置另附与 DLL 对应的原始源码包、此说明、构建脚本及清单。在下载页、关于页面和许可材料中保留 FFmpeg 署名、许可和相应源码入口。单独复核其他依赖、应用条款、商店及编解码相关要求。
