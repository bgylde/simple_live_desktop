# Android 弹幕临时降级

TV 与手机共用 [DanmakuView](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/DanmakuView.kt) 和 [OverlayLoad](../apps/android/core-danmaku/src/main/java/org/simplelive/danmaku/OverlayLoad.kt)。绘制档位仅保存在当前 View。宿主在主线程调用 `overlay.setLoad(value)`，重复设置同一档位没有副作用。只读属性 `load`、`effectiveFps`、`visibleLimit` 分别给出当前档位、滚动动画的调度目标和同屏上限。帧率目标与实际屏幕刷新次数、视频帧率分开。

## 档位与用户设置

| 档位 | 文字对比处理 | 动画调度上限 | 目标 ≤20 FPS | 目标 21～30 FPS | 目标 ≥31 FPS |
| --- | --- | --- | ---: | ---: | ---: |
| `NORMAL` 正常 | 原有描边 | 用户设定 | 40 条 | 100 条 | 200 条 |
| `REDUCED` 精简 | 紧贴文字的半透明底色 | 用户设定 | 20 条 | 50 条 | 100 条 |
| `SAVING` 节能 | 紧贴文字的半透明底色 | 用户设定和 20 FPS 取较小值 | 20 条 | 40 条 | 40 条 |

用户设置仍通过 `configure(DanmakuStyle(...))` 修改。例如用户选择 60 FPS，进入节能档后调度目标为 20 FPS。此时用户主动改为 12 FPS，调度立即降至 12 FPS，回到正常档仍保持 12 FPS。系统不会把临时值写回用户偏好。字号、速度、透明度、颜色、区域以及两套过滤规则保持原值。

档位收紧时立即撤下超过上限的较新条目，优先保留已在阅读的内容。切回正常档时为剩余条目恢复描边，不补发已撤下的条目。Rust 已分配的轨道保留至原定结束时间，避免改动消息时序。切换不会重建布局句柄、重置过滤计数、取消订阅、重建聊天列表或丢弃付费留言。

精简与节能档每条只画一次文字，在下方加一块紧凑的半透明矩形。浅色文字和强制白字使用黑底，彩色模式下相对亮度低于 0.25 的深色文字使用白底。底色的不透明度取文字不透明度的四分之三。用户设为 40% 时，底色约为 30%。极低的不透明度仍会降低可读性。

底色宽度直接复用工作线程交给 Rust 的文字测量值，含两侧原有描边留白，高度使用当前字体的上升部和下降部。固定项和滚动项共用文字的轨迹与裁剪范围。每帧复用 Paint，无需重新测字、复制视频帧或读取背景像素。

有可见内容时，View 取消上一档的帧安排并请求一次重绘。滚动消息使用新目标调度，纯固定消息只约定最近一次到期唤醒，暂停和空屏不安排连续帧。没有新条目入场且已达上限时，不会因整批被拒而反复重画固定项。

`stats()` 的首行显示当前档位、目标 FPS 与可见上限。“超量”计入因上限而拒绝的新条目，“收缩”计入上限下降时已在画面中被移除的条目。两者与 Rust 的“过滤”“限流”独立。第二行“入场”为 Rust 分配轨迹的数量，包含随后因界面容量而未绘制的项。

## 宿主接入

由前台播放页面持有 [PlaybackPower](../apps/android/shared/src/main/java/org/simplelive/android/PlaybackPower.kt)。设备压力来源、持续时间及逐档恢复冷却由[共享策略](../apps/android/shared/src/main/java/org/simplelive/android/PlaybackPowerPolicy.kt)处理。仅在观看真实房间、页面可见、视频播放和弹幕自适应选项均开启时监听。暂停、切台、隐藏、关闭弹幕及退出时停止监听，由宿主恢复正常档。直接调用 `overlay.stop()` 只停止当前输入，保留 View 的负载档位。

```kotlin
private val power = PlaybackPower(context, overlay::setLoad)

fun updatePower(watchingLiveWithAdaptiveOverlay: Boolean) {
    if (watchingLiveWithAdaptiveOverlay) power.start() else power.stop()
}
```

View 初始档位为正常，不自行监听电池或温度。离线样本、[弹幕压力回放](android-danmaku.md)和[场景对照](../benchmarks/android/scenarios.md)不启动自适应。需要复用刚刚退出真实房间的 View 时，先停止监听并确保 `overlay.load == OverlayLoad.NORMAL`。

## 回归检查

按[弹幕回放说明](android-danmaku.md)准备工具链和目标设备。以下示例从仓库根目录运行，使用一台 x86 Android TV 模拟器。

```powershell
& ./tools/prepare-windows.ps1
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :core-danmaku:testDebugUnitTest --tests org.simplelive.danmaku.OverlayLoadTest
& ./apps/android/gradlew.bat -p apps/android -Pabis=x86 :core-danmaku:connectedDebugAndroidTest "-Pandroid.testInstrumentationRunnerArguments.class=org.simplelive.danmaku.OverlayDeviceTest"
```

- JVM 测试遍历 10～60 FPS 用户设置，检查各档上限及描边开关，模拟 60、90、120 Hz 下从正常切到精简、节能再恢复的调度。
- `loadChangesPreserveLiveSubscriptionListAndFilterCounters` 用本地阻塞接收器模拟一条订阅，经过四次设档，验证普通聊天与付费留言成批到达、被屏蔽的屏幕消息计数持续累加、低帧率设置可恢复、停止后无主动帧回调。另检查工作线程调用被拒绝。
- `reducedLoadTrimsTheScreenAndRestoresOutlineWithoutReplayingTrimmedItems` 以合成固定弹幕填充独立高度的画布，在冻结时钟下验证上限立即生效、描边像素变化及恢复、被撤下条目不再出现。位图只存在于测试内存。
- `lightAndDarkInkKeepLocalContrastInBothReducedModes` 在纯白与浅色底上检查顶部和滚动白字，在黑底上检查底部深色字。切换强制白字及 40% 不透明度后，核对局部像素覆盖范围与明暗值。测试使用内存位图，覆盖 Canvas 绘制路径，不读取屏幕或视频。

像素检查排除紧邻未变化背景的边缘，避免抗锯齿导致的半覆盖像素干扰内部合成色判断。以 40% 不透明度下的白底白字为例，底托和字形内部预期灰度约为 179 和 209。要求灰度 165～190 的底托像素至少占变化区域的 25%，灰度 195～220 的字形像素至少占 4%，内部像素均须落在 165～220。字形过淡或整块底色没有文字都无法通过。

这些用例检查档位行为。真实温度触发、持续播放热状态与整机功率需要另行实测，不能根据目标 FPS 或可见条数推算节电幅度。
