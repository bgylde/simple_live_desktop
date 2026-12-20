# 移动端 FLV 增量解封装

[FlvDemuxer](../crates/simple_live_ffi/src/flv.rs) 将 [simple_live_flv](../crates/simple_live_flv/src/lib.rs) 的 AVC、HEVC 和 AAC-LC 事件成批交给宿主。网络、重试、解码和时钟仍由原来的播放会话管理。每次开流或重试使用一个新句柄。接口只接收压缩数据，不涉及站点地址、请求头、播放凭据或解码后的图像。

## 输入、背压与取消

1. 读流线程创建 `uniffi.simple_live_ffi.FlvDemuxer()`。每次 `push(data)` 接受 1 至 65,536 个有效字节。读取到不足一块时，只传实际长度。空事件列表且 `more == false` 表示还需上游数据。
2. 按顺序处理 `FlvBatch.events`。若 `more == true`，先调用 `drain()` 取下一批，直至清空。此期间再次 `push` 或 `finish` 会返回 InvalidInput，暂存数据仍可取回。消费者应先等现有音视频队列腾出空间，避免另建无界队列。
3. 仅在上游明确 EOF 后调用 `finish()`。完整头部或标签边界可正常结束，重复正常结束幂等。样本不完整时报 Malformed，末尾残包不交给解码器。结束后不可复用句柄。
4. 控制线程可重复 `cancel()`，它不等待读流锁。另行中断上游网络与队列等待。读流线程退出后由 Kotlin `close()` 或 Swift ARC 释放句柄。异步接收方仍需核验当前播放尝试，防止取消前已返回的批次进入下一线路。

每批最多 64 个事件，普通批次的配置与样本字节合计不超过 64 KiB。跨块的大包独占一批，视频上限 4 MiB，音频上限 512 KiB。字节上限不含绑定序列化的字段和对象开销。解析器最多暂存一个待续输入块和一个已取出的事件，另有解封装器自身的有界半包缓冲。Rust 内部移动样本向量，保留配置用于对比时才复制配置字段。UniFFI 仍会序列化数据，短读同样需要一次跨界调用。

## 事件约定

| Kotlin 分支 | 含义与宿主处理 |
| --- | --- |
| `FlvEvent.Header(audio, video)` | 文件头声明的轨道存在性。无音频样例的 `audio` 为 false。 |
| `AvcConfig(id, width, height, sps, pps)` | SPS 和 PPS 各自带四字节 `00 00 00 01` 起始码，可依次送给 MediaCodec 的 csd-0 和 csd-1。 |
| `HevcConfig(id, width, height, bitDepth, vps, sps, pps)` | 三个参数集都带起始码，依次拼接成一个 csd-0。支持 [Main 8 位和 Main10 10 位的受限子集](android-flv.md#hevc-两种输入)。 |
| `AacConfig(id, sampleRate, channels, asc)` | 从 AudioSpecificConfig 取得实际采样率和通道数。asc 直接用于 csd-0。 |
| `Sample(video, configId, timeline, dtsUs, ptsUs, keyframe, data)` | 解码顺序交付，AVC 和 HEVC 使用 Annex B，AAC 为无 ADTS 的原始包。仅经 AVC IDR 或 HEVC IRAP 验证的视频包标记为关键帧。DTS 与 PTS 是带符号的原始微秒，合成时间可能为负。 |
| `FlvEvent.VideoEnd` | 当前视频序列结束。还可收到音频或新配置，不能在这里宣布全流结束。 |

音视频配置编号各从 1 开始。AVC 和 HEVC 共用视频编号。同一序列内重复配置不产生新事件。NAL 长度字段变化、参数集替换或视频序列重新开始会改变配置编号。时间线从 0 开始，同轨 DTS 后退或间隔超过 5 秒时递增，正常的 32 位时间戳回绕不触发跳变。跳变或视频配置变化后，解封装器等待下一关键帧。

Android 的 [RustFlvInput](../apps/android/core-player/src/main/java/org/simplelive/player/RustFlvInput.kt) 将样本交给既有队列。当前解码器只配置一次，新配置或非零时间线会结束本次尝试，由上层处理回退。将来若做原地恢复，必须同时处理音视频积压、解码器、音频设备和时钟。Swift 生成接口使用 `Data`、`Int32` 与 `Int64`。[Apple 示例](apple.md)目前只将 AVC 和 AAC 转成样本缓冲，遇到 HEVC 明确停止。增加枚举分支后需同时重新生成绑定并替换原生库。

格式不支持映射到 Unsupported。头部损坏、标签非法、过大或残缺的样本映射到 Malformed。错误调用顺序和超长输入块返回 InvalidInput。取消返回 Cancelled。若解析在一批内失败，该调用不返回部分事件。调用方应停止使用已解析失败的句柄，避免写入错误响应或原始媒体字节到日志。

## 宿主回归

在仓库根目录运行。Windows 先执行 `& ./tools/prepare-windows.ps1`。测试样例只保留合成配置和必要的压缩字段。

```sh
cargo test --locked -p simple_live_ffi --lib flv::tests
cargo build --locked -p simple_live_ffi --lib --features bindgen --bin simple-live-bindgen
python tools/android-media-matrix.py --profiles 720p 1080p30 1080p60 4k
python tools/android-media-matrix.py --profiles 720p --hevc
python crates/simple_live_ffi/tests/flv_matrix.py --require-hevc
```

已有样例可跳过生成矩阵。生成需要 FFmpeg、ffprobe 与 libx264。[矩阵检查](../crates/simple_live_ffi/tests/flv_matrix.py) 从本机动态库生成 Python 绑定，按 65,536 和 9,973 字节两种块长调用实际 UniFFI 接口。脚本核对文件 SHA-256 与 ffprobe 清单，检查配置、字节上限、关键帧、首尾时间、包数、跳变与 EOF。每项都在新句柄上执行。

Windows x64 Debug 验证了 27 条 FLV 文件路径，共 54 次解析。其中 `720p-hevc` 目录中的五份 AVC 输入与普通 720p 组重复，去重后共 22 项。下表为 AVC 的 65,536 字节输入块结果，调用次数仅计 `push` 和 `drain`。

| 档位 | 正常视频包 / 音频包 | 正常批次调用 | 长 GOP 关键帧 | 无音频包数 | 跳变次数 | 截断前完整视频包 / 音频包 |
| --- | --- | --- | --- | --- | --- | --- |
| 720p30 | 360 / 564 | 72 | 2 | 0 | 1 | 180 / 283 |
| 1080p30 | 360 / 564 | 153 | 2 | 0 | 1 | 180 / 283 |
| 1080p60 | 720 / 564 | 164 | 2 | 0 | 1 | 360 / 283 |
| 4K30 | 360 / 564 | 393 | 2 | 0 | 1 | 180 / 283 |

所有截断输入均在 `finish()` 报 Malformed。额外的 HEVC 档需要 libx265 和增强 FLV 复用器。两种 720p HEVC 封装分别输出 360 个视频包、564 个音频包和 6 个关键帧。每次解析用了 122 批，单批数据最大 65,358 字节（65,536 字节输入块）。测试将 Annex B 还原为长度前缀，与增强封装的 ffprobe 输出逐包比对时间戳、轨道、关键帧与 SHA-256。Android 出画另见 [HEVC 设备验证](android-hevc.md)。实机硬解、Swift 链接、功耗与性能对照仍需单独验证。
