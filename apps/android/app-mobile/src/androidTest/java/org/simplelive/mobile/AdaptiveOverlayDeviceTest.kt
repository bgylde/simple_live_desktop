package org.simplelive.mobile

import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.AdaptiveOverlay
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.OverlayLoad
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class AdaptiveOverlayDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()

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
