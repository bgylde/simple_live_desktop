# Android 播放器音频焦点复测

[AudioFocusDeviceTest](../apps/android/core-player/src/androidTest/java/org/simplelive/player/AudioFocusDeviceTest.kt) 使用调试测试包内的 `demo.flv` 和真实 Surface。测试不需要账号或网络。建议使用已唤醒、没有其他媒体应用运行的独立模拟器或设备。系统焦点竞争可能中断其他应用正在播放的声音。测试不更改系统音量、设备路由、蓝牙或其他设置。

## API 34 TV 焦点恢复回归

在 API 34 TV 模拟器的整组回归中，`mayDuckAlsoPausesVideoAndAudio` 和 `transientLossAndGainRebuildOutput` 都在当时的 `roundTrip:177` 失败。两项都已确认暂失焦点时挂起、恢复时同会话只增加一次尝试，并通过首帧回调和 PixelCopy 检查。失败的是最后的监听器身份检查，恢复后存在一个不同的监听器。原日志没有记录这两次恢复是否等过旧输出退出，无法确认两次失败的具体原因。

单独复现了一条能导致监听器更换的路径。[Media3Output](../apps/android/core-player/src/main/java/org/simplelive/player/Media3Output.kt) 释放播放器后，内部播放线程可能仍在退出。此时若收到 `AUDIOFOCUS_GAIN`，旧实现会在等待线程结束前放弃刚归还的焦点，放行后再申请，期间无法通过原监听器收到新的失焦通知。

[LivePlayer](../apps/android/core-player/src/main/java/org/simplelive/player/LivePlayer.kt) 等待旧输出退出时，仅当本次恢复由暂时失焦后的有效获焦通知触发，才保留原监听器。等待期间不打开输入、不启动解码、不增加尝试次数。新会话仍须等旧输出退出后再申请焦点。手动暂停、停止或等待超时仍会放弃焦点，退出等待上限保持 3 秒。

| 本地记录（`target/android/`） | API 34 TV 实测 |
| --- | --- |
| `round24-emulator-5582-core-player.log` | 原六项焦点测试中上述两项失败，其余四项通过。 |
| `v20-baseFocus.log` | 修复前用播放器测试包 `0f50205e20fb…` 执行新增两项，均在 `regainWhileWaiting` 的等待状态检查中失败。原监听器应保留，实际为 `null`。共 6.602 秒。 |
| `v20-newFocus.log` | 修复后用重编的播放器测试包 `a593d3516834…` 和默认 `MEDIA3`，全部 8 项通过，共 69.315 秒。原两项仍检查监听器身份。四项通过系统请求竞争焦点，另四项直接注入回调。 |

以上耗时为各自所选测试的总时间。修复前后运行的用例数不同。这轮结果仅覆盖该模拟器和后端，未验证其他应用抢占、实际通话或厂商音频策略。

## 早期六项基线

2026-12-20，在 API 24 x86 TV 模拟器和 API 35 x86_64 手机模拟器分别选择 `RUST_FLV`，各通过六项。前四项使用真正的第二次焦点请求，后两项注入回调。没有更改设备音量。TV 这一轮连同 4K 矩阵及故障用例共九项，合计 39.387 秒。手机单独运行焦点测试耗时 20.704 秒。

常规套件默认使用 `MEDIA3`。API 24 和 API 34 TV 模拟器曾各通过原六项，系统请求模式下均收到预期通知。

## 运行

