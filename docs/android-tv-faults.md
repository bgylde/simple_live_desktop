# Android TV 本地断流与画面重建

调试包中打开“设置”里的“本地测试 · FLV”或“本地测试 · HLS”。等待出画，按遥控器确认键打开控制栏，在“设置”右侧选择“故障测试”。合成频道列表里的播放页也有此入口。返回键取消时焦点回到原按钮。

| 操作 | 预期结果 |
| --- | --- |
| 断流一次并重连 | 关闭本次输入和输出，显示“正在重连”。按现有退避和重试预算重新打开同一个本地样本。会话编号不变，尝试编号增加。 |
| 断流，等待手动恢复 | 释放输入、输出及音频焦点，取消常亮，等待用户恢复。经过后台、前台或替换 Surface 仍保持断流。 |
| 恢复输入 | 仅在等待手动恢复时显示。解除本次样本的断流状态。已主动暂停时保持暂停，选择“继续”后才重开播放。 |
| 重建 Surface | 移除原 SurfaceView，在弹幕层下创建新的 SurfaceView 并重新绑定。播放中应重新出画。暂停或等待恢复时只替换画面载体。 |

自动断流在播放器的控制线程触发网络故障处理，关闭原本地媒体管道。手动模式的等待状态随本地输入结束而丢弃，切台不会带到下一台。重复自动断流可能耗尽重试预算，届时可用“重试”重新打开本地样本。自动恢复和手动恢复均重开本地直播样本，不能保证续播到原时间点。

这项操作模拟应用关闭输入后重连的处理过程。它不切换系统网络，不注入路由故障，也不请求站点。真实房间、纯弹幕回放和 Release 播放页没有该操作。播放器还会检查调用应用是否可调试、当前输入是否为本地样本，以及会话和尝试编号是否匹配。读取层异常、有限输入 EOF 和系统无默认网络的独立检查见[播放诊断与连续回放](android-playback-metrics.md)。

## 设备复测

在仓库根目录使用 PowerShell。示例为 x86 TV 模拟器，按设备更换 ABI 和序列号。应用测试使用调试任务栈，运行前请保存需要保留的页面状态。

```powershell
& ./tools/prepare-windows.ps1
$serial = 'emulator-5584'
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest :core-player:assembleDebugAndroidTest
$apk = 'target/android/build/app-tv/outputs/apk'
adb -s $serial install -r "$apk/debug/app-tv-debug.apk"
adb -s $serial install -r "$apk/androidTest/debug/app-tv-debug-androidTest.apk"
adb -s $serial install -r target/android/build/core-player/outputs/apk/androidTest/debug/core-player-debug-androidTest.apk
adb -s $serial shell am instrument -w -e class org.simplelive.tv.TvDemoFaultTest com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner
adb -s $serial shell am instrument -w -e class org.simplelive.player.DemoIsolationTest org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner
```

[TvDemoFaultTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvDemoFaultTest.kt) 通过方向键和确认键选择真实菜单，分别检查以下四项。

1. FLV 断流重连与画面重建。
2. HLS 断流重连与画面重建。
3. 手动断流跨越播放页的后台与前台通知，恢复后再次断流，主动暂停时替换 Surface 并恢复输入。
4. 本地频道切换丢弃旧的断流状态，旧会话操作不影响新频道。

前两项检查“正在重连”确实出现、旧 Surface 已失效、新 Surface 有效、同一会话每次只增加一次尝试，并用 PixelCopy 读取合成视频画面。测试会补发旧 Surface 回调、旧解码器的缓冲和结束事件以及过期指令，再核对新画面仍在提交。后台用例直接调用页面生命周期处理，不执行系统休眠。系统待机另见[遥控器切台与待机复测](android-tv-stress.md)。

[DemoIsolationTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/DemoIsolationTest.kt) 用相同的合成 FLV 经房间票据类型输入。即使会话与尝试编号均匹配，自动断流、手动断流及恢复指令也不能中断播放、重新读取或切换尝试。测试不使用真实直播房间。

2026-12-20 在 API 24 和 34 的 x86 电视模拟器上各通过四项画面测试和一项票据隔离测试。两次自动恢复都核对了画面和后续帧提交。调试样本默认开启诊断，进度发布约每秒一次。初版测试固定等待 1.1 秒，繁忙时可能读到相同快照。现按实际提交计数增长判断进度，等待期间持续核对原会话和新尝试编号。另在 API 34 的 ARM32 转译下通过四项画面测试。

## API 34 首次出画异常

