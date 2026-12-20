# Android TV 本地切台与待机复测

[TvChannelStressTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvChannelStressTest.kt) 是可选的调试包仪器测试。它启动与 `--es demo channels` 相同的本地目录，向正在显示的 Activity 注入遥控器方向、确认和返回键事件。奇数频道取合成 FLV，偶数频道取合成 HLS。媒体生成方法和校验值见[播放器复测说明](android-player.md)。测试不需要账号，也不请求真实直播房间。

## 运行

在仓库根目录操作。准备 Android SDK、NDK、JDK、Python、含 libx264 和 AAC 编码器的 FFmpeg 及对应的 Rust target。以下为 Windows PowerShell 和单台 x86 TV 模拟器的例子。Gradle 的 `connectedDebugAndroidTest` 可能同时运行在多台连接的设备上。下列命令使用明确的设备序列号，避免给其他设备发送按键。

```powershell
& ./tools/prepare-windows.ps1
adb devices
$serial = 'emulator-5582'
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest
$apk = 'target/android/build/app-tv/outputs/apk'
adb -s $serial install -r "$apk/debug/app-tv-debug.apk"
adb -s $serial install -r "$apk/androidTest/debug/app-tv-debug-androidTest.apk"
$runner = 'com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner'
$case = 'org.simplelive.tv.TvChannelStressTest'
adb -s $serial shell am instrument -w -e class $case -e tvCycles 2 $runner
```

真机请相应更改序列号和 `-Pabis`。例如 ARM64 电视使用 `arm64-v8a`。调试 Activity 会清理当前调试应用任务栈，运行前请保留需要的界面状态。默认沿用当前的播放器和双击返回选项。可在独立测试环境加 `-e tvFlvBackend RustFLV` 指定后端，测试会临时写入播放器偏好，在 finally 中恢复原值。强制结束测试进程可能跳过恢复。指定时会核对实际 FLV 后端，HLS 始终要求 Media3。

| 参数 | 行为 |
| --- | --- |
| `tvCycles` | 省略时跳过。取值 1 至 100，每轮从同一目录卡片进入、切台并退出 |
| `tvFlvBackend` | 可选 `Media3`、`MediaCodec` 或 `RustFLV` |
| `tvStandby` | 默认 `false`。传 `true` 时每轮另测一次系统休眠和唤醒。建议至少两轮，以覆盖播放和主动暂停两种状态 |

在允许控制电源的独立测试设备上，确认已唤醒、可进入前台、没有需要输入凭据的锁屏，再显式开启待机测试。

```powershell
adb -s $serial shell am instrument -w -e class $case -e tvCycles 2 -e tvStandby true $runner
```

待机用例通过 Android 的 `input keyevent` 发送 `KEYCODE_SLEEP` 和 `KEYCODE_WAKEUP`。测试要求系统进入非交互状态、Activity 实际停止且播放器页面关闭常亮请求，然后在清理路径中发送唤醒键。没有修改锁屏、电源策略或系统设置。部分真机深度休眠时会暂停测试进程或断开调试连接，需要设备遥控器唤醒后再检查结果。未收到完整结果的轮次不能计为通过。

## 同一播放页连续切换频道

上面的 `tvCycles` 每轮都会回到目录。[TvContinuousSwitchTest](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/TvContinuousSwitchTest.kt) 只进房一次，在同一个观看页和播放器内连续切换。按前文构建并安装调试包与仪器包后，在 PowerShell 7 运行以下命令。每条日志对应一个后端。

```powershell
$case = 'org.simplelive.tv.TvContinuousSwitchTest'
$backend = 'Media3'
$log = "target/android/switch-$serial-$backend.log"
adb -s $serial shell am instrument -w -r -e class $case -e tvSwitches 100 -e tvFlvBackend $backend $runner > $log
if ($LASTEXITCODE) { throw "无法运行切台专项" }
python -B -X utf8 benchmarks/android/tv_switch.py $log --backend $backend --switches 100
if ($LASTEXITCODE) { throw "未完成指定后端的切台专项" }
```

可选 `Media3`、`MediaCodec` 或 `RustFLV`，每次切换 1 至 100 次。没有 `tvSwitches` 时跳过。TV 应用的 Debug、Release 及原有基准均不包含这组新素材。[生成脚本](../tools/android-switch-fixtures.py)只为 TV 仪器包生成三份 320×180 的 AVC/AAC FLV，分别有红、绿、蓝中心色块和 330、440、550 Hz 测试音。替换站点返回的房间、票据、压缩字节与弹幕源。读取到末尾时模拟仍在等待数据的直播，只有取消才能正常结束。测试使用独立内存库。

