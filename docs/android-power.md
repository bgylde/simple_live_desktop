# Android 弹幕自适应节能

TV 和手机观看真实直播时，可以在弹幕设置中关闭「弹幕自适应节能」。默认开启。自动调整只影响屏幕弹幕，不改已保存的样式、聊天内容、视频画质、视频帧率或系统电源设置。遇到持续发热时，用户仍可手动调低画质。

## 触发条件

[系统监听](../apps/android/shared/src/main/java/org/simplelive/android/AndroidPowerSource.kt) 读取当前状态，随后接收系统变化通知。下列百分比与时间为本版实验参数。

| 输入 | 动作 |
| --- | --- |
| 未接电、有电池，系统报告低电量，或有效电量比例不高于 15% | 先进入精简档 |
| 系统省电模式开启，或热状态达到 `MODERATE` | 先进入精简档 |
| 上述任一条件连续存在 60 秒 | 进入节能档。期间多个信号交替、重叠或重复报告均不重置计时 |
| 热状态为 `SEVERE` 或更高 | 立即进入节能档 |
| 所有压力解除 | 持续 60 秒后恢复一级。从节能回到正常至少经过两段 60 秒 |
| 冷却途中压力回升 | 取消旧的恢复任务。仍在节能档时保持节能，已回到精简档时重新按压力计时 |

API 29 起接收系统热状态。API 24–28 或温控监听不可用时只用电量和省电模式。电量通过 `ACTION_BATTERY_CHANGED` 的初值和后续通知获取。API 28 起另读系统的 `EXTRA_BATTERY_LOW`。无电池、接电或正在充电的设备不使用低电量信号。无效百分比不会被当成零电量，系统省电模式仍独立生效。系统报告的是热状态等级，不能据此推算温度或功率。

[绘制档位](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/OverlayLoad.kt) 在用户设置之上临时限制画布负载。自动档先读取当前屏幕刷新率，手动档受当前刷新率限制。下表中的数量依次为目标不超过 20、21～30、超过 30 FPS 时的同时可见上限。静止或空屏时不要求连续刷新。

| 档位 | 轮廓特效 | 同时可见上限 | 动画刷新上限 |
| --- | --- | --- | --- |
| 正常 `NORMAL` | 保留 | 40 / 100 / 200 | 用户设置 |
| 精简 `REDUCED` | 关闭 | 20 / 50 / 100 | 用户设置 |
| 节能 `SAVING` | 关闭 | 20 / 40 / 40 | 最高 20 FPS |

## 生命周期

TV 与手机通过 [AdaptiveOverlay](../apps/android/shared/src/main/java/org/simplelive/android/AdaptiveOverlay.kt) 合并窗口可见性和房间状态。在主线程创建 [PlaybackPower](../apps/android/shared/src/main/java/org/simplelive/android/PlaybackPower.kt)。初始档位为正常，档位变化时才回调。重复 `start()` 不会增加监听，重复 `stop()` 不会重复回调。

降低描边与密度后，用与文字明暗相反的半透明底色保证对比度。见[档位与像素检查](android-overlay-load.md)。TV 只更新已打开控制栏的提示文字，保留画质、线路和原按钮焦点。

- 观看页面在前台、正在播放真实直播且弹幕和自适应均已启用时调用 `start()`。TV 和手机的本地合成压测使用固定档位。
- 暂停、切台、休眠、普通后台、画中画、听直播、关闭弹幕或页面离开时调用 `stop()`。停止后立即取消定时任务、解绑监听，必要时同步回调正常档。重新进入前台读取新的初始状态，不沿用旧房间的延迟任务。
- [状态机](../apps/android/shared/src/main/java/org/simplelive/android/PlaybackPowerPolicy.kt) 使用单调的开机运行时钟。每个监听实例最多保留一个单次任务，仅在持续压力或冷却到期时推进。无周期轮询，不申请唤醒锁。主线程延迟执行时一次只恢复一级，下一次冷却从实际恢复时刻算起。

## 离线复测

[纯 Kotlin 单元测试](../apps/android/app-tv/src/test/java/org/simplelive/tv/PlaybackPowerTest.kt) 覆盖比例边界、无电池、充电、压力持续、冷热抖动、迟到回调及两阶段冷却。[仪器测试](../apps/android/app-tv/src/androidTest/java/org/simplelive/tv/PlaybackPowerDeviceTest.kt) 在真实主线程使用本地模拟信号和可控时钟，验证多次前后台切换、停止时取消、监听过期、同一会话中旧计时任务失效、回调内停止、初始低电量及接收器解绑。测试直接调用模拟接收器，不发送系统广播，不调整电量、热状态或省电模式。

在仓库根目录执行，按测试设备调整序列号和 ABI。使用独立调试包。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:testDebugUnitTest --tests org.simplelive.tv.PlaybackPowerTest
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :app-tv:assembleDebug :app-tv:assembleDebugAndroidTest
$serial = 'emulator-5584'
$apk = 'target/android/build/app-tv/outputs/apk'
adb -s $serial install -r "$apk/debug/app-tv-debug.apk"
adb -s $serial install -r "$apk/androidTest/debug/app-tv-debug-androidTest.apk"
adb -s $serial shell am instrument -w -e class "org.simplelive.tv.PlaybackPowerDeviceTest,org.simplelive.tv.TvAdaptiveOverlayTest,org.simplelive.tv.TvFlowTest" com.xycz.simple_live_tv.debug.test/androidx.test.runner.AndroidJUnitRunner
```

模拟信号只能验证状态变化及解绑行为。真实设备的热状态上报、前台耗电和实际帧间隔应分别实测。做固定密度性能对比时关闭自适应，单独记录启用后的温度、帧间隔及可信能耗数据。