2026-12-20，一轮整组测试中，4 项画面测试和 8 项同房切换测试均在首次出画阶段失败。屏幕诊断已识别 AVC、AAC 与关键帧，仍未提交视频帧。系统媒体资源管理器曾列出同一应用进程的 14 组视频和音频解码器。独立的播放器测试进程完成了全部 34 项常规检查。复跑时首次单测和弹幕仪器测试在同一台设备上交叠，两边各有一个前台相关断言失败。之后串行执行，相同 APK 的单项和组合检查均通过。上述证据还不能确定最初没有出画的原因。

现在 Media3 即使在收集丢帧计数或解绑监听时抛出异常，也会在 `finally` 里调用释放。故障与房间切换测试退出时，仪器线程最多等 5 秒核对播放控制线程结束。超时记录仅含状态、尝试编号、解码器是否就绪、首帧时刻、提交数和故障分类。应用主线程不等待播放器退出。

使用 SHA-256 以 `4b1c888cd256` 开头的通用调试包复测，API 34 TV 应用 49 项常规检查全部通过。自旧数据迁移检查至最后一项 WebDAV 检查，每隔约 2 秒从 `dumpsys media.resource_manager` 的当前资源列表和应用进程线程列表取一次计数。共 42 次，AVC 视频解码器、AAC 解码器、播放控制线程和 Media3 播放线程的采样峰值各为 1，退出后的最后三次均为 0。采样会遗漏短时重叠，不能排除偶发故障。原始回归结果留在本机 `target/android/round13-emulator-5582-app-tv.log`、`round14-emulator-5582-app-tv.log` 及 `v9-usage-34.tsv`。本轮增加了[首帧输出超时分类](android-player.md#数据通路)。使用 SHA-256 以 `d9a0e3e73c37` 开头的包，两台电视各通过 58 项 TV 和 35 项播放器常规检查。保留原失败记录，模拟器未稳定复现首帧挂起。

## 断流恢复后等待控制栏超时

API 34 x86 模拟器的一轮整组回归中，手动恢复输入后再次按确认，测试在 15 秒内没有等到控制栏按钮取得焦点。超时时为同一会话的第 2 次播放尝试，Media3 正在播放，首帧 722 毫秒，已提交 314 帧，未报告播放故障。原包 `7214f1cf3349…` 单独复跑三次均通过。复测期间未改动播放器或遥控器代码。

后续通用包 `77809d33a398…` 的首轮整组检查中，另一个用例在初次出画后按确认，未等到「暂停」获得焦点。测试现在先检查窗口及观看页已取得焦点，再发确认键，失败消息会保留发键用时。长按阈值和应用的按键处理逻辑保持不变。另一次整组运行在确认键发送耗时 103 毫秒时仍然超时。本机 `target/android/` 中保留三次记录，分别为 `round18-emulator-5582-app-tv.log`、`round19-emulator-5582-app-tv.log` 和 `round19c-emulator-5582-app-tv.log`。测试后来还会在首次确认失败时记录窗口收到的按键动作、持续时间、处理结果、触摸模式与焦点类型。应用侧没有因此调整按键行为。

在更新测试后，API 34 同一包连续运行两条遥控路径三轮，均通过。三轮分别用时 28.247、25.722、23.592 秒，每轮都包含首次确认、暂停和继续、断流等待、后台恢复及重建输出。日志在本机 `target/android/v14-controls-{1,2,3}-emulator-5582.log`。将屏蔽词编辑与遥控播放按原顺序单独执行后，又独立运行了全部 10 项 `TvFlowTest`，均通过。增加窗口事件诊断后的整组 76 项常规 TV 应用测试也通过，仍未确定前几次超时的原因。

### 迟到的短按误切换弹幕

2026-12-20，API 34 的 ARM32 转译抽测中，通用包 `bf8078e54dd0…` 打开本地 FLV 后，在选择“断流一次并重连”前超时。播放器仍在第 1 次尝试，已提交 351 帧，首帧回调 1,355 毫秒，未报告故障。首轮 TV 应用实际执行 51 项，50 项通过，1 项失败，另跳过 3 项。桥接 15 项通过、2 项跳过。保留原始 `target/android/v15-arm32-tv.log` 与 `v15-arm32-initial.json`。为故障测试补充发键前的焦点检查和窗口事件诊断后，原应用包单独复测上述路径与遥控暂停恢复均通过。首轮没有按键事件记录，仍不能确认其超时原因。

另一个问题可用[按键回归](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvChannelSnapshotTest.kt)稳定复现。主线程接到按下事件时，该事件的原始时间比系统长按阈值还早 50 毫秒。下一轮消息循环才投递松键，事件时间与按下仅相差 30 毫秒。旧版按原始时间扣除等待，计时立即到期，抢在松键前切换了弹幕。两次旧包测试都在“迟到的短按切换了弹幕”断言失败。

[观看页](../apps/android/app-tv/src/main/java/org/simplelive/tv/WatchScreen.kt)从接到首次按下时开始兜底计时。系统的长按标志和松键事件自身的时长仍参与判断，按键取消、失焦与退到后台仍清除计时。API 34 使用同一份测试 APK 对照旧应用包和新包 `148489193ff6…`，新包通过了全部 7 项按键与切台检查。结果见本机 `target/android/v16-late-before-emulator-5582.log` 和 `v16-late-after-emulator-5582.log`。

```powershell
$case = 'org.simplelive.tv.TvChannelSnapshotTest'
$runner = 'com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner'
adb -s $device shell am instrument -w -r -e class $case $runner
```

真实遥控输入的测试仍只发送一次确认键。合成频道测试的 `SLTVKEY` 行仅记录按键动作、重复次数、事件持续与等待时间、消费结果、窗口与触摸模式、控制栏可见性、焦点控件类型。未收集控件文字或用户输入。

修复后重新安装通用包，API 24、API 34 两台 x86 电视各通过 85 项电视应用测试，其中各 11 次带窗口诊断的操作全部打开控制栏并聚焦按钮。两台机器记录到的最长发送耗时分别为 133 和 931 毫秒。ARM32 转译重新执行同一组用例，电视应用 52 项、桥接 15 项都通过。ARM64 平板转译的电视应用 60 项也都通过。两组转译环境各记录 10 和 11 次操作，控制栏均已打开，最长发送耗时分别为 828 和 267 毫秒。发送耗时包含仪器和系统调度，不能当作物理按键时长或遥控延迟。仍需低端电视与真实遥控器验证。

## API 34 等待旧输出退出超时

2026-12-20，四架构调试包 `2c26122054f0…`。电视应用首次整组实际执行 89 项，75 项通过，14 项失败，另跳过 7 项。4 项本地断流和 8 项同房切换均停在会话 1、尝试 0、`FAILED`，没有当前后端、解码器、关键帧、提交或最近故障。另外两项分别未等到播放窗口就绪、未看到长按选台提示，缺少相同的状态记录，不能认定原因相同。同一模拟器上独立进程运行的桥接 15 项、播放器 36 项和弹幕 13 项均通过。原始结果在本机 `target/android/round22-emulator-5582-*.log` 和 `target/android/v17-initial-34.json`。

[LivePlayer](../apps/android/core-player/src/main/java/org/simplelive/player/LivePlayer.kt) 在首次开流前检查已请求退出的控制线程及 Media3 播放线程。原线程超过 3 秒仍然存活时报告 `OUTPUT_BUSY`，不会申请音频焦点或调用 `plan.begin()`。本地视频样本的尝试 0 失败符合这一路径。首次出画后遇到断流、重试次数耗尽或缺少硬解时，尝试序号应至少为 1。

同一隔离测试进程的两次 Java 调试采样相隔约 7 秒，均在 Media3 的 `ExoPlayer:Playback` 线程看到 `MediaCodecVideoRenderer.onInputFormatChanged` 经 `MediaCodec.createByCodecName` 调用 `MediaCodec.native_setup`，加载线程在等待。后续线程计数仍能看到同一播放线程。采样只查看测试线程和调用位置，没有读取媒体、应用变量或凭据。尚不能确定是哪一次页面退出、编解码组件或宿主负载触发了阻塞。不能从这一结果推断所有设备都会出现同样的问题。没有延长 3 秒等待、跳过退出检查或改动系统解码器。

保持安装包、测试包和模拟器不变，重新启动仪器进程，电视应用整组 89 项通过、7 项跳过，用时 349.889 秒。测试包 SHA-256 前缀为 `195cdf8a6b38`。复测期间用 `adb shell ps -AT` 对该进程的控制、播放、加载和解码线程做了 136 次采样，覆盖 71 个测试序号。43 次采样看到 Media3 播放线程，同时最多一条。最后一次采样四类线程计数均为 0。采样间隔最长约 8.81 秒，可能遗漏短时间内的阻塞或重叠。这次没有复现首轮问题，仍需长时间测试。复测日志与计数分别为本机 `target/android/round22b-emulator-5582-app-tv.log` 和 `target/android/v17-retiring-34.tsv`。

另用 [PlayerReleaseTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/PlayerReleaseTest.kt) 的 `stalledOutputBlocksAttemptZeroUntilExplicitRetry` 单独验证等待超时的处理。离线测试用一个可控的旧线程和模拟已过期的时间，分别检查停止、再次播放、手动重试和手动暂停。放行后切到后台再返回，仍应保持暂停。此时显式重试才会打开一个输入，尝试号从 0 变为 1，最后从 Surface 检查合成图案。该用例在 API 24 和 34 上都通过。它验证了应用等待和放行逻辑，无法模拟驱动内部阻塞。

2026-12-20 使用通用包 `bb4d77ebddd9…` 和电视测试包 `d050e24c5ddd…` 做后续回归。API 34 的电视应用通过 90 项、按条件跳过 7 项，耗时 293.042 秒。API 24 也通过 90 项、跳过 7 项。两台另行运行的播放器测试均通过 38 项、跳过 17 项，包含上述等待超时和[听直播后的首帧检查](android-player.md#听直播后恢复画面的首帧检查)。两组均未重现最初的连续失败。复核时使用 `target/android/round23-emulator-*-app-tv.log` 和同轮的 `core-player` 日志。

## 按下与松开都延迟送达

2026-12-20，API 34 x86 电视模拟器，通用包 `c47a25da2d06…`。整组实际执行 157 项，有 154 项通过、3 项失败，另有 26 项按条件跳过。其中两项为[恢复播放时的焦点检查](android-audio-focus.md)，另一项为 `flvInterruptionAndReplacement`。同一包在 API 24 上通过全部 157 项常规检查。

FLV 断流后 Media3 已经在第 2 次尝试恢复播放，准备替换 Surface 时，测试发出的确认键未打开控制栏。发键耗时 2,231 毫秒。窗口记录按下与松开均已处理、未取消，事件的按住时长为 0，投递分别等待了 851 和 1,314 毫秒，处理后焦点仍在观看页。现场没有记录长按计时器是否触发，无法确定这次失败的原因。日志见 `target/android/round24-emulator-5582-app-tv.log`。

另在 [TvChannelSnapshotTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvChannelSnapshotTest.kt) 复现了[前一次修正](#迟到的短按误切换弹幕)没覆盖的情况。首次按下已晚到一个系统长按周期再加 50 毫秒，按键实际只持续 30 毫秒，松开事件又在按下送达一个长按周期再加 80 毫秒后才投递。原来从接收按下开始的计时器仍会抢在松键前开关弹幕。使用相同测试包 `9cae738692d6…`，旧应用两次都在松开前的弹幕状态检查失败。

[观看页](../apps/android/app-tv/src/main/java/org/simplelive/tv/WatchScreen.kt) 现在对已经积压至少一个长按周期的首次按下不启动计时器。系统报告长按时立即处理，否则在松开时按事件时间差判定。此类迟到按键在没有系统长按标志的遥控器上要等松开才生效。正常到达的按下仍有计时器，不依赖重复事件。取消、失焦与离开页面仍会清掉待处理动作。

新版 `b79eb78b28fd…` 在相同测试包上通过全部 5 项确认键检查，单独重跑按下和松开都延迟的短按用例也通过。FLV 和 HLS 断流恢复及 Surface 替换各通过 1 项。对照日志在本机 `target/android/`，前缀为 `v20-base1-`、`v20-base2-`、`v20-after1-`、`v20-after2-` 和 `v20-post-local-`。

## API 24 刷新时未定位加载按钮

2026-12-20，四架构通用包 `b79eb78b28fd…` 的电视应用首轮 91 项通过、1 项失败，另有 7 项跳过。其余模块 69 项通过、19 项跳过。[目录测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/DirectoryDeviceTest.kt) 在推荐页按「刷新」后没有等到「重新加载」取得焦点。当时窗口有焦点，未弹出菜单，卡片未聚焦，尚未向右移动或投递模拟网络错误。原记录不足以确定按键是否送达、请求是否发出或加载按钮是否已布局。

保留原应用和同一测试包，整组复测耗时 120.607 秒，92 项通过、7 项跳过。首轮和复测分别保存在本机 `target/android/v20-original-emulator-5584-app-tv.log` 与 `round25-emulator-5584-app-tv.log`。后续测试会在注入真实确认键前核对布局、窗口和按钮焦点，随后核对唯一请求及加载区的两个按钮，失败时报告按键分发和请求状态。未延长原超时，也没有用重发按键替代首键检查。

## ARM32 转译下的手选线路提示

2026-12-20，API 34 电视模拟器以 ARM32 转译运行通用包 `b79eb78b28fd…`。电视应用 57 项通过、1 项失败，另有 3 项跳过。桥接 15 项通过、2 项跳过。手选线路检查中，播放器已在原会话第 5 次尝试恢复，最近故障已清空，首帧回调为 1,407 毫秒。测试没有等到控制栏显示所选线路并取消「自动换线」标记。此前的选线下标及故障字段检查已通过。

同一应用与测试包单独复测该项通过，用时 42.934 秒。首轮和复测见本机 `target/android/v20-arm32-tv.log` 与 `v20-manual-repeat-tv.log`。原有记录无法判断是确认键未生效、控制栏未打开，还是文案本身未更新。[后续检查](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvRoomSwitchTest.kt) 等待观看页取得焦点后，记录一次真实确认键的分发，先检查控制栏可见，再核对手选线路或降档提示。