1. 从第 1 台开始，每五次改变按键方向。三台循环，从第 1 台向上回到第 3 台。按预期频道核对房间、会话编号、解码后端和首次尝试，不能用自动重试掩盖切换失败。
2. 等待首帧回调、声音和视频解码器开始输出、弹幕订阅成功。用 PixelCopy 读取视频 Surface 的 64×36 内存样本，核对中心标记，随后最多用 2.5 秒确认画面运动。等待期间的每次采样仍须属于目标频道，不落盘。
3. 新台首次取流时，检查旧台 Media3 播放线程已退出或旧台 AudioTrack 已释放。新台出画后核对旧台解码器、读取线程、票据、读取器取消与关闭、弹幕订阅关闭。最后退出时核对最后一个频道和控制线程。
4. [日志校验器](../benchmarks/android/tv_switch.py)先检查仪器回报完整且真实执行一次，再检查初始、每十次和末次进度。100 次切换须有 101 个会话、101 份已归还票据和至少 202 个已释放解码器。

首次尝试使用固定 180 毫秒的两帧判定，Media3 在起播时可能仍停留在首帧。改为限时观察后，短文件还曾在切台前被完整预读，无法检验取消。测试现在保留最后一次读取并明确检查取消。上述观测可以识别取流时旧音频输出仍存在和采样画面错台，未对扬声器进行实际录音，也不能排除两次采样之间的瞬时旧帧、驱动持有的资源或真实站点行为差异。

### 2026-12-20 连续切台结果

Windows 上的四架构 TV 调试包，SHA-256 为 `b479a5d797e7ce90e3e17ec3ace776329188dde9e1125a21d246c6e262e199b3`。三组均通过日志校验，每组含 11 个检查点。现场另有并行工作，表中的秒数仅用于核对本机日志。使用之后的通用调试包 `77809d33a398…` 在 API 34 x86 上对每个后端另做短回归。每组同页切台 10 次，归还 11 份票据，释放 22 个解码器并通过日志校验。Media3、RustFLV 和 MediaCodec 分别用时 21.509、21.377 和 20.885 秒。下表保留原包的百次记录。

| 模拟器 | 后端 | 同页切换 | 归还票据 | 释放音视频解码器 | 用时，秒 |
| --- | --- | ---: | ---: | ---: | ---: |
| API 34 x86 | Media3 | 100 | 101 | 202 | 149.507 |
| API 24 x86 | MediaCodec | 100 | 101 | 202 | 77.079 |
| API 24 x86 | RustFLV | 100 | 101 | 202 | 86.605 |

本机保留 `target/android/v11-final-emulator-5582-Media3-100.log`、`v11-final-emulator-5584-MediaCodec-100.log` 和 `v11-final-emulator-5584-RustFLV-100.log`，同名 JSON 只保存汇总。两台模拟器还各完成了 99 条合成关注的跨页检查。真实站点逐档切换与长期播放仍要分开验证。

## 每轮判定

1. 从本地目录进入播放页，核对首个频道。连续注入同一方向的三个按下事件，先检查预选频道，再松键。松键后应只增加一次会话编号。
2. 目标频道出画后再切一台。只等中间频道发布诊断，随即反方向连发三次。最终频道按 32 个本地频道循环计算，不能使用播放器当前标题反推期望值。相邻轮次方向相反，覆盖首尾循环。每轮共四次媒体会话，其中一次中间频道允许在首帧前被替换。
3. 对初始、第一次切换和最终频道，检查实际播放器诊断中的会话、尝试、封装与首帧回调，再打开控制条核对完整频道标题。PixelCopy 对视频 Surface 取两张 64×36 的内存采样，确认画面有多种颜色且随时间变化。采样不写入文件。
4. 开启待机时，奇数轮在播放状态休眠，唤醒后同一会话必须以新的尝试编号恢复视频。偶数轮先用遥控器主动暂停，唤醒后须保持暂停且未重开媒体，再通过“继续”恢复画面。
5. 退出后焦点回到原目录卡片。测试监听诊断文本的每次更新，检查会话错位、旧尝试倒退、封装不符和退出后的迟到更新。最后一轮再保留超过一个诊断刷新周期的观察窗口。

