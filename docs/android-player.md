# Android TV 与手机播放复测

本页记录 P2-01 和 P2-02 的 Android 实现与验证边界。开发环境见[迁移基线](BASELINE.md)。手机调试包从「我的 → 其他设置」进入本地播放测试，在「我的 → 直播设置」选择播放后端。TV 调试包的「设置」提供「本地测试 · FLV」和「本地测试 · HLS」。在「播放与弹幕」中切换播放器，复测时以诊断显示的实际后端和解码器为准。

Android 6 在网络故障退避期间动态监听默认连接变化，重连前再次检查默认网络。切换播放器时，同一张票据中最近 90 秒内被拒绝重定向的线路会降低优先级。手选线路仍然优先。音频输出分别标记解码器出队、获取缓冲、释放缓冲失败。只有系统明确标记的临时出队异常才在后续调度中重试，最多两次。

## 数据通路

| 后端 | 输入和输出 | 已知限制 |
| --- | --- | --- |
| Media3 1.6.1，手机默认及 TV 的 HLS 播放 | ExoPlayer 解封装、选择解码器并同步音视频，视频输出到 SurfaceView。允许初始化失败时尝试另一个可用解码器。 | 对 FLV 的支持受 Media3 解封装器限制，HEVC-FLV 未验证。 |
| MediaCodec，TV 默认 FLV 路径 | [FlvInput](../apps/android/core-player/src/main/java/org/simplelive/player/FlvInput.kt) 使用同版本 Media3 的 FlvExtractor 提取压缩样本。[CodecOutput](../apps/android/core-player/src/main/java/org/simplelive/player/CodecOutput.kt) 分别将 AVC、AAC 送入系统 MediaCodec，视频直出 Surface，PCM 经 AudioTrack 播放。 | 仅针对 AVC/AAC FLV，暂未引入移动版 FFmpeg。音频输出为单声道或双声道的 16 位 PCM。识别到不支持的格式时尝试兼容后端。流内编码配置变化尚未验证。 |
| RustFLV，TV 可选 | [RustFlvInput](../apps/android/core-player/src/main/java/org/simplelive/player/RustFlvInput.kt) 把顺序数据按最多 64 KiB 送入 [Rust 解封装器](android-flv.md)，消费成批 AVC、HEVC Annex B 和原始 AAC。解码、音频、时钟和输出均复用 CodecOutput。 | 流内参数或时间轴改变要释放原有解码器和队列。AVC 配置异常、截断和格式错误可由 Media3 尝试恢复。HEVC 的解码及换线条件见下文。HLS 直接路由到 Media3。 |

