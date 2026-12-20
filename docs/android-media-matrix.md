# Android 离线媒体矩阵

[生成工具](../tools/android-media-matrix.py) 提供开发文档第 9.2 节的本地回放输入。输出在 `target/android-matrix/`，与[调试包的 360p 资产](../tools/android-fixtures.py) 分开。工具独立运行，不连接直播站点，不修改 APK 或启动模拟器。

## 生成

从仓库根目录执行。需要 Python 3.11 或更新版本，`PATH` 中有可执行的 `ffmpeg` 和 `ffprobe`。FFmpeg 应支持 lavfi、libx264、AAC 和 HLS。仅 `--hevc` 需要 libx265 和支持 HEVC 的增强型 FLV 复用器。

```powershell
# 默认只生成 1280×720、30 fps
python -B -X utf8 tools/android-media-matrix.py
# 按需选择多组，串行生成
python -B -X utf8 tools/android-media-matrix.py --profiles 720p 1080p30 1080p60
# 可选 3840×2160、30 fps，另加 HEVC
python -B -X utf8 tools/android-media-matrix.py --profiles 4k --hevc
```

`1080p30`、`1080p60` 均为 1920×1080。每档独立写入同名目录。启用 HEVC 后目录名加 `-hevc`，保留原有 AVC 版。重新运行会替换同一档的生成结果，请把回放记录保存在其他目录。大型样本需要为新旧两份输出留出空间。

## 输入与检查

基础视频为 12 秒动态 `testsrc2`，8 位 YUV 4:2:0，无 B 帧，编码器单线程，CRF 26。音频为 440 Hz 正弦音，48 kHz 双声道 AAC，目标码率 64 kbit/s。普通样本每两秒一个关键帧。HLS 直接复用同一编码的音视频包，每个播放列表有六个分片并带结束标记。

| 入口文件 | 具体检查 |
| --- | --- |
| `avc.flv` | AVC 和 AAC，视频包总数等于帧率乘以 12 |
| `avc-hls-ts/index.m3u8` | 检查每个 TS 分片的同步字节和整条播放列表的时间戳 |
| `avc-hls-fmp4/index.m3u8` | 核对初始化段、播放列表引用及每个媒体分片的首个 MP4 box |
| `long-gop.flv` | 重新编码，关键帧只出现在视频起点和第 6 秒 |
| `no-audio.flv` | 移除音轨，只保留原 AVC 视频 |
| `timestamp-jump.flv` | 从第 6 秒的关键帧开始，音视频标签时间戳同时向前增加 7 秒 |
| `truncated.flv` | 在第 6 秒的关键帧标签负载中间截断，完整视频包应恰好覆盖前 6 秒 |
| `hevc.mp4`、`hevc-hls-ts/index.m3u8`、`hevc-hls-fmp4/index.m3u8` | 仅 `--hevc`，检查 HEVC/AAC 和两种 HLS 分片 |
| `hevc.flv` | 仅 `--hevc`，将相同 HEVC/AAC 压缩包复用为增强型 FLV 的 `hvc1` 视频标签 |
| `hevc-legacy.flv` | 仅 `--hevc`，将上一项的零合成偏移视频标签转换为旧式 CodecID 12，保留压缩数据和音频标签。检查序列头、标签长度和帧数，删除已失效的脚本索引 |

除旧式 CodecID 12 外，每个入口用 ffprobe 读包，核对封装、轨道、编解码、分辨率、像素格式、帧率、关键帧位置、视频 PTS/DTS、音频时间戳间隔和音视频末包时间差。旧式样本的格式指标引用增强型文件的读包结果，清单用 `reference` 标明来源。各容器起点可能不同，时间戳以各自首包为基准。截断文件头中可能仍有完整时长。工具按实际读包数核对截断点，允许 ffprobe 另外报告一个标记损坏的末包。

每个目录的 `manifest.json` 保存场景检查结果、截断字节偏移、工具版本、生成脚本 SHA-256、各媒体文件大小和 SHA-256。`reported_video_packets` 包含 ffprobe 报告的残包，`video_packets` 只计完整包。`SHA256SUMS` 另含清单本身的摘要。把 HLS 目录整体复制到回放环境，先核对文件摘要。

