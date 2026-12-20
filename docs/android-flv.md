# Rust FLV 解封装验证

[Simple Live FLV](../crates/simple_live_flv/src/lib.rs) 是 P2-02、P5-01 的纯 Rust 解封装模块，使用标准库，可在桌面复测。通过 [UniFFI 批量接口](android-flv-bridge.md)接入 [Android 播放器](android-player.md)。TV 调试版和发布版均可在「播放与弹幕 → 播放器」选择「Rust FLV + MediaCodec · AVC/HEVC」。TV 默认的 MediaCodec 选项使用 Media3 的 FLV 解封装器。

## 输入与事件

每次播放尝试创建一个 `Demuxer`。将任意分段的顺序字节交给 `next(&mut input)`，每次至多返回一个事件。调用方消费事件后继续传入尚未消耗的切片，得到 `Ok(None)` 后再请求新数据。空切片不会结束媒体，确认 EOF 时调用 `finish()`。解析器只确认文件头及标签边界完整，是否因未出帧、缺失轨道或断流而重试由上层判断。

- 文件头支持 FLV 1、可选扩展头和音视频轨道标记。校验首个零长度记录、标签类型、StreamID 和每个 PreviousTagSize。脚本标签通过长度校验后跳过，不展开 AMF。
- 部分虎牙线路仅声明视频，后续仍有合法的 AAC 音轨。Rust 原样报告文件头，另按实际配置和样本解析 AAC。TV 的 MediaCodec 路径允许 Media3 的 FLV 解封装器读取这类音轨。两条路径都从实际音轨获取格式。仅听直播起播时，若文件头未标音频且前 32 个视频样本均未伴随音频，则报告无可用音频。
- AVC 支持传统 CodecID 7 和增强格式 `avc1`，共用 avcC 检查。部分哔哩哔哩直播的 High Profile 扩展把色度格式误写为 0。仅当 SPS 确认是 8 位 4:2:0 且其余扩展字段合法时接受这种写法，解码器仍使用原始 SPS 和 PPS。增强格式的 CodedFrames 保留有符号合成时间，CodedFramesX 按零处理。传统 AVC 和 HEVC 的 FrameType 5 只接受单字节命令 0 或 1，跳过时保留当前解码配置和时间轴。
- `AvcConfig` 与 `HevcConfig` 按 SPS 的编码尺寸及裁剪信息计算可见宽高，提供 profile、level、NAL 长度字段宽度和带四字节起始码的 SPS、PPS。HEVC 另提供位深以及同样带起始码的 VPS。`AacConfig` 提供实际采样率、声道数及原始 AudioSpecificConfig。相同解码配置不重复发布。替换配置后，相应轨道的 `config_id` 递增。AVC 与 HEVC 共用视频配置编号，切换编码须先收到对应的配置。
- `Sample` 按输入解码顺序输出。视频转换成 Annex B，音频为去掉 FLV 头的原始 AAC。FLV 的关键帧标志必须和 AVC IDR 或 HEVC IRAP 类型一致。启动、视频配置改变和时间轴跳变后，跳过新关键帧前的差分帧。收到视频序列结束包时发出 `VideoEnd`，后续视频需要重新提供配置。
- 时间基为每秒 1000 个单位，`dts_ms` 来自扩展后的 FLV 时间戳，`pts_ms` 在视频上叠加有符号 24 位合成时间，允许负值及呈现顺序重排。音视频共用最近的时间戳周期，分轨判断回退。32 位正常回绕保持连续。同轨 DTS 回退或间隔超过 5 秒时，`timeline` 递增。消费方应据此清理旧队列、重设播放时钟和弹幕时基。5 秒是本模块当前的实验阈值。

## HEVC 两种输入