- 真实直播由 [Rust 播放票据](../crates/simple_live_ffi/src/playback.rs) 生成独立读取句柄，`player-net` 负责地址过期、请求头作用域、重定向和 HLS 分片。三条路径只读匿名压缩字节。一次读取上限为 64 KiB，通过 UniFFI 返回字节数组，尚有分配及复制开销。解码后的图像不经过业务绑定。
- Rust FLV 直接使用票据返回的字节块。MediaCodec 路径组包时，已填满且不再复用的数组可直接交给队列，减少常见 AAC 和单 NAL 视频样本的复制。两条路径播放 AVC 时均按 [Media3 候选顺序](../apps/android/core-player/src/main/java/org/simplelive/player/VideoDecoders.kt)优先选用支持当前格式的硬解器，没有匹配项时由系统按 MIME 类型选择。
- 本地 FLV 直接读取资产。本地 HLS 用 Media3 的 HLS 模块读取播放列表及分片。真实 HLS 走 Rust 网络层并向 Media3 提供连续 TS 或 fMP4 字节。本地 HLS 通过只覆盖前一条路径。
- 实验后端按音频设备已播放的 PCM 帧数推算时间，处理帧计数回绕。无音频时使用单调时钟。[首帧调度](#实验后端的首帧调度)根据音轨是否启动决定视频可提前排队的时间。解码前的音视频队列各限 512 个样本，字节上限分别为 512 KiB 与 8 MiB。任一上限触发读流线程背压。取消时打断排队并取消阻塞读取。
- [LivePlayer](../apps/android/core-player/src/main/java/org/simplelive/player/LivePlayer.kt) 将操作串行送到控制线程，按会话与尝试编号过滤迟到事件。Surface 绑定使用回调对象身份校验。旧 View 的销毁不能移除新 View。默认观看模式下，Surface 丢失、暂停和进入普通后台均释放输出，恢复时回到直播，用户主动暂停的房间保持暂停。
- 直接关闭时解绑 Surface，在控制线程上停止输入和输出，避免先转成只听音频。新播放器首次申请设备前会等待正在关闭的播放器退出。已起播的实例只检查自己正在释放的 Media3 线程。等待期间不发起新的焦点请求、不取流、不消耗起播尝试，可通过切台、暂停或退出撤销。如果系统已归还当前会话的音频焦点，保留原监听器接收再次失焦，直到恢复播放、主动暂停或等待超时。详见[音频焦点回归](android-audio-focus.md)。超过 3 秒提示稍后重试，旧输出仍持有设备时禁止强行重叠启动。详见[退出线程记录](../apps/android/core-player/src/main/java/org/simplelive/player/OutputReleases.kt)。
- [跨播放器交接测试](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerReleaseTest.kt)在旧台已出画且音频已输出后，暂时拦住其控制线程。立即关闭旧页并创建新播放器，检查等待期间的焦点、输出、读取计数和尝试次数，随后撤销中间台、切换、暂停再恢复，解除等待后验证新台首帧与旧设备归还。API 24 和 34 各覆盖三个后端。[同一播放页连续切台](android-tv-stress.md#同一播放页连续切换频道)另做 100 次切换检查。
- 同一次播放由控制器处理故障，Media3 加载器不再自行退避。同线路自动重试最多两次，网络重试、解码回退与冻结重建共用次数。输入层拒绝重定向后[直接切换备用线路](#重定向被拒绝时的换线)。含备线在内每轮最多启动四次。连续观察到播放中视频推进 30 秒后才恢复预算。拒绝访问、站点验证、限流与未开播停止自动尝试。过期由房间页面决定是否重新解析。切台或退出取消旧的读流、退避和网络监听。
- Media3 的[首帧检测](../apps/android/core-player/src/main/java/org/simplelive/player/FirstFrameWatchdog.kt)仍等原有 15 秒起播时限。只有已见关键帧、Surface 有效、视频和存在的音轨均已选中且解码器活跃、缓冲不少于 1,200 毫秒，并持续 3 秒没有提交视频帧或收到首帧回调，才判为 `VIDEO_OUTPUT/TIMEOUT`。每条线路至多按冻结故障重建一次，再次失败换线或停止。若没有关键帧证据、采样中断或缓冲不足，保留普通超时处理。仅听音频不启用这项判断。合成测试验证分类和预算，设备上尚未稳定复现解码器挂起。
- 真实票据首次打开由读取句柄判断。发生网络错误、超时或直播意外结束后，控制器只为本次自动重试申请一次预算。[重连计时](../apps/android/core-player/src/main/java/org/simplelive/player/PlaybackNetwork.kt) 使用单调时钟，按失败次数等待 450、900 或 1800 毫秒，另加 0 至 119 毫秒抖动。退避期间监听默认网络，断网时保留剩余时间并撤销定时器，恢复后继续计时。通知与计时器到点均重新查询当前默认网络，重复通知只放行一次。默认网络存在不保证直播服务可访问。
- 手动暂停、普通后台或观看模式下缺少 Surface 时解除监听，保留尚未执行的重试。恢复播放条件后重新检查网络。即使断网时原读取尚未报错，恢复旧票据也会先等待默认网络，此时不新增失败或重试计数。明确无网却无法注册通知时停止等待并提示手动重试。系统无法查询网络状态时沿用有限退避。本地 Demo 不依赖网络状态。

- 同房切画质或手动换线时使用原会话编号，清除上一轮的失败记录和媒体指标。若处于暂停状态，直到恢复才打开读取器。自动换线后保留原线路的[失败记录](android-playback-metrics.md)，当前线路及解码信息单独报告。不记录播放地址。

### TV 自动选线和手选画质恢复

哔哩哔哩、斗鱼、虎牙和抖音的播放票据提供每条线路的 HLS 标记与视频编码提示。站点未明确声明编码时保留未知。TV 进房或手选画质时，若有多条线路，[播放器](../apps/android/core-player/src/main/java/org/simplelive/player/SourcePriority.kt)结合硬解能力、所选后端和近期故障排序。手选线路或恢复原画质时，指定线路优先。切换播放器时重新排序。菜单序号始终对应站点返回的原始顺序。

- 同一播放器在内存中保留最多 48 条故障记录，按房间、画质、线路序号、封装、编码和所选后端区分。发生网络、格式、HEVC 不可用或冻结故障的线路在 90 秒内降低优先级，出画后清除该记录。
- 按排序换线时，若上条线路发生重定向拒绝、网络类故障或 Media3 的普通解码失败（`DECODING`），新 FLV 线路可重新使用所选后端。其他自动换线沿用兼容后端。HLS 始终交给 Media3。RustFLV 自动回退时，只要起始或当前线路未明确为 HLS，仍执行 HEVC 限制。
- [观看页](../apps/android/app-tv/src/main/java/org/simplelive/tv/WatchScreen.kt)手选新画质时，暂存同房最后出画的票据、档位和线路，不并发读取两路媒体。试播最多启动三次。若首帧前因网络、格式、HEVC 能力或画面停滞而无法继续，可用原票据和原播放路径再尝试一次，合计最多四次。恢复优先于自动降档，不改手选偏好。新档出画后释放旧票据。拒绝访问、限流、未开播、过期和取消均不触发这次恢复。

### RustFLV 的 HEVC 解码

实验路径接收增强 FLV 的 `hvc1` 和旧式 CodecID 12。Android 按配置事件中的尺寸、位深和参数集建立解码器。VPS、SPS、PPS 必须依次带四字节 Annex B 起始码，合并为一个 `csd-0`。当前只接收 4:2:0、亮度和色度同位深的 Main 8 位或 Main10 配置，实测样本仅有 8 位。尚未验证 HDR、色彩映射、B 帧重排和实际站点的各种扩展标签。

1. [AndroidHevcPlatform](../apps/android/core-player/src/main/java/org/simplelive/player/HevcPlatform.kt) 通过系统常规解码器列表核对 HEVC、分辨率和 profile，排除编码器、必须使用安全播放或隧道播放的组件。API 29 起优先选择系统明确报告的硬件实现。诊断显示实际组件名及系统分类。缺少分类时显示“软硬件未知”。
2. 选择 RustFLV 后，用户须在「播放与弹幕」中明确同意「HEVC 软件解码回退」才能尝试软解。内置 HEVC 样本有独立授权，两项默认关闭。[HevcPolicy](../apps/android/core-player/src/main/java/org/simplelive/player/HevcPolicy.kt) 对软件和未分类实现都限制为 8 位、长边不超过 1280、短边不超过 720、观测包速不超过每秒 30 帧。读取每段至少 190 毫秒的递增视频 PTS 计算速率，端点容许 1 毫秒取整误差。初次观测最多等 300 毫秒。两轨任一发生背压或读完后仍无法观测速率，立即放弃软解。
3. 启动软解前和播放期间约每秒读取一次系统热状态。达到 `SEVERE`、读取失败、观测窗口失效或观测到过高的包速时停止软解。API 24–28 不提供此热状态接口，真实票据不允许走未分类或软件路径。调试包仅对 `demo-hevc.flv` 和 `demo-hevc-legacy.flv` 两个本地样本允许在用户确认后跳过旧系统缺少的热状态检查。
4. 已选硬解启动失败或卡住时，仅在存在允许的备用实现时重开一次同线路读取，保留会话号，用新的尝试编号、解封装器及解码器验证软件条件。无解码能力、温控不允许或软解失败时尝试下一条线路。无可用线路则提示切换画质或线路。回退沿用原有重试预算。RustFLV 自动转交 Media3 的兼容尝试禁止选择 HEVC，防止绕过限制。用户直接选择 Media3、HLS 播放及 AVC 播放维持原有路径。

软解使用系统 MediaCodec 组件，没有引入额外的解码库。设备能力声明不能证明能持续解码。复测使用[离线 HEVC 矩阵](android-media-matrix.md#hevc-flv-设备复测)，需单独核实真实电视上的硬件路径、热稳定性及长期丢帧。

### 实验后端的 FLV 缓冲

选择 MediaCodec 或 Rust FLV 后，在「播放与弹幕 → FLV 缓冲」选择档位。默认均衡。以下时间均为本地压缩队列的媒体时间，单位为毫秒。Media3 和 HLS 保持自己的加载策略。

| 档位 | 启动水位 | 缓冲耗尽后的恢复水位 | 每轨队列上限 |
| --- | ---: | ---: | ---: |
| 低延迟 | 50 | 150 | 600 |
| 均衡 | 120 | 360 | 2,000 |
| 稳定 | 350 | 1,200 | 4,000 |

任一轨达到水位即可开始解码。生产者遇到背压、流到尾部或从第一包起等待超过水位时长的两倍（至少 150 毫秒）即放行，避免稀疏帧或大包造成互等。出画后若停止更新超过 1.5 秒且两轨队列均空，采用恢复水位。更换生效中的档位会重建一次输出，保留会话和手动暂停意图。数值属于实验初值，无法据此推算端到端延迟。

### 实验后端的首帧调度

MediaCodec 和 RustFLV 共用[起播规则](../apps/android/core-player/src/main/java/org/simplelive/player/BufferProfile.kt)。音频解码后可先向 AudioTrack 写入 PCM。有 Surface 时，首次非空视频输出到达且已有 PCM，就在同一轮启动音轨并检查视频调度。若视频迟迟没有输出，从首次有 PCM 的起播检查算起，满 350 毫秒后不再等视频。无 Surface 的听直播直接启动音轨，恢复视频时沿用正在播放的音频时钟。

音轨启动后，首次成功提交之前允许视频最多提前 25 毫秒排队，覆盖 AAC 首包领先画面约 21 至 23 毫秒的常见情况。向 Surface 提交时仍按音频时钟指定预期呈现时间。首帧已经提交或音轨尚未启动时，上限为 15 毫秒。超过上限的帧留在解码器输出端，下一轮再检查。一般丢弃落后超过 90 毫秒的帧。若起播时音轨等满 350 毫秒仍未收到视频输出，允许先显示一帧落后不超过 250 毫秒的画面。此后恢复 90 毫秒限制，必须收到同步范围内的视频帧渲染回调才进入播放状态。已出画后切到听直播再恢复，仍采用 15 毫秒上限。暂停后重新起播则按新尝试计时。两种 HEVC-FLV 样本的实测分布和限制见[首帧排队对照](android-hevc.md#首帧排队对照)。

### 音频输出失败

MediaCodec 和 Rust FLV 在收到首个有效 PCM 缓冲区后，按此时的输出格式创建 AudioTrack。忽略空缓冲区和配置包，避免连续格式通知导致音轨过早创建。诊断只记录预设的故障分类，如 `audio_track`、`audio_write` 和 `audio_play`。

若诊断报“音频输出”，先核对音频解码器和音轨状态。AAC 解码器初始化、AudioTrack 写入、启动或读取播放头失败，都可能触发这条路径。即使在调度视频帧时启动音轨失败，也按音频故障处理。

- 实验后端播放 AVC 时，在现有预算内可用 Media3 重试同一线路。若 Media3 也报告音频故障，有备线时按原规则换线，同一线路不会在两个后端之间来回重试。
- RustFLV 已识别 HEVC 时，音频故障终止本次播放，提示“音频解码或播放失败，请重试或切换线路”。此时不会自动尝试 HEVC 软件解码、改用 Media3 或切换线路。视频解码器本身失败时，仍执行上文的 HEVC 授权和温控策略。

## 视频停滞与首帧时间

实际格式、关键帧、位深、压缩包速率和迟到丢帧的取值方式与验证结果见[诊断与连续回放](android-playback-metrics.md)。排查起播慢时，可用[首帧分段计时](android-playback-metrics.md#首帧分段计时)区分准备解码器、等待视频输出和等待提交的耗时。

[FrameTimes](../apps/android/core-player/src/main/java/org/simplelive/player/FrameTimes.kt) 记录从本次媒体尝试开始到首帧提交、首帧呈现事件及应用收到回调的时间，单位为毫秒。诊断面板还显示最近一次帧间隔，原值保存在 `PlaybackState.frames.lastIntervalUs`，单位为微秒。无效的首帧时间戳留空。提交与呈现按各自的单调时钟基准计算，不与流内 PTS 相减。

| 读数 | MediaCodec | Media3 |
| --- | --- | --- |
| 首帧提交 | 首次向 Surface 定时释放有效输出缓冲的调用时刻 | `VideoFrameMetadataListener` 即将提交的通知时刻 |
| 首帧呈现 | `OnFrameRenderedListener` 提供的纳秒时间戳 | `onRenderedFirstFrame` 传入的 `renderTimeMs`，属于播放器侧代理值 |
| 首帧回调 | 控制线程实际收到系统回调的时间 | 控制线程实际收到播放器回调的时间 |
| 帧间隔 | 相邻有效渲染时间戳之差，尚无两次有效时间戳时显示提交间隔 | 提交通知的间隔，不代表屏幕刷新间隔 |

播放器每秒检查一次进度，关闭诊断面板后仍检测冻结。只在诊断开启时额外发布约 1 Hz 的快照。检测不复制图像，不参与帧调度。两条路径均须已收到首帧且连续提交至少三帧，相邻提交相隔不超过 1.5 秒。MediaCodec 在 API 34 及以上且已取得八个递增的有效渲染时间戳后，按渲染时间戳判断视频推进。其他情况参考提交和回调，减小设备漏报回调时误重建的风险。

判定画面冻结要求 Surface 有效、连续至少 6 秒没有视频进度，同时音频每次采样都在推进且累计至少 5 秒。实验后端读取 AudioTrack 的实际播放位置，即使视频进入缓冲也继续检查音频。Media3 仅在播放中且音频解码器输出计数增加时采用播放器位置作为代理。无音频、音频停顿或回退、大幅跳时、采样间隔超过 2.5 秒都会清除本轮冻结证据。暂停、退到后台、切台和停止均撤销旧采样。常规首帧与缓冲超时另行处理。

同一线路在预算内最多重建一次。重建会取消旧读取并重新创建整条输出，音频可能短暂中断。实验后端对 AVC 改用 Media3，HEVC 按上文的软解与换线策略处理。再次冻结时尝试备线或结束并给出失败原因。这里无法识别画面内容相同但仍正常出帧的上游输入。仅能取得提交进度的设备也可能漏掉提交后的显示故障。

## 手机听直播

[手机整机验证](android-mobile.md)中，按 Home 时部分设备会先销毁 Surface 再触发 onStop。用户已启用听直播时，Activity 在离开提示阶段提前停用视频，用户取消离开则在 onResume 恢复。控制器也允许正在播放的音频在显示层短时缺失时保留，真正进入普通后台仍会挂起。测试分别比对进后台前、音频输出确认后和重新出画后的尝试编号。

TV 与手机的默认策略相同。仅当用户主动开启听直播且前台媒体服务已经接管播放器时，才允许脱离 Surface 继续听。服务与页面应在主线程操作同一个 `LivePlayer`，保持房间票据有效。下列调用顺序适用于已经开始观看的房间。

| 场景 | 主线程调用 | 播放器行为 |
| --- | --- | --- |
| 交给前台媒体服务 | `player.audioOnly(true)`，再 `player.detach(oldView)` | 关闭视频解码，保留音频时钟、读取句柄、会话与当前尝试 |
| 从服务回到观看 | `player.attach(newView)`，再 `player.audioOnly(false)` | 已在听直播时可等待新 Surface 就绪，再从关键帧恢复。无需再次调用 `play` |
| 普通后台、休眠或服务失去前台资格 | `player.background()` | 无论听直播开关如何，停止读流和输出并交还音频焦点。返回允许播放的状态后调用 `foreground()` |
| 主动暂停、继续 | `player.pause()`、`player.resume()` | 暂停时释放输出，焦点恢复和前后台变更均不会代替用户继续 |
| 显式退出、定时结束 | `player.stop()`，不再复用时 `player.close()` | 取消重试、关闭输入和输出、清除听直播请求 |

本实现复用原有混合流。Media3 停用视频轨，丢弃旧压缩数据时保留最近的可解码关键帧，以便重新选择视频轨时在现有队列内定位。直播读取句柄每次尝试只签发一次，若底层确需重新拉流，由控制器按现有预算决策。实验后端释放视频 MediaCodec，清掉压缩视频队列并唤醒等待空间的解封装线程。恢复时跳过非关键帧，再按同一 AudioTrack 的播放位置调度画面。

听直播通过连续两次音频播放位置采样确认进入播放状态。持续停顿约三秒转入缓冲，继续沿用缓冲超时处理。手机服务可读 `PlaybackState.audioOnly` 确认当前准备、播放或缓冲的输出模式。该字段在暂停或挂起时为 false，服务需单独保留用户偏好。播放焦点被暂时打断时等待系统允许恢复，永久丢失焦点或拔出耳机时转为暂停。

关闭视频解码后仍可能下载视频字节。开启诊断后，`receivedBytes` 约每秒报告本次尝试经数据源读取的累计字节，包括本地样本、播放列表或混合音视频内容，不含传输协议开销。视频提交数见 `frames.submittedFrames`。预读缓存可能使短时间内读数不变，不能据此判断网络已停止或节省了多少流量。本轮未实现独立音频线路选择。

## 在 Windows 复测

从仓库根目录运行。准备好 Android SDK 36、NDK 28.2.13676358、适用的 JDK 和 Python 3，确保 `ffmpeg` 含 libx264 和 AAC 编码器。将 `JAVA_HOME` 与 `ANDROID_HOME` 指向本机安装位置。示例使用 Android TV x86 模拟器。切换设备时同时更新 Rust target、Gradle 的 `abis` 与 `ANDROID_SERIAL`。

```powershell
& ./tools/prepare-windows.ps1
rustup target add i686-linux-android
adb devices
$env:ANDROID_SERIAL = 'emulator-5582'
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :core-player:testDebugUnitTest :core-player:lintDebug :core-player:connectedDebugAndroidTest
```

将上面命令中的序列号换成 `adb devices` 的实际输出。避免两个 Gradle 构建同时改写同一份生成绑定和编译缓存。报告在 `target/android/build/core-player/` 下，JVM 测试在 `test-results/`，设备测试在 `outputs/androidTest-results/`，Lint 在 `reports/`。

[合成媒体脚本](../tools/android-fixtures.py) 在仪器测试与 TV 调试构建前生成输入，单独运行可用 `python tools/android-fixtures.py`。使用 FFmpeg 内置 testsrc2 图案和 440 Hz 正弦波，无外部直播素材。视频为 640×360、25 fps、AVC，音频为 48 kHz 双声道 AAC，总长 24 秒。HLS 复用同一组压缩样本，TS 分片每段约 2 秒。媒体和逐文件 SHA-256 清单位于 `target/android/demo/` 和 `target/android/demo.sha256`。不同 FFmpeg 版本需重新核对哈希。

## F06 百次会话资源回收

在下述 Gradle 命令中增加 `-Pandroid.testInstrumentationRunnerArguments.rustFlv=true`，或者在 `am instrument` 中加 `-e rustFlv true`，可将 50 次 FLV 的解封装路径切到 Rust。另 50 次仍由 Media3 播放 HLS。2026-12-20 在 API 34 x86 TV 上完成此组合，早先一轮用时 80.964 秒。调整首帧排队和音频错误分类后，再次以 RustFLV 和 Media3 HLS 交替创建与关闭 100 个会话，用时 130.593 秒。10 个计数检查点齐全，最后共释放 200 个解码器、50 个 FLV 读取句柄，未检测到关闭后的页面回调。两次运行时的模拟器负载未固定。测试要求释放至少 200 个解码器、50 个读流句柄，检查 FLV 解析句柄归零、控制与读流线程结束、旧页面没有新的回调。系统焦点、耳机事件与过期监听器另见[音频焦点测试](android-audio-focus.md)。

[PlayerReleaseTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerReleaseTest.kt) 的常规检查在同一个 Surface 上交替播放 FLV、HLS、FLV，播放中直接关闭，逐次核对音视频解码器释放计数、播放线程退出和旧回调。仅 `releaseOneHundredSessions` 需要显式启用。沿用上面的设备设置，在前台保持测试 Activity，单独运行以下命令。

引入缓冲档位及有限的起播音频等待后，在同一台 API 34 模拟器再次运行 RustFLV 与 Media3 HLS 组合，100 次通过，总计 122.547 秒。两轮测试均与其他本机任务共享硬件，不能用总时长评估单次切台延迟。

更新断网等待和 Media3 释放逻辑后，API 34 再测同一组合，100 次通过，共 81.014 秒。最后一次计数为释放 200 个解码器和 50 个 FLV 读取句柄。增加 Media3 首帧分类后，API 34 再次用 RustFLV 和 Media3 交替跑完 100 次，耗时 98.318 秒，累计释放数量仍为 200 和 50。期间另有 ARM64 平板抽测，耗时不用于回归判定。API 24 与 API 34 上另各通过 35 项常规播放器检查，其中包括直接关闭复用 Surface 及 6 项网络状态变化检查。更新跨播放器交接逻辑后，API 34 再跑 100 次交替创建和销毁，用时 95.417 秒。最后一条进度记录确认释放了 200 个解码器和 50 个 FLV 读取句柄。系统网络回调另在 [API 35 专用模拟器](android-playback-metrics.md#默认网络丢失与恢复)验证。

```powershell
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 '-Pandroid.testInstrumentationRunnerArguments.class=org.simplelive.player.PlayerReleaseTest' '-Pandroid.testInstrumentationRunnerArguments.f06=true' :core-player:connectedDebugAndroidTest
```

测试在同一 Activity 中交替创建 50 个 MediaCodec FLV 会话和 50 个 Media3 HLS 会话。FLV 使用带计数的本地读取句柄，经过正式播放器的匿名数据源。HLS 使用本地播放列表和 TS 分片。两者均不请求直播站点。每次必须收到首帧回调、确认音视频已经输出，再用 PixelCopy 采样验证彩色画面。失败、自动重试或后端与预期不符都会中止测试。

停止后等待同一会话进入空闲状态，重复关闭，再等待控制线程和 FLV 读流线程或 Media3 播放线程退出。每个线程最多等待 5 秒。每轮检查焦点监听、Surface 绑定、网络回调、输入与输出均已解除，关闭后页面回调计数为零。

| 资源 | 通过条件 |
| --- | --- |
| FLV 读取句柄 | 每轮至少创建一个，创建、取消、关闭次数一致 |
| MediaCodec 与 AudioTrack | 播放前后对比两个解码器的持有状态，确认释放后句柄清空，已推进播放位置的 AudioTrack 返回未初始化状态 |
| Media3 | 音频与视频 DecoderCounters 均记录了输出缓冲，释放次数等于初始化次数 |

每十轮报告一次累计计数。完整运行至少释放 200 个音视频解码器、50 个 FLV 读取句柄。最终以设备测试 XML 的执行结果为准，跳过不能记为通过。测试在未混淆的调试构建中读取本模块持有的资源字段，不改变正式播放器。这里的读取句柄用 UniFFI 的测试构造器实现，未测量真实网络、Rust 播放票据和互动订阅的存活数量，也没有测量驱动内部显存。

## 已采集的证据

2026-12-20，Windows x64 主机，Android 14 TV 模拟器 SimpleLiveTV，API 34，x86，1920×1080，60 Hz，Debug 构建。以下为首轮本地 FLV 设备测试的一次记录。输入使用 FFmpeg 7.1.1 生成，`demo.flv` 的 SHA-256 为 `a11e8eceb50b7eafa60c594bfc4ebfdc1fe8f88c1aa4932560dd66a027c07296`。

| 实际后端 | 打开资产 | 读取首包 | 首个关键帧 | 首帧回调 | 视频解码器 | 音频解码器 |
| --- | ---: | ---: | ---: | ---: | --- | --- |
| Media3 | 189 ms | 220 ms | 未采集 | 810 ms | `c2.goldfish.h264.decoder` | `c2.android.aac.decoder` |
| MediaCodec | 3 ms | 3 ms | 5 ms | 869 ms | `c2.goldfish.h264.decoder` | `c2.android.aac.decoder` |

上表以控制线程收到首帧回调为准。仪器测试另用 PixelCopy 缩小采样并验证 Surface 存在多色画面。此处未计入点击、房间解析、真实网络或屏幕扫描延迟。「音画偏差」是实验后端提交视频时相对播放时钟的估算，无法代替外部音画同步测量。

同日引入分段首帧指标后，在两台 TV 模拟器并行复测相同 FLV。下表是一次 debug 运行，单位为毫秒。列中的 Media3 呈现时间取播放器事件值，回调排队时间会随设备负载变化。

| 系统 | 后端 | 首帧提交 | 首帧呈现 | 收到回调 |
| --- | --- | ---: | ---: | ---: |
| API 24 | Media3 | 111 | 147 | 148 |
| API 24 | MediaCodec | 73 | 163 | 310 |
| API 34 | Media3 | 743 | 746 | 785 |
| API 34 | MediaCodec | 541 | 543 | 678 |

该轮播放器模块通过 19 项 JVM 测试。两台设备各通过 8 项常规播放器测试，均按配置跳过一次 F06 长测。视频中断而音频持续的恢复用例全程在 API 24 为 8.754 秒，在 API 34 为 10.749 秒，包含启动、故障注入、重建和画面检查。

加入听直播后，播放器模块通过 24 项 JVM 测试。API 24、API 34 模拟器各通过 11 项常规设备用例，该轮未开启 F06。首次复测发现 Media3 恢复视频轨时重新打开了直播读取句柄。改为保留最近关键帧并限制同次尝试的句柄创建后，两台设备均通过原有的单句柄断言。

听直播专项复测使用相同的合成 FLV。下表为进入音频播放状态后和约一秒后等待 Surface 时的累计读数。所有读数均来自本地数据源。两个后端的音频都在推进，视频解码器已停用，视频提交计数未增加。

| 系统 | 后端 | 起始字节 | 随后字节 | 间隔内新增字节 |
| --- | --- | ---: | ---: | ---: |
| API 24 | Media3 | 1,049,791 | 1,049,791 | 0 |
| API 24 | MediaCodec | 368,114 | 449,919 | 81,805 |
| API 34 | Media3 | 1,049,791 | 1,049,791 | 0 |
| API 34 | MediaCodec | 394,650 | 479,118 | 84,468 |

Media3 采样前已预读约 1 MiB，短窗口内没有新增读取。实验后端仍读取混合流。此处只验证本地读取与解码器状态，真实网络用量及设备耗电需另测。

- [JVM 测试](../apps/android/core-player/src/test/java/org/simplelive/player) 覆盖旧尝试失效、错误分类、重试预算、兼容回退、暂停意图、100 次状态创建和停止、队列背压、时间戳及音频计数回绕。另用虚拟采样时间验证批量回调、无效渲染时间戳、低频视频、音频缺失与停顿、时间轴跳变、采样中断、冻结重建次数和稳定播放预算恢复。
- [仪器测试](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerDeviceTest.kt) 覆盖三条 FLV 路径、暂停恢复、替换 Surface、重复停止、快速切换本地源、HLS 播放和前后台恢复。测试中的休眠通过调用播放器前后台接口模拟。Surface 的系统重建会增加尝试编号，测试要求中间确实发生挂起，不能把失败退避或换后端算成初次成功。
- 故障用例通过 UniFFI 的 `NoHandle` 测试对象注入断流、限制访问、过期和阻塞读取，不向站点发送请求。重试预算的设备用例需要模拟器具有默认网络，否则会停在「等待网络恢复」。
- [RetryDelayTest](../apps/android/core-player/src/test/java/org/simplelive/player/RetryDelayTest.kt) 使用合成时间验证中途断网、重复通知和到点时仍无网。[NetworkRetryDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/NetworkRetryDeviceTest.kt) 使用普通 debug 测试包中的 `demo.flv`、模拟默认网络与匿名读取句柄。API 24 及以上均可复测，无需实际联网、切换系统网络或额外矩阵资产。用 `-e class org.simplelive.player.NetworkRetryDeviceTest` 选择整个类。核对暂停、后台、Surface 重挂、计时到点漏收断网通知、监听注册失败、重复通知、切台及关闭时的打开次数与状态，并检查恢复后的实际画面。另在默认网络查询尚未返回时下达停止命令，要求查询结束后不再增加尝试或打开读取器。此组验证不覆盖系统网络服务或真实站点行为。
- `videoStopsWhileAudioContinuesAndOutputIsRebuiltWithoutDiagnostics` 在内存中移除合成 FLV 第 2 秒后的全部视频 tag，保留音频。关闭诊断面板后，测试要求先由实验后端呈现首帧，再报告输出重建，同一线路的下一次尝试必须由 Media3 播放完整样本并通过 PixelCopy 画面检查。该故障模拟视频样本断供，未模拟驱动卡死。
- `media3KeepsOneReaderWhileListening`、`codecKeepsOneReaderWhileListening` 和 `rustFlvKeepsOneReaderWhileListening` 通过本地 FLV 读取句柄验证三条路径。打开听直播后解除 Surface 绑定，检查视频轨与解码器已停用、音频仍有输出、累计提交帧数不再增加。请求回看后等待新 Surface，再查会话、尝试、读取句柄计数不变，PixelCopy 能采到画面。另一个用例从无 Surface 状态开始，验证普通后台、主动暂停和显式停止优先于听直播。
- 分享实测结果时仅保留上述计数和解码器名。不得附带媒体链接、请求头、账号、聊天原文或整份系统日志。

HLS-fMP4 与 HEVC 的本地起播结果见[离线矩阵](android-media-matrix.md)。四站各档真实线路、物理待机、百次真实切台、低端盒子、4K 稳态、长稳和功耗仍须单独验证。模拟器的渲染回调和解码器名称不足以判断电视硬解、端到端延迟或整机功率。

## 听直播后恢复画面的首帧检查

进入听直播再恢复画面时，读取句柄、会话和尝试号保持不变。由控制线程接收的首帧或缓冲事件还要经过一次排队。如果两次模式切换排在它前面，旧视频的“播放中”事件会抢先取消恢复画面时设置的 15 秒超时。现在切换视频输出时同步更新版本号。排队中的视频事件只在同一个版本生效。读取失败与流结束仍按原输入和尝试处理。

[PlayerDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerDeviceTest.kt) 中的 `stalePlayingAfterListeningRoundTripCannotCancelFirstFrameWatchdog` 在本地 FLV 真正出画后安排上述顺序。检查点位于旧事件之后、新解码器尚未报告首帧之前。此时必须为 `PREPARING`，API 29 以上还检查超时任务仍在队列中。之后需要同一会话和尝试出现新增视频提交、进入播放状态，并通过 PixelCopy 核对 Surface 上的图案。

2026-12-20，API 34 x86 模拟器。两份测试 APK 的 63 个资产与原生库文件逐一相同。修改前 `6263a9d58526…` 在检查点得到 `PLAYING`，断言失败。修改后 `d1b268cea13a…` 通过。保留的测试日志为本机 `target/android/v18-before-route.log` 和 `target/android/v18-after-route.log`。这个测试复现的是排队次序，不能用来估计真实设备上的发生率。

## 重定向被拒绝时的换线

三种播放后端都使用同一个票据读取入口。此前在哔哩哔哩切线路、抖音切画质时，输入层拒绝了重定向。播放器把这类错误和媒体不兼容一起处理，改用 Media3 再开了一次原线路，第二次仍被拒绝。详见[当时的四站抽测](android-tv.md#rust-flv-访客抽测)。

对 `OPEN` 和 `READ` 阶段，只有原因是 `INVALID_INPUT` 或 `UNSUPPORTED` 且详情完整命中允许的 `redirect_*` 分类时，控制器才跳过原线路的兼容重试。TV 有排序时按[选线规则](#tv-自动选线和手选画质恢复)尝试下一条，其余情况由 Media3 探测备线。没有备线时停止尝试当前档位。原失败仍计入四次总预算，换线计入一次自动重试。原有请求头作用域、域名和重定向限制保持不变。拒绝访问和请求过频仍直接停止。

解封装、解码错误继续沿用各自的恢复策略。例如使用 Rust 读取的 AVC 测试流在文件头损坏或 EOF 截断时，允许在同一条线路上使用 Media3 尝试恢复。诊断面板分开显示两次尝试，首次保留[固定解封装代码](android-flv.md#固定错误码)。

2026-12-20 先用原有策略运行 [PlaybackRecoveryTest](../apps/android/core-player/src/test/java/org/simplelive/player/PlaybackRecoveryTest.kt)，19 项中有两项未通过。单线路应停止时仍请求重试，多线路应切至索引 1 时仍为 0。修改后另加入细分码与阶段对应检查，全组 20 项通过。报告在本机 `target/android/v19-old-redirect.xml` 和 `v19-new-redirect.xml`。

[PlayerDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerDeviceTest.kt) 在 API 24 和 34 两台电视模拟器上用合成票据检查两条路径。测试故意让第二次尝试失败，以便同时核对首次与末次故障。

- `firstOpenDetailSurvivesFallbackAndUntrustedReadDetailIsRejected` 依次选择三种后端。首次打开拒绝跨域重定向后直接换线，备线读入被拒绝时保留第一次的 `redirect_domain`，丢弃备线中带有额外参数的详情。停止后清空故障记录。
- `rustFlvDemuxDetailStaysWithFirstAttemptAfterSameSourceFallback` 分别传入错误的 FLV 版本和截断的标签头。首次解析失败保留 `flv_invalid_header` 或 `flv_truncated`，Media3 在原线路重开时得到 `http_403`，不再自动尝试。

## 自动降低画质

在电视和手机观看直播时，播放器先尝试当前画质的兼容后端和可用备线。全部用尽后，如果有明确的封装不支持、视频解码器初始化失败或 HEVC 不可用记录，且本轮尚有启动预算，才考虑自动切到较低一档。普通解码中断、数据损坏、无轨道信息的解码器错误、纯音频故障、超时、权限和限流都不会触发降档。地址过期和重定向拒绝沿用各自的处理规则。

[站点库](../crates/simple_live_sites/src/quality.rs) 只比较当前票据已列出的画质 ID，选出最接近当前档位的一档。菜单不按标号或显示顺序统一排序，显示名称也不参与判断。

| 站点 | 可用依据 |
| --- | --- |
| 哔哩哔哩 | 从菜单中取比当前 `qn` 小的最大值 |
| 虎牙 | `0` 表示原画，其他档按正码率比较 |
| 抖音 | 仅识别 `origin`、`uhd`、`hd`、`sd`、`ld` 的先后顺序 |
| 斗鱼 | 不同入口可能按协议或实际获配档重排，`rate` 也无法可靠表示高低，保留手选 |

菜单有重复、未知或无效 ID，找不到当前档位，或没有更低档时就停止。[页面请求](../apps/android/shared/src/main/java/org/simplelive/android/RoomLoad.kt) 通过原票据异步申请候选档。取票失败后不重复发起同一次降档，站点仍可拒绝该档。自动选择不会覆盖电视按站点记住的手选画质。遥控器打开控制栏或手机打开画质菜单可看到「自动降档」。

[播放计划](../apps/android/core-player/src/main/java/org/simplelive/player/Playback.kt) 将降档计为一次自动恢复，保留原会话、首次及最近失败和已用的启动次数。一次选择最多降一档，降档后的失败不重新获得四次预算。播放稳定后可恢复换线和重试预算，继续保留自动降档记录。新一档从首线开始使用 Media3，已有 HEVC 禁用条件继续生效，其他情况下只有 API 29 及以上且能核实为硬件加速的 HEVC 解码器才可用于自动降档。

等待新票据时，弹幕保留同房订阅，暂停会按原规则停止订阅。主动切换线路、播放器或房间时取消旧请求，迟到结果只释放票据。暂停时收到的新票据要等用户继续播放才打开，之前排队的终态也不能再让新画面显示「重试」。

### 自动降档的离线检查

2026-12-20，API 34 电视模拟器，独立 ARM32 调试包通过转译运行。新加的 6 项 [JVM 检查](../apps/android/core-player/src/test/java/org/simplelive/player/QualityFallbackTest.kt) 在 Windows 宿主机通过。设备用例使用合成字节和真实播放输出，无需账号或站点连接。

- [播放器测试](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerDeviceTest.kt) 修改 FLV 中的视频编码标记。覆盖兼容回退、暂停且 Surface 已移除时接收低档票据、恢复后出画与迟到结果。1 项通过，用时 3.989 秒。
- [电视观看页](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvRoomSwitchTest.kt) 给原画提供两条播放器都无法识别的输入。备选菜单故意将 500 放在 2,000 前面，检查实际选择的是 2,000。验证同会话继续出画、保留聊天和手选偏好、低档也失败时共启动四次、暂停和恢复、限流、主动改选、切换播放器及关闭页面。9 项通过，用时 69.873 秒。

日志分别在本机 `target/android/v21-armcheck-player.log` 和 `v21-armcheck-tv.log`。此处验证的是恢复逻辑，码率仅用作合成档位编号，不能据此判断四个站点日常返回的菜单或真实设备解码能力。