在仓库根目录使用 PowerShell，按设备选择序列号和 ABI。以下命令为 x86 Android TV 模拟器安装测试 APK。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :core-player:assembleDebugAndroidTest
$serial = 'emulator-5584'
$apk = 'target/android/build/core-player/outputs/apk/androidTest/debug/core-player-debug-androidTest.apk'
$runner = 'org.simplelive.player.test/androidx.test.runner.AndroidJUnitRunner'
$case = 'org.simplelive.player.AudioFocusDeviceTest'
adb -s $serial install -r $apk
adb -s $serial shell am instrument -w -e class $case $runner
```

`focusBackend` 可选 `MEDIA3`（默认）、`MEDIA_CODEC` 或 `RUST_FLV`。默认 `focusMode=system`，通过同一测试进程的第二个独立监听器向 AudioManager 请求焦点，使用结束时释放该请求。API 26 及以上使用 AudioFocusRequest，API 24、25 使用旧版接口。进程内竞争不能覆盖不同应用、来电及厂商的后台策略。

```powershell
adb -s $serial shell am instrument -w -e class $case -e focusBackend RUST_FLV $runner
# 仅诊断播放器收到通知后的反应
adb -s $serial shell am instrument -w -e class $case -e focusMode callback $runner
# 单独复测等待旧输出退出的两项，先按实际设备设置 $serial
$waiting = "${case}#regainedFocusSurvivesAnotherInterruptionWhileOutputRetires,${case}#pauseAndReleaseTimeoutAbandonRegainedFocus"
adb -s $serial shell am instrument -w -e class $waiting $runner
```

设备拒绝授予第二个请求或没有交付回调时，系统模式将报告失败。显式使用 `callback` 可将下表前四项改为直接调用当前焦点监听器，帮助区分系统通知和播放器处理。两种运行结果应分开记录。

## 判据

| 场景 | 触发与检查 |
| --- | --- |
| 暂时失去焦点 | 第二个请求取得 `AUDIOFOCUS_GAIN_TRANSIENT` 后，播放器进入等待音频焦点的挂起状态。原监听器保留，输入和解码输出均释放。归还焦点后在原会话中增加一次尝试并重新出画。 |
| 可降低音量的打断 | 第二个请求取得 `AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK`。按播放器暂停策略检查音频和画面同时挂起，归还后恢复。 |
| 用户暂停优先 | 在暂时失去焦点时主动暂停，确认已放弃原焦点。归还焦点后保持暂停，只有调用继续才允许重开媒体。 |
| 永久失去焦点 | 第二个请求取得 `AUDIOFOCUS_GAIN`，播放器进入暂停并注销原监听器。释放第二个请求后仍须主动继续。 |
| 耳机拔出通知 | 直接调用当前接收器。无关 Intent 不改变播放，`ACTION_AUDIO_BECOMING_NOISY` 触发暂停并放弃焦点。没有发送系统广播或实际拔出设备。 |
| 过期回调 | 停止后开启新会话，向旧监听器注入短暂和永久失焦，检查新会话不受影响。再让新会话暂时失焦，旧监听器的获焦不能恢复播放。只有新监听器获焦才能重建输出。 |
| 等待旧输出时再次失焦 | 归还焦点后保持 `PREPARING` 和原监听器。再次暂失焦点应撤销等待并挂起。再次归还焦点并放行后，同一监听器、同一会话只增加一次播放尝试并重新出画。 |
| 等待旧输出时暂停或超时 | 手动暂停后释放焦点，旧获焦回调无效。主动恢复后再进入等待，模拟退出超时，检查 `OUTPUT_BUSY`、焦点已释放、恢复计数未变，迟到的获焦回调不能重新开播。 |

每次起播与恢复都核对后端、实际首帧回调与 PixelCopy 画面。用户暂停优先、永久失焦和耳机拔出用例还观察至少 750 毫秒，确认没有自动恢复。状态检查在播放器控制线程上按顺序执行，避免把尚未处理的通知当成已忽略。

新增两项先让真实输出挂起，再通过反射取得当前播放器的退出记录，登记一个由闩锁控制的测试线程。超时分支把该线程的退出起点设在 3001 毫秒前，由播放器下一次检查处理。测试结束时放行并等待线程退出。该方法验证等待期间的行为，不需要让真实解码器卡住。表中后四项始终注入回调，不能据此推断系统广播投递或硬件插拔已通过。

原六项成功时各输出一行 `SLFOCUS`。新增两项没有该行，整组应核对 JUnit 的 `OK (8 tests)`。单独运行新增两项应看到 `OK (2 tests)`。两份 v20 记录的 `INSTRUMENTATION_CODE` 都为 `-1`，仅检查该值无法判断测试是否成功。