```powershell
$root = 'target/android-matrix/720p'
Get-Content "$root/SHA256SUMS" | ForEach-Object {
    $expected, $file = $_ -split '  ', 2
    if ((Get-FileHash "$root/$file" -Algorithm SHA256 -ErrorAction Stop).Hash -ne $expected) {
        throw "SHA-256 校验失败 $file"
    }
}
```

## 本机记录与范围

Windows 上使用 FFmpeg 和 ffprobe 7.1.1-full_build-www.gyan.dev，连续生成两次 720p 档。7 个入口通过检查，20 个媒体文件共 22,091,504 字节。两次 `SHA256SUMS` 相同，逐一复核 21 个摘要通过。基础 `avc.flv` 的 SHA-256 为 `29ea2aafb8d8d2c38ec9e091133f76cc7314839dd9ede3ae8cd4cd52f9d5bd10`。不同的编码器构建、平台和脚本版本可能改变字节结果，做性能对照时应使用同一份已核对的输入。

本次基础视频有 360 个视频包和 564 个音频包。长 GOP 样本的两个关键帧位于 21 和 6,021 毫秒。跳变样本的第四个关键帧位于 13,021 毫秒。截断位置为第 1,717,995 字节之后，ffprobe 读到 180 个完整视频包及一个损坏的残包。

额外生成 1080p30、1080p60 两组 AVC 和一组含 HEVC 的 720p 输入。四个目录共 100 条 SHA-256 与文件和清单一致。1080p30 和 1080p60 分别有 7 个入口通过 ffprobe，媒体共 39,754,401 和 50,443,338 字节。含 HEVC 的 720p 组有 10 个入口通过，媒体共 37,926,928 字节。读包检查不代表实际解码。另生成 3840×2160 30 FPS 的 AVC 组，7 个入口通过检查，媒体共 150,527,783 字节。五个目录共 121 条 SHA-256 复核通过。

新增两种 HEVC FLV 后，重新生成 `720p-hevc`，11 个入口通过 ffprobe，另有 1 个旧式标签转换样本。媒体共 48,393,575 字节，39 条 SHA-256 复核通过。

| 样本 | SHA-256 |
| --- | --- |
| `hevc.flv` | `6e0402f56fc4be63f0c01fcf846805946cfed84b514c59ba9d40c4594f4a3791` |
| `hevc-legacy.flv` | `0a47970d02627b5fac437b3c0e7548c71b64d65319f38411317957d37f03b165` |

## 在 Android 上复测

