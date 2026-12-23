package org.simplelive.mobile

import android.content.Context
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.AdaptiveOverlay
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.OverlayLoad
import java.util.UUID
import java.util.concurrent.atomic.AtomicReference

@RunWith(AndroidJUnit4::class)
class AdaptiveOverlayDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()

    @Test fun automaticIsTheDefaultAndManualRatesSurviveReopening() {
        val ui = MobileUi()
        val name = "auto-refresh-${UUID.randomUUID()}"
        val prefs = inst.targetContext.getSharedPreferences(name, Context.MODE_PRIVATE)
        try {
            val initial = MessageSettings.load(prefs)
            assertEquals(DanmakuStyle.FPS_AUTO, initial.fps)
            assertEquals(DanmakuStyle.FPS_AUTO, initial.style(true, emptyList()).fps)
            ui.show {
                val current = remember { mutableStateOf(initial) }
                Column {
                    MessageControls(current.value, { current.value = it }, { current.value.save(prefs) })
                }
            }
            ui.waitFor("自动")
            ui.tap("弹幕刷新率")
            ui.waitFor("自动 · 跟随屏幕刷新率")
            ui.tap("30 FPS")
            ui.waitGone("自动 · 跟随屏幕刷新率")
            assertEquals(30, MessageSettings.load(prefs).fps)
            ui.tap("弹幕刷新率")
            ui.tap("自动 · 跟随屏幕刷新率")
            ui.waitFor("自动")
            assertEquals(initial, MessageSettings.load(prefs))
        } finally {
            ui.close()
            inst.targetContext.deleteSharedPreferences(name)
        }
    }

    @Test fun roomRefreshRateIsOnlyCommittedOnSave() {
        val ui = MobileUi()
        val initial = MessageSettings(fps = 60)
        val saved = AtomicReference(initial)
        try {
            ui.show { MessageDialog(initial, {}, saved::set) }
            ui.tap("弹幕刷新率")
            ui.tap("自动 · 跟随屏幕刷新率")
            ui.waitFor("自动")
            assertEquals(initial, saved.get())
            ui.tap("保存")
            ui.waitUntil("未提交自动帧率") { saved.get().fps == DanmakuStyle.FPS_AUTO }
            assertEquals(initial.copy(fps = DanmakuStyle.FPS_AUTO), saved.get())
        } finally {
            ui.close()
        }
    }

    @Test fun togglePersistsWithoutChangingStyleOrChatOptions() {
        val context = inst.targetContext
        val name = "adaptive-test-${UUID.randomUUID()}"
        val prefs = context.getSharedPreferences(name, Context.MODE_PRIVATE)
        try {
            // 模拟旧版已有自定义参数、没有节能开关的状态。
            prefs.edit().putInt("fps", 60).putInt("area", 75).putBoolean("color", false).apply()
            val original = MessageSettings.load(prefs)
            assertTrue(original.adaptive)
            original.copy(adaptive = false).save(prefs)
            val disabled = MessageSettings.load(prefs)
            assertFalse(disabled.adaptive)
            assertEquals(original.style(true, emptyList()), disabled.style(true, emptyList()))
            assertEquals(original.chat(emptyList()), disabled.chat(emptyList()))
            disabled.copy(adaptive = true).save(prefs)
            assertEquals(original, MessageSettings.load(prefs))
        } finally {
            context.deleteSharedPreferences(name)
        }
    }

    @Test fun stoppingSyntheticPressureRestoresPreferredRefreshRate() {
        inst.runOnMainSync {
            val overlay = DanmakuView(inst.targetContext)
            overlay.configure(MessageSettings(fps = 60).style(true, emptyList()))
            // 只模拟主线程档位通知，不操作系统电量或热状态。
            val watch = AdaptiveOverlay {
                overlay.setLoad(OverlayLoad.SAVING)
                val cancel: () -> Unit = { overlay.setLoad(OverlayLoad.NORMAL) }
                cancel
            }
            fun update(adaptive: Boolean) = watch.playback(
                live = true, playing = true, background = false, pip = false,
                listening = false, enabled = true, adaptive = adaptive,
            )
            watch.visibility(true)
            update(true)
            assertEquals(20, overlay.effectiveFps)
            update(false)
            assertEquals(OverlayLoad.NORMAL, overlay.load)
            assertEquals(60, overlay.effectiveFps)
            update(true)
            assertEquals(20, overlay.effectiveFps)
            watch.stop()
            assertEquals(60, overlay.effectiveFps)
        }
    }
}
