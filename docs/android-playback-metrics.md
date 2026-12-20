# Android 播放诊断与连续回放

## 指标口径

[PlaybackState.media](../apps/android/core-player/src/main/java/org/simplelive/player/MediaDiagnostics.kt) 是当前会话中本次尝试的快照。切线路或重建输出会新建计数，听直播与恢复视频可在原尝试内切换。读取与导出只用诊断字段，不包含房间、媒体地址、原始音视频包或图像。

| 字段 | 来源与限制 |
| --- | --- |
| 后端、封装、解码器 | `backend` 标记本次实际运行的 Media3、MediaCodec 或 RustFLV 路径。后两者共用 Android MediaCodec 和 AudioTrack。封装来自读取句柄或本地样本标记。解码器名取系统实际创建的实例，不能只凭名字断言硬件加速。 |
| 视频、音频 | 使用送入解码器的输入格式，报告 MIME、视频尺寸、音频采样率和声道数。AVC、HEVC 的位深优先取 ColorInfo，否则解析 Annex B SPS。未取得可靠值时显示未知。已确认缺少音轨与暂未获得音频格式分开记录。 |
| 格式帧率、PTS 包速 | 前者取输入格式声明。后者取至少 1 秒单调视频 PTS 上的包间隔数除以首尾媒体时间差。重复、倒序或间隔超过 1 秒时清空窗口。大于 5 秒的前跳或超过 500 毫秒的回退另计入 `timestampJumps`。包速受解封装顺序影响，不能代表实际屏幕呈现帧率。 |
| 首关键帧 | 自尝试启动到解封装器首次交付带关键帧标记的视频压缩包。Media3 对连续输入的第一条视频轨使用[转发观察器](../apps/android/core-player/src/main/java/org/simplelive/player/ObservedExtractors.kt)，包括 FLV、连续 TS 和连续 fMP4。本地 `demo.m3u8` 通过 [HLS 分片观察器](../apps/android/core-player/src/main/java/org/simplelive/player/ObservedHlsExtractors.kt) 复用相同统计。Media3 仍负责清单、分片及解封装器复用。 |
| 首帧、提交数 | 分别记录提交、可用的呈现时间戳及收到回调的时刻。提交数不能证明所有帧都上屏。两条直接使用 MediaCodec 的路径另显示视频解码启动、首次送入和首次非空输出。各后端的事件来源见[播放器说明](android-player.md#视频停滞与首帧时间)。 |
| 丢帧 | Media3 读 `DecoderCounters.droppedBufferCount`，按每次视频渲染器启用后的增量累计，避免重复加上批量回调。两条自研输出只计音频或单调调度时钟下迟到超过 90 毫秒且被主动丢弃的解码帧。两种口径不可直接对比。 |
| 音画调度差 | 自研输出在决定提交或丢弃时，取视频 PTS 减去 AudioTrack 已播放 PCM 帧对应的位置。正值表示视频在前。`skewMs` 记录最近一次采样，`decoderStartup.firstSkewUs` 单独保留首次非空视频输出调度时的微秒差值。无音轨、尚无音频时钟、听直播以及 Media3 无可比时钟时显示未知。它不能测出扬声器与屏幕的物理延迟。 |

### 首帧分段计时

MediaCodec 和 RustFLV 在 `PlaybackState.media.decoderStartup` 中提供[起播快照](../apps/android/core-player/src/main/java/org/simplelive/player/DecoderStartup.kt)。以 `Ms` 结尾的字段记录本次媒体尝试开始后的相对毫秒数，不含房间解析或等待旧播放器释放的时间。未观测到的字段保留 `null`，Media3 的整个 `decoderStartup` 为空。诊断面板只展示其中部分时点。

| 排查步骤 | 字段与读法 |
| --- | --- |
| 输入与预缓冲 | `media.openedMs`、`media.firstPacketMs`、`media.firstKeyframeMs` 依次记录数据源打开、首次读到字节及首个带关键帧标记的视频包。`gateReadyMs` 是首次允许解码的时刻。音频也可满足缓冲水位，所以放行时未必已有视频关键帧。 |
| 音频 | `audioStartedMs` 是音频解码器启动完成，`firstPcmMs` 是首次成功写入 PCM，`audioPlayMs` 是 AudioTrack 的 `play()` 返回。三者都不能证明扬声器此时已经发声。 |
| 视频解码器 | `videoRequestedMs` 记录首次请求配置，`creatingMs`、`createdMs` 记录开始创建和取得实例，`configuredMs`、`startedMs` 记录配置和启动完成。请求至创建之间可能包含选择解码器和确认软件解码条件的等待。 |
| 视频包与画面 | `firstInputMs` 是首个压缩视频包成功送入，`firstOutputMs` 是首次取到非空解码输出。`firstSkewUs` 取该次输出首次参与调度时相对音频时钟的微秒差。此时没有音频时钟就留空，即使稍后音轨启动也不回填。 |
| 提交与呈现 | `frames.firstSubmittedMs` 取首次定时释放视频缓冲前的调用时刻，`firstReleaseMs` 取该调用成功返回后的时刻。`droppedBeforeSubmit` 为首次提交前累计主动丢弃的迟到帧数。`frames.firstRenderedMs` 与 `frames.firstCallbackMs` 分别取设备报告的渲染时间和应用收到回调的时间。 |

[首帧排队对照](android-hevc.md#首帧排队对照)中的 `schedule` 为首次提交减去首次非空输出。该区间可能包括启动音轨、等待音频播放头推进、丢弃迟到帧和后续解码。音轨启动后首帧最多提前 25 毫秒排队，此后恢复 15 毫秒，详见[调度条件](android-player.md#实验后端的首帧调度)。比较两组数据时应同时看渲染时间戳、回调和丢帧数。[汇总脚本](../benchmarks/android/hevc_startup.py)要求已知的渲染时间落在提交与回调之间，缺测值不参与渲染分位数计算。

暂停再继续会创建新尝试，所有时点重新计量。若首帧尚未提交就切到听直播，播放器保留本次尝试的输入、音频和缓冲放行记录，清除未完成的视频解码器计时。恢复画面时从新解码器的配置请求开始重新记录视频阶段。已提交过首帧则继续保留原来的首帧计时。复测见 [DecoderStartupTest](../apps/android/core-player/src/test/java/org/simplelive/player/DecoderStartupTest.kt) 和 [BufferProfileTest](../apps/android/core-player/src/test/java/org/simplelive/player/BufferProfileTest.kt)。

## 失败与自动恢复

[PlaybackState.recovery](../apps/android/core-player/src/main/java/org/simplelive/player/PlaybackRecovery.kt) 随状态一同发布，关闭诊断面板时仍可读取。它只包含枚举、预定义错误码、编号与计数，不包含输入参数、房间、异常原文或响应内容。

* `firstFailure` 和 `lastFailure` 分别保留同一次选择中的首次与最近一次有效失败。失败前两者均为空，仅失败一次时两者相同。使用快照中的 `session`、`attempt`、`sourceIndex` 和 `backend` 判断哪次播放、哪条线路和哪个实际后端出错。线路下标从 0 开始，显示给用户时加 1。
* `automaticRetries` 计入控制器已批准的自动恢复，包括原线路重试、解码器或后端回退及换线。`sourceFallbacks` 只计其中选择了不同线路的次数。待网络、退避时已计数，不能当作新线路已打开或已出画的证据。耗尽预算或访问受限等终止错误更新快照，不增加次数。
* 在 `RECOVERING` 中，外层 `sourceIndex` 可以已指向下一线路，外层 `attempt` 与媒体指标仍属于刚结束的尝试。例如第 1 条打开失败后，第 2 条出画时可见 `attempt=2, sourceIndex=1`，同时 `lastFailure.attempt=1, lastFailure.sourceIndex=0, lastFailure.stage=OPEN`。若要确认最终线路已播放，应核对该次 `PLAYING` 的线路、尝试编号及首帧回调。
* 自动恢复出画、稳定播放后重置重试预算、暂停和前后台切换均保留快照。手选线路、切画质重新播放、主动重试、切换后端触发重启、打开新房间及停止会清空。手动选择仍处于暂停或等待 Surface 时，媒体指标也清空，下一次开始播放才增加尝试编号。

打开诊断面板后，若本轮发生过失败，播放器在原报告末尾追加摘要。原有会话首行、首帧与帧间隔行保持原格式。首次和最近一次相同时只显示「首次失败」和计数。以下为合成示例，尝试和线路均按从 1 开始的序号展示。

```text
首次失败  尝试 1  线路 2  打开输入 · 输入无效  redirect_domain
最近失败  尝试 4  线路 3  读取 · 超时  timeout
自动重试 3  其中换线 1
```

面板关闭或尚未失败时不拼接摘要。每次展示和导出使用同一份诊断文本，构造文本时再次核对细分码白名单。无输出时可用 `diagnostics(true, onInactiveReport)` 在主线程获取非空闲状态的只读报告，避免重复发送失败事件触发页面操作。关闭、切台、切换诊断开关或状态已变化时丢弃过期回调。设备用例 `openingDiagnosticsAfterFailureDoesNotRepublishOrRetry` 检查失败后再开面板、迅速关开面板及切台期间的回调。

`stage` 是检测到故障的阶段，`reason` 是该阶段可确认的原因。优先保留读取句柄的 `OPEN` 或 `READ` 和桥接错误，Media3 其余错误按公开错误码区分解封装、解码器和音频输出。自研输出分开记录 `DEMUX`、`VIDEO_OUTPUT` 与 `AUDIO_OUTPUT`。现场无法确认更细原因时保留 `FORMAT` 等宽分类。仅从换线、`TIMEOUT` 或 `UNSUPPORTED` 无法断定站点拒绝访问。

- `AUDIO_OUTPUT/DECODER_INIT` 表示自研输出在音频解码器启动前失败。`AUDIO_OUTPUT/FORMAT` 包括启动后处理音频、写入或启动 AudioTrack、读取播放头失败，以及 Media3 报告的音轨错误。即使故障发生在视频调度期间，失败快照仍保留音频阶段。实验后端的 AVC 路径保留同线路兼容回退，已识别 HEVC 的 RustFLV 路径则停止自动尝试。两者的终止提示和恢复方式见[音频输出失败](android-player.md#音频输出失败)。
- 进度检测报告的普通首帧或缓冲超时为 `WATCHDOG/TIMEOUT`，起播后画面停滞为 `WATCHDOG/FROZEN`。若 Media3 起播超时时已经持续观测到关键帧、有效输出环境和充足缓冲，却仍未提交画面，控制器会记为 `VIDEO_OUTPUT/TIMEOUT`，在原有预算内每条线路至多重建一次。

`detail` 是可选的底层输入分类。仅当匿名读取句柄打开或读取失败时，播放器才在读取线程上查询当前句柄。只保留完整匹配的 `redirect_format`、`redirect_protocol`、`redirect_origin`、`redirect_domain`、`redirect_port`、`redirect_path`、`redirect_limit`、`http_100` 至 `http_599`、`invalid_input`、`unsupported_codec`、`tls`、`network`、`timeout` 或 `expired`。句柄尚未创建、查询失败、未知值或夹带其他内容时为空。诊断值不改变恢复策略。如果第 2 条线路打开时出现 `redirect_domain`，第 3 条线路随后读取超时，首条快照仍保留第 2 条线路的错误，末条快照单独报告第 3 条线路的超时。两者之间的其他失败只反映在计数中。

离线复测使用 [PlaybackRecoveryTest](../apps/android/core-player/src/test/java/org/simplelive/player/PlaybackRecoveryTest.kt) 和 [PlayerDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerDeviceTest.kt)。后者的 `failedFirstSourceCanBeReselectedWithoutStaleFailure` 用合成读取句柄让第 1 条首次打开失败，在第 2 条实际出画后暂停、重选第 1 条并恢复，核对两次 Surface 画面与三次打开顺序。`explicitRetryClearsFailureBeforeOpeningNewReader` 核对主动重试不会沿用前次拒绝记录。`firstOpenDetailSurvivesFallbackAndUntrustedReadDetailIsRejected` 在三种后端分别注入有效的打开错误码与夹带附加内容的读取错误码，检查首次失败保留、末次错误分类正确且附加内容已丢弃。其余用例覆盖换台取消退避、重试耗尽、访问受限和 Rust FLV 回退。

## 可选设备测试

按[离线媒体矩阵](android-media-matrix.md)生成 720p 样本并以 `-PmatrixProfile=720p` 构建、安装播放器测试 APK。参数要与 APK 中的清单一致。以下命令在仓库根目录 PowerShell 执行，设备序列号按实际调整。

```powershell
$serial = 'emulator-5584'
$runner = 'org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner'
$case = 'org.simplelive.player.PlayerContinuityTest'
adb -s $serial shell am instrument -w -e class org.simplelive.player.PlayerMatrixTest -e matrixProfile 720p $runner
adb -s $serial shell am instrument -w -e class $case -e matrixProfile 720p -e matrixSeconds 35 -e matrixBackend MEDIA_CODEC $runner
adb -s $serial shell am instrument -w -e class "$case#uninterruptedPlayback" -e matrixProfile 720p -e matrixSeconds 600 -e matrixBackend RUST_FLV $runner
```

[PlayerMatrixTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerMatrixTest.kt) 对三种后端分别检查普通、长 GOP、无音频 FLV，另以 Media3 检查 HLS-TS 和 HLS-fMP4 的连续字节输入。每次核验实际后端、封装、视频尺寸、AVC 位深、PTS 包速、音频、首关键帧、首帧回调、PixelCopy 测试图和唯一读流句柄的释放。

[PlayerContinuityTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerContinuityTest.kt) 省略 `matrixSeconds` 会跳过。支持 25 至 43,200 秒，时长仅控制连续播放项。可选后端为 `MEDIA3`、`MEDIA_CODEC`（默认）和 `RUST_FLV`。普通整组运行要求设备有默认网络以走正常退避路径，输入仍全部来自本地。按 `SLPLAY` 输出及仪器测试结果检查以下各项。

1. `uninterruptedPlayback` 使用[连续回放输入](../apps/android/core-player/src/androidTest/java/org/simplelive/player/FlvReplay.kt)。剔除 12 秒 FLV 的有限时长元数据和视频结束标记，保留首轮配置。根据每轮 564 个 48 kHz AAC-LC 包的采样总数，每轮递增 12,032 毫秒。只保留一份样本，循环时不返回 EOF。检查始终是同一会话、一次尝试、一个读取句柄，不能进入恢复或缓冲。诊断检查提交持续增长、丢帧累计值无倒退、无大幅 PTS 跳变。每分钟和结束时再检查画面，报告正式采样期的提交与丢帧增量以及所采调度差的绝对峰值。
2. `audioLeadsAndLateVideoIsDropped` 固定用 MediaCodec。先发送音频，再补发第 2 秒至 6.6 秒间的视频包，保留各轨内部顺序和原 PTS。要求出现迟到丢帧计数增量，并在同一尝试中恢复，继续提交超过 30 帧后用 PixelCopy 检查画面。
3. `jumpFallsBackToReferenceOutput` 使用向前跳变 7 秒的 FLV。要求 MediaCodec 尝试记录一次视频跳变，下一次尝试用 Media3 打开正常输入，跳变计数清零。
4. `networkErrorAfterFirstFrameRecoversOnTheSameSource` 在确认出画、读取到第 8 秒的标签后注入读流异常。默认网络可用时应退避后重新打开同一线路，保持会话和后端。
5. `finiteLiveInputDrainsThenReopensUnlikeAnEndlessReplay` 以直播票据传入完整的 12 秒有限 FLV。要求首个稳定样本后继续输出超过 8 秒并新增超过 60 次提交，流尾触发同会话第二次打开。以上恢复测试都核对两次打开、两个句柄最终均已释放。

### 1080p60 预热和内存采样

[主机脚本](../benchmarks/android/continuity.py) 只运行连续播放用例。以下示例为 Windows 上的 x86 TV 模拟器，使用优化的 Rust 库与调试仪器 APK。换设备时将 ABI 和序列号一并替换。若要在同一测试包上依次验证其他后端，可将 `RUST_FLV` 换为 `MEDIA_CODEC` 或 `MEDIA3`。固定输入，关闭弹幕，避免在同一设备并行运行其它测试。

```powershell
& ./tools/prepare-windows.ps1
$serial = 'emulator-5582'
python -B -X utf8 tools/android-media-matrix.py --profiles 1080p60
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 -PseparateAbiOutput=true -PoptimizedRust=true -PmatrixProfile=1080p60 :core-player:assembleDebugAndroidTest
adb -s $serial install -r target/android/abi/x86/core-player/outputs/apk/androidTest/debug/core-player-debug-androidTest.apk
python -B -X utf8 benchmarks/android/continuity.py --serial $serial --profile 1080p60 --backend RUST_FLV --warmup 180 --seconds 600 --interval 10
```

短时检查可用 `--warmup 10 --seconds 35 --interval 5`。预热默认 0 秒，允许 0 至 43,200 秒。正式采样为 `--seconds`，允许 25 至 43,200 秒，默认 300 秒。内存采样间隔至少 3 秒且不超过正式时长的三分之一。直接运行仪器测试时分别用 `-e matrixWarmup 180` 和 `-e matrixSeconds 600`。故障用例不预热。新脚本依赖新版测试 APK 的窗口和统计标记。

1. 设备核对合成 FLV 的 SHA-256、AVC/AAC 编码、位深、视频尺寸、首次有效 PTS 包速、音频采样率及声道数。首个关键帧、首帧提交和首帧回调必须可用。PixelCopy 验证 Surface 有彩色画面。只有实际创建视频和音频解码器、完成至少三次视频提交并收到首帧回调后才能进入预热。
2. 预热和正式采样期间持续核验同一会话、尝试、线路、解码器及尺寸。预热结束后的第一份诊断快照作为计数基线，发出 `SLPLAY WINDOW`。约每秒收到一次诊断，按主线程交付快照时的 `elapsedRealtime` 计时。预热或采样可能比要求略长，取实际值计算。结束后等待 `IDLE` 并确认读取句柄已归还，才发出 `SLPLAY METRICS` 结构化统计。
3. 主机收到窗口标记后开始定期读取测试进程的 `dumpsys meminfo`。同一设备命令在采集前后分别读 `/proc/uptime`，与 Android 的开机经过时间比对。结束读数向上留出 10 毫秒取整余量。整个区间须位于正式窗口内，启动、预热、跨越终点和无时间戳的读数均不计入。

每次生成一个 `target/android/continuity/*.json`，保留可直接阅读的 `playback` 摘要。统计字段按白名单导出，排除设备序列号、原始日志、地址、图像和媒体数据。仪器通过且结构化证据完整时 `playback_ok` 为真。总 PSS 通过下述覆盖检查时 `pss_ok` 为真。两者任一不满足，脚本返回失败。可用 `python -B -X utf8 benchmarks/android/test_continuity.py` 离线检查解析、窗口边界、覆盖、统计口径及导出过滤。

| 字段 | 含义 |
| --- | --- |
| `metrics.input_sha256`、`video_decoder`、`audio_decoder` | 实际使用的合成文件摘要与系统选中的解码器。不能仅凭组件名断言物理硬解 |
| `metrics.first_keyframe_ms`、`first_submit_ms`、`first_render_ms`、`first_callback_ms` | 相对开始播放尝试的首次事件。缺少可用呈现时间戳时 `first_render_ms` 为空 |
| `metrics.packet_fps`、`submitted_per_s` | 起播时连续视频包的 PTS 速率，以及正式窗口提交增量除以实际秒数。采样的是播放管线，无法据此断言每次提交都上屏 |
| `metrics.warmup_ms`、`elapsed_ms`、`samples` | 实际预热时长、正式采样时长和正式期诊断快照数 |
| `metrics.submitted`、`late_drops`、`late_drop_ratio` | 两条自研输出的迟到丢帧比例为 `late_drops / (submitted + late_drops)`，取正式窗口的计数增量。该值不含驱动、合成器和屏幕端丢失的帧。Media3 只提供提交数，后两项为空 |
| `metrics.cycle_ms`、`frames_per_cycle` | v2 的两条自研输出记录每轮音视频总时长和视频帧数。以前的 v1 记录仍按原口径读取 |
| `metrics.start_pts_us`、`end_pts_us`、`start_frame_index`、`end_frame_index` | 正式窗口起止两份快照中最后一次提交或主动丢弃的视频时间戳，相对于首个视频 PTS。按样本查找从零起算的跨轮帧号 |
| `metrics.expected_frames`、`late_drop_expected_ratio`、`unaccounted_frames` | 结束帧号减起始帧号、主动迟到丢帧数除以该差值、主机据此计算的未计入帧数。Media3 缺少同口径的边界，以上三行字段均为空 |
| `metrics.decoder_drops` | 仅 Media3 的视频渲染器丢弃计数增量。不与主动迟到丢帧合计或直接比较 |
| `metrics.max_abs_skew_ms` | 自研路径正式期内诊断采样的最大音画调度差绝对值，Media3 为空 |
| `samples_kib`、`pss_kib` | 每条记录含主机发起采集的 UTC、设备端相对正式窗口起点的 `elapsed_s` 和采集区间上界 `capture_ms`。分项汇总样本数、首末值、中位数、峰值、覆盖情况和满足条件时的线性斜率。缺失分类为空，系统解码器和合成器等独立进程未计入 |

#### 长测中止与记录

从启动仪器采样开始，主机最多等待预热时间、正式时长和额外 100 秒。等不到正式窗口开始，或在期限内没有结束，记为 `host_timeout`。用 Ctrl+C 中止时记为 `interrupted`，保存 JSON 后继续传递中断。两种情况下脚本都会尝试停止测试包，设备已离线时也保留原有中止原因。仪器进程异常退出时记录可识别的播放故障，否则记为 `instrument_exit`。

正常结束要求最后一条进度与结构化结果中的时长、采样数、视频提交数、丢帧数和调度差峰值一致。早先的每分钟进度可供核对。缺少完整播放证据时，`playback_ok`、`pss_ok` 均为假，`metrics` 为空，半程内存采样不计入结果。报告中不写设备序列号、原始诊断和系统异常文本。脚本或主机被强制终止时仍可能无法生成文件。

[离线测试](../benchmarks/android/test_continuity.py)模拟了 12 小时等待、手动中止后清理超时、仪器进程异常退出与三种后端的计数不符。模拟时钟只用于核对脚本行为。12 小时实体电视长稳尚未验证。

#### PSS 覆盖与趋势

按请求的正式采样时长选择长测或短测规则。各段按设备记录的实际时长等分，恰在分界处的读数归入后一段。用每次采集开始的设备时间计算相邻间隔，最长缺口也计入窗口开头至首点、末点至窗口结束两段。以下为脚本的采样有效性检查，独立于应用内存目标。

| 正式时长 | 最少读数与分布 | 允许的最长缺口 |
| --- | --- | --- |
| 至少 60 秒 | 前、中、后三段各有读数，至少 3 个且达到计划数的 75%，向上取整 | 2.5 倍采样间隔与正式窗口 40% 中的较小值 |
| 少于 60 秒 | 前后半段各有读数，至少 2 个 | 2.5 倍采样间隔与正式窗口 60% 中的较小值 |

通常等一个采样间隔再取首点，计划点不含窗口终点。长测中若间隔超过请求时长的四分之一，改在半个间隔取首点，随后等间隔采集，避免最大允许间隔下只能取得两个点。600 秒、间隔 10 秒时计划 59 点，至少需 45 点，各段均要覆盖，最长缺口不能超过 25 秒。

总量、Java 堆、原生堆和图形内存分别检查。每项 `coverage` 中的 `ok` 表示该项是否通过，`planned` 和 `minimum` 是计划数与最低数量，`section_samples` 列出各段计数，`max_gap_s` 和 `gap_limit_s` 为实际和允许的最长缺口秒数。时间倒退或重复也不通过。各项仅在通过且有至少三个有效时间点时，用设备时间进行线性拟合，报告 `slope_kib_per_min`。其它情况为 `null`。斜率描述采样窗口内的变化，无法单凭斜率认定泄漏。

单次采集超时、命令失败、时间戳无效或某一分项缺失都会形成缺口。只要播放结束并核实了设备时间边界，已有有效读数和描述统计仍会保存。若总计覆盖不足，保留 `playback_ok=true`，并报告 `pss_ok=false`、`failure=insufficient_pss`。此时中位数和峰值只代表已采集的时刻。若播放中断且无法核实结束边界，则沿用对应的播放错误类型，不把半程数据作为完整窗口的 PSS 结果。

#### 连续播放能验证的范围

- **迟到丢帧分母。** [自研输出](../apps/android/core-player/src/main/java/org/simplelive/player/CodecOutput.kt) 的原有比值只统计已交付的非空解码输出。v2 另用[回放时间轴](../apps/android/core-player/src/main/java/org/simplelive/player/ReplayTimeline.kt)核对固定样本。按 FLV 视频包的时间戳和有符号合成时间偏移还原 PTS，排序后精确查找两端的帧号。排除基线帧，包含结束帧。1080p60 的 720 个视频包随 AAC 填充占用 12.032 秒，跨轮平均约 59.84 包/秒。用 60 乘墙钟秒数会高估约 0.27%。无法精确对应到样本的时间戳会导致本轮校验失败。
- **帧数差异。** 预期帧数扣除已提交及主动迟到丢弃的增量得到未计入帧数。正值需要检查解码器内部丢弃和计数边界，负值判为无效。零差额仍不能证明每帧都显示了，也不能排除卡顿。PixelCopy 仅在抽查时验证彩色画面。
- **预热与停帧判断。** [LivePlayer](../apps/android/core-player/src/main/java/org/simplelive/player/LivePlayer.kt) 在控制线程生成累计计数，仪器测试到主线程收到快照时才记录时间。两次边界处的排队延迟不同时，帧计数覆盖的时段和 PSS 窗口可能略有错位。测试会先检查距离上次观察到提交增长是否超过 3.5 秒，再处理新提交。主线程长时间阻塞也可能触发 `frames_stalled`，需结合线程调度与渲染回调复核。
- **资源释放。** `IDLE` 及 `opened=1`、`released=1` 只证明控制器进入停止状态且唯一的测试读取句柄已关闭。该用例没有等待所有线程退出，也没有逐一检查 MediaCodec、AudioTrack 或驱动内存。专门的重复创建与销毁验证见[播放器资源检查](android-player.md)。

### 默认网络丢失与恢复

另一个可选分支观察 Android 实际的默认网络回调。仅在允许断网且调试连接独立于网络的隔离设备上执行。先让设备没有默认网络，再单独运行下列方法。测试自身不改变系统联网状态。

```powershell
adb -s $serial shell am instrument -w -e class "$case#networkErrorAfterFirstFrameRecoversOnTheSameSource" -e matrixProfile 720p -e matrixSeconds 35 -e matrixOffline true $runner
```

此时读流异常应进入“等待网络恢复”。测试要求至少 2 秒无计时重试且首个读取句柄已释放。保持断网，依次暂停与继续、转后台与前台、解绑与重新挂接 Surface。每次恢复都必须回到等待状态，仍为第 1 次尝试，重试计数不变，额外观察 1 秒不得打开新句柄。看到 `SLPLAY 已挂起` 后，在 60 秒内恢复设备默认网络。要求系统回调触发第二次打开并再次出画。此流程覆盖系统网络通知与本地票据的组合，仍需另测真实直播服务器的断流、过期和网络切换。

## 实测记录

2026-12-20，Windows 主机，Android TV API 24 x86 模拟器，720p30 合成输入。以下为一次早期调试构建的 11 个起播场景，均通过。表格每格依次为首关键帧毫秒数、首帧回调毫秒数、首次通过格式检查时的累计丢帧数。

| 输入 | Media3 | MediaCodec | RustFLV |
| --- | --- | --- | --- |
| AVC/AAC FLV | 18 / 275 / 0 | 2 / 351 / 0 | 8 / 366 / 0 |
| 长 GOP FLV | 11 / 182 / 0 | 2 / 356 / 0 | 3 / 228 / 0 |
| 无音频 FLV | 10 / 200 / 0 | 9 / 393 / 3 | 1 / 187 / 0 |
| HLS-TS 连续字节 | 15 / 182 / 0 | 未测 | 未测 |
| HLS-fMP4 连续字节 | 19 / 164 / 0 | 未测 | 未测 |

上述记录只验证起播。所有输入均读到 AVC、1280×720、8 位、PTS 包速 30/s。起播阶段的丢帧数不用于推断 1080p60 稳态丢帧率。

同日，在 Android TV API 34 x86 模拟器上以 `matrixProfile=720p`、`matrixSeconds=35`、`matrixBackend=RUST_FLV` 运行全部 5 项连续与故障测试，耗时 79.541 秒，全部通过。

| 用例 | 观察结果 |
| --- | --- |
| 连续输入 | RustFLV 持续 35,281 毫秒，36 个诊断样本，新增提交 1,056 帧，新增迟到丢帧 0，所采调度差绝对值最大 14 毫秒 |
| 视频延迟后补发 | MediaCodec 记录 88 次迟到丢帧，在同一次尝试内继续出画 |
| 时间戳跳变 | MediaCodec 在会话 1 捕获一次跳变，Media3 在尝试 2 恢复 |
| 正常读到直播流尾、注入读取异常 | 两项均保持会话 1、原线路和 RustFLV 后端，尝试 2 恢复画面 |

这里的 14 毫秒只描述定期采到的调度差，无法代表逐帧或硬件实测的音画偏差上限。尚未验证实体设备长稳、功耗或热表现。

API 35 x86_64 手机模拟器开启 `matrixOffline=true`，使用 720p 输入和 RustFLV。断开模拟器 Wi-Fi 和蜂窝网络后注入读取异常，首轮验证等待及恢复耗时 14.785 秒。2026-12-20 加入暂停、后台和 Surface 重挂后复测耗时 12.753 秒。首个句柄已释放，恢复默认网络前保持尝试 1，恢复后系统回调触发同一会话第 2 次尝试并重新出画。结束后核对飞行模式关闭、Wi-Fi 与移动数据均开启。两台 TV 模拟器使用虚拟以太网，另以 [NetworkRetryDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/NetworkRetryDeviceTest.kt) 注入网络变化，不能据此判断 TV 系统实际断网通知行为。

### 按样本帧号核对连续回放

2026-12-20，API 24 x86 TV，四轮均用同一个播放器测试包 `5c2f66a3a1ce…` 和 1080p60 合成 AVC/AAC 文件 `e95a1fd186ce…`，系统解码器为 `OMX.google.h264.decoder` 和 `OMX.google.aac.decoder`。按上文命令指定 `--warmup 3 --seconds 30 --interval 5`，逐次切换后端。四份报告的播放和总 PSS 覆盖检查均通过，每轮取得 5 个内存读数。

| 后端 | 正式窗口，毫秒 | 起止帧号 | 预期帧 | 提交帧 | 主动迟到丢弃 | Media3 渲染器丢弃 | PSS 中位数，KiB |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Rust FLV | 30,037 | 225 → 2,023 | 1,798 | 1,798 | 0 | — | 51,965 |
| MediaCodec | 30,046 | 232 → 2,030 | 1,798 | 1,798 | 0 | — | 51,007 |
| Media3 首轮 | 30,087 | — | — | 1,686 | — | 82 | 56,640 |
| Media3 复测 | 30,057 | — | — | 1,799 | — | 0 | 57,379 |

用 FFprobe 读取原文件所有视频包的 `pts_time`，逐项与直接从 FLV 标签计算的 720 个 PTS 相符。首尾为 21,000 和 12,004,000 微秒。以首帧为原点，每轮平移 12,032,000 微秒，独立查到的四个窗口边界与仪器报告一致。两条自研输出的未计入帧数和两种迟到率均为零，调度差绝对值采样峰值均为 14 毫秒。

Media3 首轮期间 Windows 可用提交量一度降至约 403 MiB。关闭另一台闲置模拟器后，可用提交量回到约 24 GiB，再用同一安装包复测。主机负载没有固定，无法据此确认首轮丢帧原因或给后端排序。原始统计在本机 `target/android/continuity/` 下，对应文件前缀依次为 `20261220T053305`、`20261220T053341`、`20261220T053417`、`20261220T053503`。

另用 640×360 的本地 HLS-TS 清单验证首次委托、准备中切源和休眠后重建。[两项设备测试](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerDeviceTest.kt)要求首个关键帧时间不晚于首帧回调，并确认包速为 25 ± 0.1/s。该样本未覆盖自适应切轨或真实 HLS 分片网络。