调试仪器模块通过 Gradle 属性选择其中一档目录，只打进播放器测试 APK。省略属性即可恢复普通测试包。正常 TV、手机 APK 的构建与媒体矩阵目录无关。以下示例使用已生成的 720p 样本和一台隔离的 Android TV 模拟器。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true -PmatrixProfile=720p :core-player:assembleDebugAndroidTest
$serial = "emulator-5584"
$runner = "org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner"
adb -s $serial install --no-streaming -r target/android/build/core-player/outputs/apk/androidTest/debug/core-player-debug-androidTest.apk
adb -s $serial shell am instrument -w -e class org.simplelive.player.PlayerMatrixTest -e matrixProfile 720p $runner
```

生成时加 `--hevc`，构建和运行时把 `720p` 同步替换为 `720p-hevc`，可追加 HEVC 的 TS 和 fMP4 检查。将 `-e class` 后的值换为下列列表，同时验证无音轨切换、截断、跳变和编码配置变化。

```text
org.simplelive.player.PlayerMatrixTest,org.simplelive.player.PlayerDeviceTest#rustFlvMatrixRecoversFromTimestampTruncationAndConfigurationChange,org.simplelive.player.PlayerDeviceTest#rustFlvMatrixStopsListeningOnSilentStream
```

[PlayerMatrixTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerMatrixTest.kt) 对普通、长 GOP 和无音频 FLV 分别运行 Media3、MediaCodec 和 RustFLV 路径。HLS-TS 和 HLS-fMP4 仅运行 Media3，按本地合成分片编号连续读入，fMP4 先读初始化片段。测试经过播放器的匿名票据输入接口，未请求清单或 CDN。每次要求在首次尝试收到首帧回调、后端与封装吻合、PixelCopy 能取到彩色测试图，以及唯一的读流句柄在退出后释放。首次可见画面的回调时间从本次尝试开始计算。它只能说明起播路径，不代表 12 秒全片解码性能。

### HEVC FLV 设备复测

单独运行 [HevcDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/HevcDeviceTest.kt)。使用 720p30、8 位样本，满足[播放器软解上限](android-player.md#rustflv-的-hevc-解码)。测试有意使用低延迟的压缩队列，检查首个速率观测窗口不会与队列背压互相等待。

```powershell
& ./tools/prepare-windows.ps1
python -B -X utf8 tools/android-media-matrix.py --profiles 720p --hevc
& ./apps/android/gradlew.bat -p apps/android -PoptimizedRust=true -PmatrixProfile=720p-hevc :core-player:assembleDebugAndroidTest
$serial = "emulator-5584"
$runner = "org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner"
adb -s $serial install --no-streaming -r target/android/build/core-player/outputs/apk/androidTest/debug/core-player-debug-androidTest.apk
adb -s $serial shell am instrument -w -e class org.simplelive.player.HevcDeviceTest -e matrixProfile 720p-hevc $runner
```

- 增强型、旧式各一项。分别要求首次出画和同会话暂停恢复后出画，核对媒体格式、系统解码组件、关键帧时序、首帧回调、至少 30 次视频提交和 PixelCopy 多色画面。每次测试停止后等待输出释放，检查打开与归还的读取句柄数相等。
- 两种文件各破坏一次首个视频配置的 hvcC 版本。错误输入不能启动 HEVC 解码器。重开相同线路时测试票据改为健康 AVC，要求 Media3 在同一会话恢复实际画面。
- 模拟设备无候选解码器，验证一次尝试后停止。模拟仅有软件实现且用户禁止软解，验证不创建该实现并自动换到另一条 AVC 线路。
- 模拟站点没有标明 HLS，探测后实际返回 HEVC 的 TS 数据。要求 RustFLV 在识别封装后交给 Media3，后者明确报告 HEVC 不可用，未创建视频解码器或输出任何画面。用户明确选择 HLS 时仍由上面的常规矩阵检查出画。
- 插入一个创建必定失败的硬件候选，验证新尝试使用真实系统软件或未分类组件，成功出画后注入热状态不允许的信号并检查停止。设备无此类候选时该项跳过。API 24–28 的测试替身只对本地合成输入模拟正常温度，不修改系统状态。API 29 及以上启动时使用设备实际热状态。注入的硬件失败与热状态不能证明物理硬解或散热表现。

TV 调试应用可选 `-PtvHevcDemo=true :app-tv:assembleDebug`，只额外复制这两个已校验的 FLV 文件。从「设置」进入「本地测试 · HEVC 增强 FLV」或「本地测试 · HEVC 旧式 FLV」，样本自动使用 RustFLV。播放页按菜单键，在「HEVC 软件解码回退 · 仅本地样本」中按需确认本次允许。这个开关不会授权真实房间。切换播放器或退出应用后需重新确认。普通构建不携带这两个样本。

#### HEVC FLV 复测记录

2026-12-20 以两种合成样本在同一 Windows 宿主机的两台 Android TV 模拟器上运行，每台 8 项用例通过。下表为同一轮首帧回调的毫秒数，首次进入和手动暂停后继续分别计时。最后一列只对增强型样本注入硬解创建失败，计时从新的软解尝试开始，不含前次失败和退避。

| 模拟器 | 正常使用的系统组件 | 增强型首次 / 继续 | 旧式首次 / 继续 | 注入故障后使用的组件及耗时 |
| --- | --- | ---: | ---: | --- |
| API 24 | `OMX.google.hevc.decoder`，未分类 | 361 / 254 | 206 / 188 | `OMX.google.hevc.decoder`，225 |
| API 34 | `c2.goldfish.hevc.decoder`，系统报告硬件 | 1066 / 1091 | 872 / 885 | `c2.android.hevc.decoder`，495 |

API 34 的故障回退在采样时提交 51 帧、迟到丢弃 4 帧。两台设备正常 HEVC 起播与继续的采样均未记录迟到丢弃。API 24 没有解码器硬件分类和热状态接口。API 34 的 Goldfish 分类来自模拟器。两者均不足以推断物理电视的硬解能力或散热情况。表格仅记录合成文件的短时回放。

### API 24 TV 模拟器抽测

Windows 宿主机，Android TV 7.0 x86，2 核、1536 MiB，输出窗口为 1280 × 720。替换上述两处 `720p` 分别运行 `1080p30`、`1080p60`。共 24 个起播与释放场景通过。以下是每个场景单次首帧回调耗时，单位为毫秒。

| 输入 | 后端 | 720p30 | 1080p30 | 1080p60 |
| --- | --- | ---: | ---: | ---: |
| AVC/AAC FLV | Media3 | 217 | 250 | 209 |
| 长 GOP FLV | Media3 | 130 | 117 | 104 |
| 无音频 FLV | Media3 | 86 | 97 | 96 |
| AVC/AAC FLV | MediaCodec | 185 | 365 | 196 |
| 长 GOP FLV | MediaCodec | 161 | 248 | 187 |
| 无音频 FLV | MediaCodec | 139 | 195 | 143 |
| HLS-TS 连续字节 | Media3 | 136 | 150 | 112 |
| HLS-fMP4 连续字节 | Media3 | 138 | 129 | 128 |

首轮仅测 AVC，未进入 HEVC、截断和时间戳跳变场景。1080p 表示输入分辨率，显示窗口仍是 720p。每次播放在取到首帧后停止，不能据此判断能否稳定输出每秒 60 帧。解码器可能复用系统缓存，测试期间其他构建也在运行，表格不可用于后端排名。

### 增加 Rust 解封装和故障覆盖

2026-12-20 在下列模拟器上复测。每组包含三种 FLV 路径各三个场景及 Media3 的两种 HLS 分片。每个场景均检查一次性起播、实际编码和解码器、8 位 SPS、尺寸、压缩包速率、音轨、首帧回调、Surface 彩色画面及退出释放。表中 RustFLV 三列为单次首帧回调毫秒数。没有将读取完一组样本当作持续流畅播放的证据。

| 输入 | 模拟器 | 场景通过 | 普通 FLV | 长 GOP | 无音频 |
| --- | --- | ---: | ---: | ---: | ---: |
| 720p30，另加 HEVC HLS | TV API 24 | 13/13 | 234 | 207 | 178 |
| 1080p30 | TV API 34 | 11/11 | 1,114 | 1,214 | 630 |
| 1080p60 | TV API 24 | 11/11 | 213 | 214 | 192 |
| 4K30 | TV API 24 | 11/11 | 401 | 1,027 | 392 |
| 4K30，延后音频起播 | TV API 24 | 11/11 | 701 | 749 | 873 |
| 4K30，延后音频起播 | 手机 API 35 | 11/11 | 972 | 939 | 328 |

720p 的 HEVC HLS-TS 和 HLS-fMP4 首帧回调分别为 107、129 毫秒。此轮只用连续字节测试解封装和播放，未测试增强型 FLV。各组均额外运行两个故障用例。跳变、截断及插入另一档 AVC 配置后，下一次读取提供健康输入，要求在同一会话、同一线路切换 Media3 恢复，旧队列不再输出。无音频时如果切换到听直播，要求明确报错且不自动重试。

首次连续测试 4K 时，上一实例的读流句柄已经释放，但系统仍报告 Surface 已连接，后续 MediaCodec 配置返回 -22。测试改为在收到同一会话的停止确认后才复用 Surface，逐项收集失败并保留最终失败断言。修正后 TV 通过 11 项起播，MediaCodec 和 RustFLV 的有声输入仍分别观察到至多 28 帧和 21 帧的迟到丢弃。随后给首次音频播放增加有上限的等待。以上数字来自单轮调试包与共用宿主机的模拟器，包含系统调度影响。

增加等待后，在 API 24 上各测一次普通与长 GOP 的有声 4K FLV。MediaCodec 和 RustFLV 的四组起播均未记录迟到丢弃，无音频输入两组各有 3 帧迟到丢弃。API 35 这六组均未记录迟到丢弃。以上窗口只覆盖取得首帧和格式指标所需的时间，无法推断整段视频的丢帧率，也不能据此证明 4K 电视硬解可用。
