package org.simplelive.danmaku

import android.app.Activity
import android.hardware.display.DisplayManager
import android.os.Build
import android.view.Display
import android.view.View
import kotlin.math.roundToInt

/** 刷新率按当前输出分辨率筛选，不能为弹幕把 4K 电视降到 1080p。 */
internal class OverlayRates(activeHz: Float, modes: List<Float> = emptyList()) {
    val hz = activeHz.takeIf { it.isFinite() && it >= 1f } ?: 60f
    val current = hz.roundToInt()
    private val supported = (modes + hz).filter { it.isFinite() && it >= 1f }.distinct().sorted()

    fun choices(): List<Int> {
        val peak = supported.last().roundToInt()
        val common = listOf(90, 120, 144, 165, 240).filter { it <= peak }
        return (listOf(20, 30, 60) + common + supported.map { it.roundToInt() }.filter { it > 60 })
            .distinct().sorted()
    }

    fun target(fps: Int) = if (fps == DanmakuStyle.FPS_AUTO) current else minOf(current, fps)

    // 提示系统选择可用档位。最终绘制仍以实际收到的垂直同步信号为准。
    fun preference(fps: Int, load: OverlayLoad): Float {
        if (load == OverlayLoad.SAVING || (fps != DanmakuStyle.FPS_AUTO && fps <= 60)) return 0f
        val rate = if (fps == DanmakuStyle.FPS_AUTO) supported.last()
        else supported.firstOrNull { it.roundToInt() >= fps } ?: supported.last()
        return if (rate.roundToInt() > 60) rate else 0f
    }
}

private fun ratesFor(display: Display?): OverlayRates {
    if (display == null || !display.isValid) return OverlayRates(60f)
    val mode = display.mode
    val rates = display.supportedModes.filter {
        it.physicalWidth == mode.physicalWidth && it.physicalHeight == mode.physicalHeight
    }.map { it.refreshRate }
    return OverlayRates(display.refreshRate, rates)
}

fun availableOverlayFps(display: Display?): List<Int> = ratesFor(display).choices()

data class OverlayFpsOption(val fps: Int, val label: String)

/** 手机和 TV 共用同一组选项。换屏后保留手动选择，画布只在当前屏幕能力内绘制。 */
fun overlayFpsOptions(display: Display?, selected: Int): List<OverlayFpsOption> =
    overlayFpsOptions(availableOverlayFps(display), selected)

internal fun overlayFpsOptions(fixed: List<Int>, selected: Int): List<OverlayFpsOption> {
    val rates = (fixed + selected + DanmakuStyle.FPS_AUTO).distinct().sorted()
    return rates.map { fps ->
        val label = when {
            fps == DanmakuStyle.FPS_AUTO -> "自动 · 跟随屏幕刷新率"
            fps !in fixed -> "$fps FPS（受当前屏幕限制）"
            else -> "$fps FPS"
        }
        OverlayFpsOption(fps, label)
    }
}

/** 只在屏幕或档位变化时查询显示模式，不在绘制循环里查询系统服务。 */
internal class OverlayRefresh(private val view: View, private val changed: () -> Unit) :
    DisplayManager.DisplayListener {
    private val manager = view.context.getSystemService(DisplayManager::class.java)
    var rates = OverlayRates(60f)
        private set
    private var requested = 0f
    private var applied = 0f

    fun attach() {
        manager?.registerDisplayListener(this, view.handler)
        update()
    }

    fun detach() {
        manager?.unregisterDisplayListener(this)
        view.removeCallbacks(applyPreference)
        requested = 0f
        applyPreference.run()
    }

    override fun onDisplayAdded(displayId: Int) = Unit
    override fun onDisplayRemoved(displayId: Int) = Unit
    override fun onDisplayChanged(displayId: Int) {
        if (view.display?.displayId == displayId) update()
    }

    fun update() {
        rates = ratesFor(view.display)
        changed()
    }

    fun prefer(hz: Float) {
        if (requested == hz) return
        requested = hz
        // 窗口属性更新留到本次绘制结束，合并同一帧中的多次切换。
        view.removeCallbacks(applyPreference)
        if (view.isAttachedToWindow) view.post(applyPreference)
    }

    private val applyPreference = Runnable {
        if (requested == applied) return@Runnable
        if (Build.VERSION.SDK_INT >= 35) {
            view.requestedFrameRate = if (requested > 0f) requested else View.REQUESTED_FRAME_RATE_CATEGORY_DEFAULT
        } else {
            val window = (view.context as? Activity)?.window ?: return@Runnable
            val params = window.attributes
            // 不覆盖其他组件或用户已有的模式及刷新率请求。
            if (params.preferredRefreshRate != applied ||
                (requested > 0f && params.preferredDisplayModeId != 0)) return@Runnable
            params.preferredRefreshRate = requested
            window.attributes = params
        }
        applied = requested
    }
}
