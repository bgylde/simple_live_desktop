# Android 弹幕与离线回放

手机、平板、折叠屏和 TV 的弹幕刷新率默认使用「自动」，已保存的手动档位继续生效。[屏幕刷新率](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/OverlayRefresh.kt)按当前分辨率筛选支持的模式。只在有滚动弹幕时请求高刷新率。Android 15 起使用[视图帧率请求](https://developer.android.com/develop/ui/views/animations/adaptive-refresh-rate)，较早版本使用窗口的刷新率偏好。系统最终决定生效频率，诊断中的 FPS 表示动画调度目标。真实直播在省电、低电量或发热时，按[系统监听策略](android-power.md)临时减少特效、同屏数量和刷新频率。离线基准保持固定配置。

## 如何复现

使用 [本机基线](BASELINE.md) 所列的 Rust、JDK、Android SDK 与 NDK。将 JDK 配置到 `JAVA_HOME`，确保可从命令行调用 Python 3。TV 调试包还会用支持 libx264 的 FFmpeg 生成本地视频样本。以下 PowerShell 7 命令在仓库根执行。先启动一台 x86 Android TV 模拟器，确认 `adb devices` 仅列出目标模拟器。使用其他设备时按实际 ABI 改写 `-Pabis`，并安装相应 Rust 目标。

```powershell
& ./tools/prepare-windows.ps1
cargo test --locked --release -p simple_live_danmaku
cargo test --locked --release -p simple_live_ffi --lib overlay::
cargo test --locked --release -p simple_live_chat -p simple_live_ffi --lib
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :core-danmaku:testDebugUnitTest :core-danmaku:connectedDebugAndroidTest
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:connectedDebugAndroidTest "-Pandroid.testInstrumentationRunnerArguments.class=org.simplelive.tv.DanmakuLabTest"
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:installDebug
```

在 TV 调试版 Simple Live 中选择「设置 → 弹幕回放」。默认只使用合成消息，无需登录、视频或直播间。方向键移动焦点，确认键循环选值。默认种子为 42，速率为每秒 20 条。下表各项改变后均从头回放，清空上一轮的计数、计时与画布。

| 操作 | 选项或效果 |
| --- | --- |
| 每秒条数与种子 | 每秒 0、5、20、50、100、200 条，种子 42、7、2026。每秒 0 条时不开启消息工作线程 |
| 定速 | 持续或固定 12、30、60、600、780 秒。以单调时钟排程，固定模式的目标输入条数为速率乘以秒数。选择每秒条数或定速时长会退出压力序列 |
| 运动与外观 | 速度 0.5、1、1.5、2 倍，字号 16、22、28 dp，区域 25%、50%、100%，彩色或白色。运动速度只影响轨迹时长，输入密度由每秒条数控制 |
| 绘制与过滤 | 帧率上限 20、30、60，测宽缓存上限 0、16、96 KiB。过滤全部使用正则 `.*`，仍生成并过滤每批消息 |
| 诊断 | 开启时更新计数和分位值，关闭时不分配直方图、不更新每秒计数。两种模式都保留结束通知。空闲输入不安排周期性诊断，只在定时结束时更新总耗时 |
| 视频 | 无视频、Media3 · FLV、MediaCodec · FLV、RustFLV。仅 TV 调试入口提供视频，切换时从同一文件开头播放 |
| 停止、启动、重新播放 | 停止保留中止时的快照，启动或重新播放会重置本轮。退到后台释放视频和弹幕，回前台按当前选项重播 |

「压力序列」在 12 秒内生成 1,120 条消息。点击「重新播放」可使用相同的种子和设置复测。

| 单调时间 | 输入 | 累计条数 |
| --- | --- | ---: |
| 0 至 2 秒 | 空闲 | 0 |
| 2 至 7 秒 | 每秒 20 条 | 100 |
| 7 至 8 秒 | 每秒 1,000 条 | 1,100 |
| 8 至 12 秒 | 每秒 5 条 | 1,120 |

区间含起点、不含终点。固定输入结束后，程序等到计时窗口结束且最后一条消息离场，再定格报告并停播。此时检查「弹幕」和「帧回调」均归零。「已完成」旁的总耗时包含离场时间，可能大于输入时长。手动停止时的快照可能还有待绘制内容。

种子和输入序号决定正文、位置和颜色，样本含中文、英文、组合字符和 Emoji。每 16 条中，第 1 条置顶、第 9 条置底。工作线程按实际时间分批投递，所以批次大小、入场时间与可见数量可能随负载变化。对照时固定视口和种子，每次只改变一个参数。

### 同一视频的对照方法

[TV 调试页](../apps/android/app-tv/src/debug/java/org/simplelive/tv/DanmakuLabActivity.kt) 在同一块画布后面插入 SurfaceView。样本由 [生成脚本](../tools/android-fixtures.py) 合成，640 × 360、25 FPS、AVC/AAC、FLV、24 秒，带正弦波音轨。播放器按 16∶9 居中显示，超过样本时长时循环。收到播放器第一次 PLAYING 事件后开始计时和消息输入。实际呈现时间还受系统合成影响。后续视频循环或缓冲不会重置弹幕时钟。用诊断区的会话、尝试号和实际后端核对是否出现回退，出现回退时分组记录。

| 对照 | 操作与边界 |
| --- | --- |
| B2、B3 | 选每秒 0 条，分别指定 Media3、MediaCodec、RustFLV。三轮使用同一文件，无互动连接。调试页、画布及操作区仍存在 |
| B4 局部 | RustFLV、每秒 20 条、过滤全部。输入由合成消息生成，未包含站点协议接收和解析。可检查过滤后空屏，不据此估算完整协议成本 |
| B5 局部 | 保持视频、种子和密度不变，切换至不过滤。与上一轮的差值还包含过滤规则本身的变化，不能直接视作合成开销 |
| B6 | 此页没有聊天列表。独立的[短时交错回放](../benchmarks/android/scenarios.md)已提供八行模拟聊天列，仍须另测正式移动端聊天列表的增量 |
| B7 局部 | 保持 B5 的输入，逐轮调整帧率或密度，记录帧间隔、等待和各类丢弃。帧率档联动可见项上限，目前只有 Canvas 渲染器 |

建议先用 12 秒定速核对输入数。每秒 20 条时应有 240 条，过滤全部时应全部被屏蔽，帧回调为 0。正式性能测量还需要等价优化构建、真机和外部采样。若在调试版预演稳态流程，可选 780 秒连续输入，外部工具跳过前 180 秒再采集 600 秒，避免把离场阶段纳入样本。页面分位值包含预热和离场，仅供定位。每组至少交错运行 3 次，记录实际解码器、温度、输出刷新率、亮度、音量、供电和样本校验值。

默认短测顺序为 Media3、MediaCodec、RustFLV，再检查停止时画布和视频层一起撤销。RustFLV 选项使用 Rust 解封装并由 MediaCodec 输出。测试通过 `PlaybackState.media.backend` 确认实际后端。播放器回退或中途切换尝试的结果不会作为原后端的有效采样。

在单台 TV 测试设备上运行以下命令。可选参数 `replayReport` 会在短测后依次选择无视频、Media3、MediaCodec 和 RustFLV，四轮均使用 1,120 条压力序列，等待自然离场并校验空屏与帧回调。每轮输出一行 `SLREPLAY`。另一参数 `replayCompare` 用于等长输入对照，每轮输出一行 `SLWINDOW`。两参数可单独使用，也可同时传入。

```powershell
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 -PoptimizedRust=true :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest
adb install -r target/android/build/app-tv/outputs/apk/debug/app-tv-debug.apk
adb install -r -t target/android/build/app-tv/outputs/apk/androidTest/debug/app-tv-debug-androidTest.apk
adb shell am instrument -w -e class org.simplelive.tv.DanmakuLabTest -e replayReport true -e replayCompare true com.simple_live.tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

### 等长输入的采样口径

[可选对照](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/DanmakuLabTest.kt) 将同一个 RustFLV 本地样本从头播放四次。固定种子 42、每秒 20 条、12 秒共 240 条、22 dp、速度 1 倍、区域 50%、缓存上限 96 KiB、彩色、诊断开启。依次执行 B4 全过滤、B5 30 FPS、B7 60 FPS、B7 20 FPS。全过滤组要求 240 条消息均被屏蔽、无轨迹交付、无可见项且窗口末没有待绘制回调。绘制组要求实际交付轨迹并记录到非空绘制间隔。

- 从收到第一次 PLAYING 且即将启动弹幕输入时开始计时。达到 12 秒且最后一批消息处理完毕后，在主线程读取一次计数。若工作线程或界面有延迟，以 `elapsed_ms` 为准。比较前需要核对各窗口实际时长。
- `process_cpu_ms` 为 Android 进程已用 CPU 时间的增量，`main_cpu_ms` 为其中主线程的 CPU 时间增量。前者包含播放器、测试进程中的其他线程与诊断开销，不含其他系统进程。两者不能相加，均不能换算为整机功率。
- `visible` 与 `scheduled` 记录输入窗口末的在场条数和待刷新状态。绘制组采样时仍可能有弹幕在场，后续切换时会撤销旧画布。自然离场检查使用独立的 `SLREPLAY`。
- 全过滤组仍跨界生成消息并调用 Rust 过滤与排版接口，未产生可绘制轨迹。两组的正则规则、文字测量、轨道分配、绘制与合成均有差异。此对照不隔离单项成本，也没有模拟 WebSocket 收包、站点协议解析或聊天列表。

## 手机与 TV 播放页的流畅度

在 Android 6 的 MiBOX4 上，只有几条弹幕时，原来的 [观看页](../apps/android/app-tv/src/main/java/org/simplelive/tv/WatchScreen.kt) 仍会让系统合成整个透明窗口。视频层由硬件输出，弹幕所在的窗口则经过 GPU 合成。在 1080p、60 Hz 输出下，应用每秒重绘 55 次时，屏幕可能只呈现 45 次更新。

- [手机播放页](../apps/android/app-mobile/src/main/java/org/simplelive/mobile/MobileApp.kt)和 TV 都按最后一条在场轨道收放画布，约两行一档。Rust 排版始终使用扣除边距后的完整视口和用户选定区域，画布高度变化不清屏、不换订阅。一次 TV 直播抽测时，系统报告的弹幕合成区域从 1920 × 1080 缩到 1920 × 360。
- 排版线程为已入场的文字和描边[生成透明位图](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/TextRasterizer.kt)，滚动时复用。每代布局中在途和在场位图的预算取应用堆上限的 10% 和 12 MiB 中的较小值，单张不超过 2048 × 256。超限时仍直接画字。改色和调整透明度立即对旧条目生效。精简及节能档沿用单次绘字加底托。诊断中的「缓存」仅统计测宽缓存。
- [动画时钟](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/Timing.kt)按垂直同步时间插值，保留毫秒以下的位移，避免在 120 Hz 下按 8、8、9 毫秒交替移动。首帧和额外重绘使用视图的帧时间。实际进入绘制函数的时间只用于统计间隔。
- Android 的 [FLV 读取](../crates/player-net/src/stream.rs) 首块立即返回，后续在每批最多 16 毫秒内合并短读，减少跨语言调用。每批最多 64 KiB。HLS 沿用原读取方式。

### 手机真机短测

M511CD 使用 arm64 调试包、优化版 Rust、Media3 和静音本地 FLV。在[全屏测试](../apps/android/app-mobile/src/androidTest/java/org/simplelive/mobile/MobileFlowTest.kt)中固定种子 42、16 dp、50% 区域、自动刷新，预热 5 秒后采样 10 秒。基线已包含 TV 侧共用的帧时间和读取改动，手机仍在整个视频区域逐帧画字。下表记录 120 Hz 下的单轮结果。

| 每秒输入 | 测试阶段 | 窗口呈现 FPS | 超过 12.5 ms 的间隔 | 窗口绘制耗时 P95 | 结束时画布高度 |
| --- | --- | ---: | ---: | ---: | ---: |
| 1 条 | 基线 | 119.82 | 1 / 1197 | 1.60 ms | 1156 px |
| 1 条 | 画布收缩、预绘和位移插值 | 119.77 | 1 / 1196 | 1.19 ms | 288 px |
| 20 条 | 基线 | 119.41 | 5 / 1192 | 3.17 ms | 1156 px |
| 20 条 | 画布收缩、预绘和位移插值 | 119.25 | 6 / 1192 | 1.60 ms | 576 px |
| 20 条 | 同时复用置顶卡片 | 119.74 | 1 / 1195 | 1.36 ms | 576 px |

窗口呈现时间取自 SurfaceFlinger 的应用窗口层，绘制耗时用 `dumpsys gfxinfo` 的 `SyncQueued - DrawStart` 计算，包含同窗口其他组件。合成回放每 75 条附带一条置顶留言。每秒 20 条时，较长的帧反复出现在采样开始后约 2.5、6.25 秒，与置顶留言更新重合。[播放页](../apps/android/app-mobile/src/main/java/org/simplelive/mobile/PlayerScreen.kt)按显示位置复用卡片，详情按消息编号选择。另一次最终版本每秒 1 条测试时，系统实际采用 60 Hz，窗口为 59.95 FPS，597 个间隔均未超过 25 ms。不同刷新率的结果分开记录。这些短测不覆盖实际网络、温度或长期负载变化。

安装手机版调试包和仪器包后，在单台设备上运行以下命令。`SLMOBILE` 输出应用窗口重绘次数换算的 FPS 和采样起止时间。要测上屏间隔，需同时采集系统呈现时间。

```powershell
adb shell am instrument -w -e class 'org.simplelive.mobile.MobileFlowTest#fullScreenOverlayCadence' -e overlayPerf true -e rate 1 com.simple_live.app.debug.test/androidx.test.runner.AndroidJUnitRunner
adb shell am instrument -w -e class 'org.simplelive.mobile.MobileFlowTest#fullScreenOverlayCadence' -e overlayPerf true -e rate 20 com.simple_live.app.debug.test/androidx.test.runner.AndroidJUnitRunner
```

### TV 真机短测

使用独立 TV 调试包、优化版 Rust 和 MediaCodec。每轮在稳定出画后预热 7 秒，用 10 秒窗口记录应用重绘，同时约每 1.1 秒读取一次 `dumpsys SurfaceFlinger --latency` 的活动窗口数据。按第一列时间筛选窗口内样本，排除第二列尚未呈现的时间戳并去重。下表用第二列相邻呈现时间计算 FPS 和 P95。最后一次读取后窗口可能关闭，实际覆盖约 9.1 至 10 秒。

| 场景 | 修复前 FPS | 修复后 FPS | 修复前间隔 P95 | 修复后间隔 P95 |
| --- | ---: | ---: | ---: | ---: |
| 虎牙公开直播，自然弹幕 | 44.76 | 59.07、59.56 | 33.48 ms | 17.33、17.14 ms |
| 本地 FLV，100% 区域，每秒 20 条不同汉字 | 25.79 | 60.00、60.00 | 49.98 ms | 16.80、16.74 ms |
| 本地 FLV，50% 区域，每秒 1 条 | 未采集 | 60.00 | 未采集 | 16.74 ms |

直播用独立访客会话、静音播放，自动刷新、20 dp、50% 区域。采样首尾在场条数分别为 11 到 8、6 到 29、6 到 5。三个窗口中，超过 25 毫秒的间隔分别有 141/414、9/572、4/545。房间输入和码率会变化，仍有少量跨刷新周期的帧。另用 2560 × 1440 直播叠加每秒一条的合成消息，修复后两轮分别为 59.15、58.58 FPS。短测不能代表长时间播放或其他设备。

本地压力场景在[观看页仪器测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvRoomSwitchTest.kt)中使用静音的 `demo.flv`。每条轮换 8 个汉字，避免短句反复命中字形缓存。按上文安装调试包和仪器包后，执行以下命令。更换设备时将 `-Pabis` 调整为目标 ABI。输出的 `SLTV` 是窗口重绘统计，需另采集系统呈现时间。两个命令均不联网。

```powershell
adb shell am instrument -w -e class 'org.simplelive.tv.TvRoomSwitchTest#fullScreenOverlayCadence' -e overlayPerf true -e rate 1 -e area 0.5 com.simple_live.tv.debug.test/androidx.test.runner.AndroidJUnitRunner
adb shell am instrument -w -e class 'org.simplelive.tv.TvRoomSwitchTest#fullScreenOverlayCadence' -e overlayPerf true -e rate 20 -e area 1 com.simple_live.tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

## 数据流与指标

- [共享引擎](../crates/simple_live_danmaku/src/lib.rs) 负责过滤与防追尾。[移动绑定](../crates/simple_live_ffi/src/overlay.rs) 先返回待测量的索引，Android 使用实际字体测宽后批量回传。Rust 为新消息返回起点、终点、行中心和时长。每代布局分配独立句柄，拒绝旧批次、截断测量和回退时钟。
- [Android 画布](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/DanmakuView.kt) 使用单调时间做本地插值。变速保留当前进度。字号、区域、过滤或视口改变时清屏并更新布局。暂停时停订阅、冻结显示，恢复后仅接收新消息。切台与退出时先取消弹幕，再关闭播放票据。
- [绘制时序](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/Timing.kt) 在自动或手动上限达到当前屏幕刷新率时直接跟随 Choreographer 回调，不用整数周期近似 119.88 Hz 等频率。低于屏幕刷新率时按单调帧时间判断是否重绘，卡顿错过整帧后重置目标。90 Hz 屏幕上的 60 FPS 档交替跨越一个和两个刷新周期。父视图重绘、新消息和固定项到期可能引发额外绘制。
- 单批最多 64 条。共享引擎的待播上限是 500 条和 96 KiB，本路径每批配对测量。工作线程到画布最多在途 4 批，超过 2 秒的投递失效。20、30、60 FPS 档的画布同时最多显示 40、100、200 条。更高帧率沿用 200 条上限。固定项只安排到期唤醒。
- 「收」统计交给布局的条数，「入场」统计 Rust 成功分配轨道的条数，另计过滤、无效、过期和限流。「丢弃」汇总上游连接及投递队列溢出，「超时」和「超量」分别统计画布收到过晚及可见项过多。入场后仍可能在 Android 侧丢弃。布局计数在布局重建后从零开始。
- 「等待」从工作线程取得一批消息后开始，至主线程接收新增轨迹为止，包含过滤、测宽、排版和排队。没有新增轨迹或在投递前丢弃的批次不进入等待样本。「帧回调」表示当前是否已安排一次刷新，含固定消息到期唤醒。「缓存」按文本和宽度的预算估算，默认上限 96 KiB 和 256 项，未计系统字体缓存、GPU 或整个进程的内存。输入结束释放测宽缓存后，当前值可为 0。
- [回放报告](../apps/android/core-danmaku/src/debug/java/org/simplelive/danmaku/ReplayReport.kt) 的「输入」统计合成量，「可见峰值」记录实际绘制的最大条数，「缓存峰值」记录各批次结束时缓存预算的最大值。帧 P95 只统计连续非空绘制之间大于零的毫秒间隔，包含固定项的静止时间，不等同于视频帧率或系统丢帧。等待 P95 按投递批次计，包含 0 毫秒。两者均以 1 毫秒分桶，取向上取整的第 95 百分位名次。括号内为样本数，无样本显示「—」，超过 5,000 毫秒的分位值显示「>5000ms」。
- 普通屏蔽词和正则分开配置。正则集合最多 256 条，每条最多 64 个 UTF-16 单元，限制编译大小和嵌套深度。前后查找、反向引用或超限的集合应提示用户修改。校验失败时保留旧配置。

## 聊天掉线、缓冲和退出

聊天与音视频分别持有接收端。只有 [Rust 互动连接](../crates/simple_live_chat/src/client.rs) 决定是否重试。WebSocket 对网络中断和超时最多连续重试 3 次，依次等待 500、1,000、2,000 毫秒，每次增加 0 至 50 毫秒抖动。重新连接后经过 30 秒且收到有效协议回应才恢复预算。斗鱼在 Android 用 OkHttp 承担 WSS 传输，沿用同一套准入、心跳和退避逻辑。抖音首次连接未得到有效协议帧时直接结束。抖音 HTTP 续取使用站点游标与间隔，已有游标时才允许退避，重试至少间隔 1 秒。

当前聊天协议把 HTTP 429 与其他站点访问拒绝一起终止，不向宿主提供服务端等待时间。Android 不自动重复请求。网络重试耗尽后，可手动关闭并重新开启弹幕。访问受限或协议错误时，同一弹幕来源的开关、暂停恢复和重排都不会重试。重新进房会创建新来源。

[ChatReader.nextUpdate()](../crates/simple_live_ffi/src/chat.rs) 在接收线程同时等待消息和状态变更。一次唤醒通知可合并多个事件，状态不挤占原来的 256 条消息容量。空批次仅传递重连或恢复，原有 nextBatch() 仍只返回非空批次。电视端通过 DanmakuView.onChatStatusChanged 在右上角提示「弹幕重连中」或终止原因，恢复时清除提示。这个回调不控制播放器，静默房间无需轮询。

| 操作 | 聊天连接 | 画布 |
| --- | --- | --- |
| 同房换线、换画质、媒体缓冲或自动重试 | 保留已有直播订阅，继续接收连接状态和可见列表的增量 | 在等待播放时冻结位置，跳过等待期间的屏幕弹幕和测量 |
| 暂停 | 取消订阅和正在等待的退避 | 冻结画面，恢复时从空屏接收新消息 |
| 关闭屏幕弹幕 | 列表或付费留言仍可见时保留订阅，最后一个消费者关闭时取消订阅 | 清屏并撤销帧回调 |
| 隐藏整个视图 | 取消订阅和待交付的通知 | 清屏并撤销帧回调 |
| 退到后台、切台或退出 | 页面调用 stop()，先撤销当前订阅，退出和切台时再释放票据 | 清屏并隐藏故障提示，忽略旧来源的迟到批次 |

同房画质切换会产生新的播放票据。画布先核对派生新票据用的原票据，匹配后更新下一次订阅的入口，页面再释放原票据。已经建立的聊天读取器独立持有连接。工作线程尚在取得读取器时，如果正好遇到原票据已关闭，只在票据已更新的情况下改用最新票据。站点拒绝、限流和网络错误仍按原有策略处理。

## 聊天列表与付费留言

TV 默认不注册列表。移动页面需要列表时可使用下面的接口。所有调用都在主线程执行，播放票据仍由页面持有。

```kotlin
overlay.configure(DanmakuStyle(enabled = showOverlay, blocked = overlayWords))
overlay.setChatListener(ChatOptions(blocked = chatWords, regex = chatPatterns)) { rows ->
    adapter.append(rows)
}
overlay.showChat(ticket)

// 聊天面板隐藏时撤销列表和付费留言的投递，屏幕弹幕独立开关。
overlay.setChatListener(null)
```

- 保持 DanmakuView 可见，通过 DanmakuStyle.enabled 控制屏幕弹幕。ChatOptions 的 messages 和 superChats 分别控制普通聊天与付费留言，两者都关时等同于撤销监听。关闭屏幕弹幕只保留列表时，不建立排版句柄或安排绘制。
- 同一房间只有一个 ChatReader。两套过滤规则分别作用于正文，复用 Rust 普通词和正则匹配。注册新监听器前应在工作线程用 validPatterns 验证正则，无效规则不应覆盖用户原配置。列表每次更新都增加代号，替换或撤销后，旧代回调自动丢弃。
- 每次回调最多 64 行，最多 4 批在途，积压时按批丢弃并统计。普通聊天复用同批弹幕的正文，付费留言不占用滚动轨道。ChatLine.user 是发言人昵称，主播名来自进房结果的 room.anchor。sequence 在当前进程内递增，旋转更换视图后仍可作为列表键。receivedAtMs 取接收线程的单调时间。不要将原始聊天、昵称或完整批次写入日志。
- ChatLine.superChat 非空时，price 为元，startTime 和 endTime 是 Unix 秒，ChatLine.color 与 bottomColor 为 ARGB。每个订阅记住最近 256 个真实付费留言 ID，缺失 ID 时保留消息。投递时已过期的留言不展示。这里只消费即时推送，不额外请求历史快照。
- 页面适配器应限制历史条数和内存占用，切房清空。用户上滑阅读时只追加消息。已显示的付费留言按 endTime 单独安排到期移除，不用绘制帧驱动倒计时。页面销毁时撤销列表监听并调用 stop()。

手机调试包的本地 FLV 和 HLS 示例以每秒 5 条调用 `showDemo(5)`，注册列表后可同时查看普通聊天和[模拟付费留言](../apps/android/core-danmaku/src/debug/java/org/simplelive/danmaku/ReplayRows.kt)。序号从 0 开始，每 75 条另附一条标明「本地演示」的 30 元模拟留言，保留 10 秒，间隔约 15 秒。它没有支付行为，也不进入画布。可关闭屏幕弹幕检查聊天继续更新，隐藏面板检查停止投递。正式包不包含这个模拟列表源，真实直播始终读取 ChatReader。

## 验证记录

2026-12-20，以工作区基线 `e7644f6` 加本地改动验证。Windows x64，Rust 1.100.1。Android 14 模拟器 SimpleLiveTV 为 API 34、x86、1920 × 1080、320 dpi。Android 测试复用了本地同工作区生成的 Kotlin 绑定与 x86 调试库，跳过了 `generateBindings` 和 `assembleRustDebug` 的重复执行。上方复现命令会重新生成二者。

| 检查 | 结果 | 覆盖 |
| --- | --- | --- |
| Rust 弹幕库 | 32 项通过 | 同轨追尾、超宽滚动、固定位置、正则更新、时钟、暂停、轨迹插值、队列与回放 |
| Rust 绑定中的 overlay 测试 | 3 项通过 | 先过滤后测量、迟到与截断批次、增量轨迹、突发回放计数与恢复 |
| Kotlin 单元测试 | 3 项通过 | 调速与冻结、不同唤醒节奏、压力脚本各时间边界 |
| Android 仪器测试 | 3 项通过 | 硬件加速 View、Canvas 绘字与清屏、暂停恢复、隐藏再显示、重复停止、每秒 1,000 条输入、全屏蔽停绘、连续 100 次切换合成输入源、遥控器选择压力序列并更改字号 |

上述测试未测量真机功耗、持续帧率、低端盒子热稳定性或四站网络可用性。100 次合成输入切换仅检验弹幕取消与隔离。真实直播切台仍需同时检查播放器、音频和聊天订阅。性能采集应另外记录目标设备、亮度、温度、输入、预热时长和采样时长，避免在日志或截图中保存真实聊天内容。

### 独立聊天恢复专项

Windows 上的 simple_live_chat 与 simple_live_ffi 库测试分别通过 65 和 19 项，10 项联网或专项测试按默认配置跳过。测试用内存中的斗鱼宿主模拟 HTTP 503、恢复握手、单条弹幕、HTTP 429 和退避期间的取消，覆盖静默房间的状态切换和旧批量读取接口。Android JVM 测试共 7 项通过，包含 3 项新增的聊天状态测试。API 24、34 模拟器各通过 5 项仪器测试，新增两项以受控接收端验证缓冲不重连、暂停与开关释放资源、隐藏和退出撤销投递、拒绝后不再自动重试。

### 共享聊天列表专项

加入实时聊天与付费留言接口后，Windows 上 simple_live_danmaku 和 simple_live_ffi 分别通过 32、24 项单元测试。simple_live_chat、simple_live_danmaku 与 simple_live_ffi 三包的 release Clippy 全目标、全特性检查通过。新增用例覆盖聊天与画布的独立过滤、监听代号、缺失消息 ID 时保留消息、SC 去重、批次上限和队列隔离。API 24、34 模拟器各通过 6 项仪器测试，其中新增一项验证列表和画布独立开关、过期的监听代号与单订阅复用。

### 定时回放与叠加视频

2026-12-20，Windows 宿主机上同时运行编译及其他模拟器。API 34 x86 TV 调试版，约 60 Hz，种子 42、22 dp、速度 1 倍、区域 50%、缓存上限 96 KiB、彩色、不过滤、30 FPS 档、开启诊断。各组运行一次 12 秒压力序列，先空闲 2 秒，再输入 1,120 条，等待自然离场。下表耗时从回放开始计入空闲和离场，P95 括号内为样本数。原始脱敏汇总在本地 `target/android/round5-emulator-5582-app-tv.log` 和 `target/android/round6-emulator-5582-app-tv.log`。

| 调度 | 视频 | 总耗时 ms | 绘制间隔 P95 ms | 等待 P95 ms | 可见峰值 | 入场 / 限流 |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 修正前 | 无视频 | 21,425 | 34 (826) | 15 (25) | 24 | 25 / 1,095 |
| 修正前 | Media3 | 21,624 | 41 (720) | 57 (24) | 23 | 25 / 1,095 |
| 修正前 | MediaCodec | 21,425 | 34 (783) | 13 (26) | 25 | 26 / 1,094 |
| 修正后 | 无视频 | 21,431 | 35 (581) | 4 (25) | 24 | 25 / 1,095 |
| 修正后 | Media3 | 21,434 | 35 (581) | 7 (24) | 24 | 25 / 1,095 |
| 修正后 | MediaCodec | 21,610 | 35 (586) | 3 (23) | 22 | 24 / 1,096 |

六次均收到 1,120 条，缓存峰值 6 KiB，超时、超量、队列丢弃和结束后的帧回调均为 0。旧调度在无视频时约 19.4 秒的非空阶段内记录了 826 个绘制间隔，超出 30 FPS 档预期。按屏幕间隔提前请求回调并取整到毫秒，可能在 60 Hz 上赶上下一个刷新周期而过早重绘。改为核对实际帧时间后，无视频时记录 581 个间隔，约每秒 30 次。两组叠加视频的结果也接近目标。短测中批次和轨道分配受负载影响，尤其等待样本只有约 25 批，不能据此比较两个播放器的性能或功耗。

修正后，core-danmaku 通过 18 项 JVM 测试。其中虚拟帧时钟覆盖 60、90、120 Hz 屏幕与 20、30、60 FPS 档的九种组合，还检查了提早回调、长卡顿、调档和停绘。Debug Lint 为 0 错误、7 条警告，涉及依赖版本、固定横屏和界面文字本地化。对本轮 TV 和手机未签名 release APK 做静态检查，均未检出两种实验室 Activity 的类描述符、模拟置顶文案和 demo.flv、demo.m3u8 文件。作为对照，TV debug APK 含上述类、文案和样本。

API 24、34 两台 TV 模拟器各通过 8 项 core-danmaku 仪器测试，新增了定时回放自然离场和模拟聊天列表的独立开关、屏蔽与置顶时长检查。两台均通过 TV 专属的本地 FLV 后端切换、画布显示和停止撤销测试。加入 RustFLV 之前的三轮完整压力序列仅在 API 34 采集。设备测试中的模拟聊天用例检验数据投递和截止时间，手机页面的实际显示还取决于宿主布局。

### RustFLV 与等长输入对照

本轮使用 Android TV API 24 x86 模拟器、1280 × 720、213 dpi，Android 为调试构建，Rust 使用 release 优化。本地 `demo.flv` 的 SHA-256 为 `a11e8eceb50b7eafa60c594bfc4ebfdc1fe8f88c1aa4932560dd66a027c07296`。使用上方的两个可选参数，先验证三个视频后端与弹幕同屏，再运行四轮压力序列和四轮定速对照。宿主机还有其他构建和模拟器负载。各组仅采一次，不作设备间比较，也不据此更改默认后端或帧率。

压力序列每轮均收到 1,120 条，缓存峰值 6 KiB。四轮结束时在场条数与帧回调均为 0。所有 P95 括号内为样本数。入场受可用轨道限制，未能分配轨道的消息计入限流。

| 背景 | 含离场总耗时 ms | 绘制间隔 P95 ms | 等待 P95 ms | 可见峰值 | 入场 / 限流 |
| --- | ---: | ---: | ---: | ---: | ---: |
| 无视频 | 21,231 | 35 (575) | 3 (25) | 24 | 25 / 1,095 |
| Media3 | 21,619 | 38 (584) | 9 (23) | 22 | 24 / 1,096 |
| MediaCodec | 21,205 | 36 (574) | 6 (24) | 24 | 25 / 1,095 |
| RustFLV | 21,604 | 36 (586) | 10 (23) | 22 | 24 / 1,096 |

定速对照每轮均收到 240 条。全过滤组过滤 240 条，缓存峰值、在场项和帧回调均为 0。三组绘制试次均未触发过滤，缓存峰值均为 6 KiB。表中在场条数为窗口末读数，括号中的值为整个窗口的可见峰值。

| 试次 | 窗口 ms | 进程 CPU ms | 主线程 CPU ms | 绘制间隔 P95 ms | 等待 P95 ms | 在场（峰值） | 入场 / 限流 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| B4 全过滤 | 12,001 | 12,972 | 14 | — (0) | — (0) | 0 (0) | 0 / 0 |
| B5 30 FPS | 12,001 | 14,671 | 711 | 36 (359) | 14 (35) | 28 (29) | 35 / 205 |
| B7 60 FPS | 12,000 | 14,546 | 752 | 19 (717) | 4 (30) | 22 (24) | 30 / 210 |
| B7 20 FPS | 12,001 | 14,532 | 478 | 63 (237) | 9 (35) | 28 (29) | 35 / 205 |

这次 30 FPS 绘制组比全过滤组多用 1,699 毫秒进程 CPU 时间，其中主线程增加 697 毫秒。进程 CPU 时间累计多线程执行时间，可大于自然耗时。60 FPS 档的入场与在场数量均低于 30 FPS 档。样本量、批次分布和轨道分配差异使本轮数据不足以确定各档的稳态成本。没有测量真实聊天协议、独立 GPU 合成成本或功耗。

本次完整仪器用例耗时 140.963 秒，短测和八个采样窗口均通过。原始脱敏计数见本地 `target/android/v3-replay-emulator-5584.log`。本轮另有 18 项 core-danmaku JVM 测试通过。

## 跨界与播放开销

可选的 [Android TV 弹幕基准](../benchmarks/android/README.md) 使用独立仪器 APK 运行 F0～F3。F0 和 F1 对比 Rust 内部调用、固定往返及真实 UniFFI 逐条和批量传输。F2 分开记录数值缓冲区处理、队列等待和主线程读取。F3 在本地 FLV 实播时切换诊断和合成弹幕，退出后观察空闲状态。基准测试不会随应用发布。

同一 API 34 模拟器的 F3 后续记录保存在本地 `target/android-bench/playback-20261219T201207Z.json`。先关闭、开启、再关闭统计和每秒 20 条的合成输入，约 3 秒的三个窗口末可见项依次为 0、22、0，帧回调状态为无、有、无。退出后约 300 秒的独立空闲窗口内，进程 CPU 时间增量 7 毫秒，播放器回调增量 0，窗口末以 SimpleLive 命名的线程数为 0。未采集系统线程唤醒与整机功率。

## 列表回调期间开启屏幕弹幕

API 34 电视模拟器首轮运行 `independentListFiltersAndVisibilityShareOneSubscription` 时等待超时。当时屏幕弹幕收到 2 条、过滤 2 条、入场 0 条，列表丢弃 0 条。用例预期只过滤开启屏幕弹幕后收到的 1 条。原用例随后重试通过。日志没有记录读取消息、列表回调和切换画布的先后顺序，无法据此确定首次超时的原因。

[新增用例](../apps/android/core-danmaku/src/androidTest/java/org/simplelive/danmaku/OverlayDeviceTest.kt) `enablingOverlayDuringRowDeliveryDoesNotReplayHiddenMessages` 用合成消息固定一种能产生相同计数的执行顺序。开始时只开聊天列表。接收线程读到第一批后，在投递列表前等待，主线程开启屏幕弹幕并屏蔽普通消息，然后放行接收线程。第二批内容相同，第三批只有付费留言，用来确认前两批已经处理完。列表应依次收到 2、2、1 行，画布只计第二批的 1 条过滤，检查时在场 0 条，全程只建立 1 次订阅。

[OverlaySession](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/OverlaySession.kt) 在读到一批消息后、投递列表前保存当时的排版配置 `spec` 引用。提交、测宽和显示时核对该快照，配置已经切换就丢弃旧批次的画布任务。读取时画布关闭的消息仍可送往列表，稍后开启画布不会补画这些消息，也不会将它们计入新规则的过滤数。离线回放采用相同的快照检查。

以下日志均在本机 `target/android/`。API 24 的两轮修复前测试使用同一份测试 APK，修复后的两轮也使用同一份更新后的测试 APK，已核对各自的 `.sha256` 记录。

| 电视模拟器 | 测试范围 | 结果 | 日志 |
| --- | --- | --- | --- |
| API 34 首轮 | 原有 13 项 | 12 项通过，1 项超时 | `v21-original-emulator-5582-core-danmaku.log` |
| API 34 重试 | 原有 13 项 | 13 项通过 | `round26-emulator-5582-core-danmaku.log` |
| API 24 修复前 | 新增用例单独执行两次 | 两次均失败，过滤数预期 1、实际 2 | `v22-dan-base1.log`、`v22-dan-base2.log` |
| API 24 修复后首次 | 新增用例与原超时用例 | 2 项通过 | `v22-dan-new1.log` |
| API 24 修复后再次 | 完整弹幕仪器测试 | 14 项通过 | `v22-dan-new2.log` |