每个完成的轮次输出一行 `TVSTRESS`，记录最终频道、会话编号及是否启用待机。应核对输出轮数和仪器测试结果，不能把未传入参数导致的跳过当作通过。推荐先跑两轮，按需要增加至 25 轮以覆盖 100 次媒体会话。此项观察可见的播放状态和画面，不能证明所有内部回调都已销毁。资源归还另见 [F06 长测](android-player.md#f06-百次会话资源回收)。

## 模拟器实测

2026-12-20，Windows 主机，Android TV x86 模拟器，调试包，使用内置的 640×360 合成媒体。表内时间为每次仪器测试运行总时长，含按键、出画采样和退出后的观察等待。

| 系统 | 轮次 | 系统待机 | 结果 | 总时长 |
| --- | ---: | --- | --- | ---: |
| API 24 | 2 | 关闭 | 2 轮通过 | 9.304 秒 |
| API 24 | 2 | 开启 | 播放中和主动暂停各 1 轮通过 | 11.685 秒 |
| API 24 | 10 | 关闭 | 10 轮通过 | 30.647 秒 |
| API 24 | 25 | 关闭 | 25 轮通过，共 100 次会话 | 73.613 秒 |
| API 24 | 25 | 关闭 | 指定 RustFLV，交替切换 Media3 HLS，另 100 次会话通过 | 75.695 秒 |
| API 34 | 2 | 开启 | 播放中和主动暂停各 1 轮通过 | 24.834 秒 |
| API 34 | 2 | 开启 | 指定 RustFLV，交替切换 Media3 HLS，播放中和主动暂停各 1 轮通过 | 19.672 秒 |

固定连按期间的候选列表、调整网络重试后，使用 SHA-256 以 `4b1c888cd256` 开头的通用调试包再次指定 RustFLV。API 24 的 25 轮共 100 次会话检查全部通过，用时 73.829 秒。两轮待机在 API 24 和 34 上分别用时 11.479 和 18.380 秒，两种状态的唤醒结果与预期一致。

调整长按切台过程中打开浮层的行为后，使用通用调试包 `d9a0e3e73c37…` 复测。API 24 指定 RustFLV 的 25 轮用时 74.427 秒。另在 API 24 和 34 各跑两轮待机，分别用时 11.905 和 24.295 秒。逐行核对全部 29 轮的轮次、最终频道、会话编号及待机标记，均符合预期。这组检查与其他构建和设备测试有重叠，耗时仅用于复核日志。

加入跨页关注扫描和播放器交接等待后，用通用调试包 `b479a5d797e7…` 及 RustFLV 再跑两轮待机。API 24 用时 11.745 秒，API 34 用时 20.276 秒。两台均在播放时唤醒恢复出画，在主动暂停后唤醒保持暂停。四轮的频道、会话编号和待机标记均已核对。调整唤醒时的频道重新核验和预览错误状态后，使用通用调试包 `e539513e7c22…` 在两台模拟器上再次各跑两轮，仍符合预期。API 24 共 12.587 秒，API 34 共 36.886 秒，包含整轮进房、切台和返回目录的时间。加入首帧排队调整和目录焦点恢复后，用通用调试包 `77809d33a398…` 再跑两轮，API 24 共 12.066 秒，API 34 共 22.995 秒。两台均在播放态唤醒后继续出画，主动暂停后唤醒仍保持暂停。核对了每轮的最终频道、会话号和待机标记。

从第 1 个频道卡片进入，奇数轮最终频道为 2，偶数轮为 32，每轮最后的会话编号均为 4。25 轮长测核对了 100 次会话切换或创建，其中每轮 3 个频道要求看到运动画面，另一个中间频道只等待会话建立。待机测试单独运行，验证了唤醒后恢复播放与保留主动暂停。尚未在实体电视、蓝牙遥控器或会断开 ADB 的深度休眠环境中复现。

### 当前通用包复测

2026-12-20 使用通用包 `bb4d77ebddd9…` 和仪器包 `d050e24c5ddd…`，选择 RustFLV。API 24 和 34 各完成两轮系统待机，整组分别用时 11.426 和 32.625 秒。逐轮核对最终频道为 2、32，会话号均为 4，待机标记均为真。两台均在第一轮唤醒后恢复画面，第二轮唤醒后保留主动暂停，退出时焦点回到原卡片。记录在本机 `target/android/v18-emulator-*-RustFLV-2-true.log`。两次运行的宿主负载不同，耗时仅用于复核。

同一通用包在 API 34 另做三组单页连续切台。三组均通过 `tv_switch.py` 的 11 个进度点、会话顺序和归还计数检查。测试期间宿主还运行过原生库编译、Gradle 及媒体回放，耗时不能代表独立运行时的后端差异。

| 后端 | 切换次数 | 会话数 | 归还票据 | 释放解码器 | 整组秒数 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Media3 | 100 | 101 | 101 | 202 | 232.259 |
| RustFLV | 100 | 101 | 101 | 202 | 217.248 |
| MediaCodec | 100 | 101 | 101 | 202 | 302.778 |

本机日志和校验摘要在 `target/android/v18-current-emulator-5582-*-100.log` 和同名 JSON。后续版本调整了重定向被拒绝时的恢复策略和 Rust 解封装的错误报告。这三组记录对应调整前的版本。