[视频标签解析](../crates/simple_live_flv/src/video.rs)将两种格式送入同一套参数集、样本及时间轴检查。增强格式的包类型和时间字段参照 [Veovera 增强 RTMP 规范](https://veovera.org/docs/enhanced/enhanced-rtmp-v2)。传统 CodecID 12 仅测试了下表中的变体。

| 用途 | 增强格式，FourCC 为 `hvc1` | 传统格式，CodecID 为 12 |
| --- | --- | --- |
| 配置 | SequenceStart 直接跟 hvcC | 类型 0，合成时间为零，再跟 hvcC |
| 压缩样本 | CodedFrames 含有符号 24 位合成时间，CodedFramesX 省略该字段并按零处理 | 类型 1，始终带有符号 24 位合成时间 |
| 结束 | SequenceEnd，无正文 | 类型 2，合成时间为零，无正文 |
| 元数据 | 通过标签长度、FourCC、PreviousTagSize 检查后跳过，不解释 AMF 或更新时钟 | 走普通 FLV 脚本标签 |

[HEVC 配置检查](../crates/simple_live_flv/src/codec/hevc.rs)按 [hvcC 字段布局](https://github.com/FFmpeg/FFmpeg/blob/master/libavformat/hevc.c)验证版本、保留位、NAL 长度和数组边界。VPS、SPS、PPS 各一组，允许额外携带前缀或后缀 SEI。三个参数集均以 `00 00 00 01` 开头，Android 可按 VPS、SPS、PPS 的顺序直接拼接成 HEVC 的 `csd-0`。相同参数集仅改变 SEI 时不会更新配置编号。

[参数集解析](../crates/simple_live_flv/src/codec/hevc/parameters.rs)要求单层 4:2:0、亮度与色度同位深。Android 按位深选择解码 profile，因此严格限 Main 8 位（profile_idc 1）及 Main10 10 位（profile_idc 2）。8 位 Main10 返回 `UnsupportedConfig`。核对 VPS、SPS 与 hvcC 的 profile、tier、level 及参数集引用，检查编码块尺寸和裁剪窗口。4:2:0 的每个裁剪偏移对应两个亮度采样点，计算结果必须仍有正宽高。字段对照可查 [FFmpeg HEVC 参数集解析](https://github.com/FFmpeg/FFmpeg/blob/master/libavcodec/hevc/ps.c)。

每个视频样本至少包含一个图像切片。HEVC 检查 NAL 头、时间层、首片标记、PPS 引用和切片类型的一致性，拒绝正文内嵌的未转义起始码。BLA、IDR、CRA（NAL 类型 16 至 21）可作为随机访问点。带内参数集只允许逐字节重复当前配置，变更必须提供新序列头。

## 边界与取消

| 项目 | 上限 |
| --- | ---: |
| 文件头、单个编解码配置 | 各 64 KiB |
| 视频标签内容、转换后的单个视频样本 | 各 4 MiB |
| 音频标签内容 | 512 KiB |
| 脚本标签或增强视频元数据正文 | 各 1 MiB |
| 每个视频样本或 hvcC 的 NAL 数 | 各 4096 |
| AVC、HEVC 编码尺寸 | 宽高各 4096 像素 |

解析器直接借用输入块中完整的头部及标签数据，仅在跨块时暂存。脚本正文即使跨块也直接跳过，仍校验末尾的 `PreviousTagSize`。两轨最近配置、时间轴状态和可复用的缓冲区保留到下一次读取。转换时另分配当前样本，调用方持有的样本和旧配置需自行限量。先验证声明长度，跨块输入与大 NAL 按最多 64 KiB 一段复制。通过 `cancellation()` 取得可跨线程使用的取消句柄。调用 `cancel()` 后在解析检查点终止，下一次处理时释放缓冲，网络读取的取消仍由传输层负责。损坏数据会使当前实例进入终止状态，错误和事件调试信息不输出媒体正文。

[配置解析](../crates/simple_live_flv/src/codec.rs)支持 1、2、4 字节 NAL 长度，AVC Baseline/Main/High 常见 8 位 4:2:0 子集，HEVC Main 与 Main10 的受控子集，以及单声道或双声道 AAC-LC。多层 HEVC、独立子层 profile、VPS 时钟、HRD、分块并行 tiles、自定义缩放矩阵、PCM、SPS 显式参考图像集及参数集扩展暂不支持。未知 FourCC、增强多轨、其他 CodecID 或不支持的配置以 `UnsupportedCodec` 或 `UnsupportedConfig` 终止解析，由上层决定换线或回退。加密标签和启用 SBR 的音频也未接入。解析器未验证完整的压缩图像、SEI 或音频语法，仍需检查实际解码结果。

## 复测和证据

在仓库根目录运行。最后一条测试需要 [AVC 合成样本](../tools/android-fixtures.py)和 [HEVC 矩阵](../tools/android-media-matrix.py)，缺少时分别运行 `python tools/android-fixtures.py` 和 `python tools/android-media-matrix.py --profiles 720p --hevc`，后者要求 FFmpeg 带 libx265 和增强 FLV 复用器。样本由测试图和正弦波生成，无外部直播素材。

```powershell
& ./tools/prepare-windows.ps1
cargo fmt -p simple_live_flv --check
cargo clippy --locked -p simple_live_flv --no-deps --all-targets -- -D warnings
cargo test --locked -p simple_live_flv
cargo test --locked -p simple_live_flv -- --include-ignored
```

此前 Windows x64 主机 Release 构建通过 22 项[合成测试](../crates/simple_live_flv/src/tests.rs)，包括每个字节切分点、单字节输入、配置变更、跨轨时间戳回绕、时间轴跳变、损坏长度、关键帧标记、取消和截断。[HEVC 测试](../crates/simple_live_flv/src/tests/hevc.rs)另覆盖两种封装的时间戳等价性、切换 AVC / HEVC、Main10 合成裁剪窗口、错误的层和参数集引用、未知格式及超限元数据。带两个本地样本测试共 24 项通过。

新增的五项回归检查覆盖完整输入不分配暂存区、分段脚本的尾部校验、传统控制命令、增强 AVC 与传统 AVC 的事件等价性，以及漏标音轨的合法和损坏样本。

本机三份输入均按 997 字节分块。不同编码器版本可能生成不同文件，以下校验值对应本次验证。

| 文件（相对 `target/`） | 字节数 | SHA-256 |
| --- | ---: | --- |
| `android/demo/demo.flv` | 2,056,132 | `a11e8eceb50b7eafa60c594bfc4ebfdc1fe8f88c1aa4932560dd66a027c07296` |
| `android-matrix/720p-hevc/hevc.flv` | 5,233,519 | `6e0402f56fc4be63f0c01fcf846805946cfed84b514c59ba9d40c4594f4a3791` |
| `android-matrix/720p-hevc/hevc-legacy.flv` | 5,233,128 | `0a47970d02627b5fac437b3c0e7548c71b64d65319f38411317957d37f03b165` |

AVC 样本为 640×360 High、48 kHz 双声道 AAC-LC，含 600 个视频样本和 1126 个音频样本。视频从 21 ms 起每帧 40 ms，12 个 IDR 间隔 2 秒，最后一个音频 DTS 为 24,000 ms。

两份 1280×720 HEVC Main 8 位样本的配置、360 个视频样本和 564 个音频样本逐事件比较一致，含压缩字节与时间戳。视频首帧为 21 ms，6 个关键帧间隔 2 秒。增强封装含视频元数据，最后在完整标签边界直接 EOF。传统封装额外输出一个 `VideoEnd`。负合成时间、重排和 Main10 仅用合成字段测试。上述结果仅证明主机解封装行为，未以此验证设备硬解能力或真实站点互通。

Android 上的长 GOP、无音轨、截断、跳变和解码结果见[媒体矩阵](android-media-matrix.md)及[诊断与连续回放](android-playback-metrics.md)。新路径仍有匿名压缩字节往返绑定、格式转换与队列分配开销。切换默认后端前需在相同的实体设备和真实线路上验证弱网、变化中的流参数、能耗及复制开销。

## 访客起播与解封装故障

[起播检查](../crates/simple_live_ffi/tests/guest_flv.rs)只请求指定站点首个可用的公开推荐房间，使用默认画质的首条线路。它通过应用的 `SiteRequest` 和票据读取句柄向 `Demuxer` 送入压缩数据，不保存房间信息、输入片段、日志原文或媒体链接。只允许 `huya`、`douyu`、`bilibili` 和 `douyin`，每次只选其一。访问受限、首条不是 FLV 或解析失败时停止。读取上限为 4 MiB，每次读取前检查 8 秒时限，单次网络调用仍受网络层超时约束。取得 30 个视频样本且含关键帧即结束。

```powershell
$env:SIMPLE_LIVE_GUEST_FLV_PROBE = "huya"
try {
    cargo test --locked --release -p simple_live_ffi --test guest_flv -- --ignored --nocapture
} finally {
    Remove-Item Env:SIMPLE_LIVE_GUEST_FLV_PROBE
}
```

2026-12-20 在 Windows 运行一次虎牙访客检查，获得 30 个视频样本、1 个关键帧和 21 个音频样本。此前[电视端抽测](android-tv.md#rust-flv-访客抽测)出现过 `DEMUX/MALFORMED`。推荐结果和开流时间可能不同，宿主检查无法重建当时的输入，也没有验证设备解码和呈现。

### 固定错误码

`Demuxer::failure()` 读取已有的失败状态，通过 UniFFI 的 `FlvDemuxer.failure_detail()` 输出下表中的固定值。取消、锁忙、尚无错误、调用顺序错误及正常结束均不产生新的媒体诊断。查询不会重新读流、重新解析、等待解析锁或清除已有错误。原来的 `LiveError` 分类不变。

| 分类 | 允许的代码 |
| --- | --- |
| 文件与标签 | `flv_truncated`、`flv_invalid_header`、`flv_invalid_tag`、`flv_previous_size`、`flv_size_limit` |
| 配置与样本 | `flv_invalid_config`、`flv_missing_config`、`flv_invalid_sample`、`flv_invalid_keyframe`、`flv_timestamp_overflow` |
| 明确不支持 | `flv_unsupported_codec`、`flv_unsupported_config` |

前两组对应 `MALFORMED`，最后一组对应 `UNSUPPORTED`。Android 在关闭解析器前读取详情，限定为 `RUST_FLV` 后端的 `DEMUX` 阶段。网络阶段继续使用自己的错误码。首末失败分别核验，既有无详情日志仍可使用。新增方法要求重新生成绑定并配套更新动态库。

2026-12-20 用 Windows 上的 Python 绑定运行 `python -B -X utf8 crates/simple_live_ffi/tests/flv_matrix.py --require-hevc`，27 个文件均通过。每个文件分别按 65,536 和 9,973 字节分块读取，覆盖 720p、1080p30、1080p60、4K、两种 HEVC、无音频、长 GOP、时间戳跳变和截断。五个截断文件在结束时均返回 `flv_truncated`，正常结束时均无失败详情。另核对 Swift 生成协议中的方法声明，Windows 上未执行 Swift。
