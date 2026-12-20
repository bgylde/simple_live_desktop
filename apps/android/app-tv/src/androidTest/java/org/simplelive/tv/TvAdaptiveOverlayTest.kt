package org.simplelive.tv

import android.content.BroadcastReceiver
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.AdaptiveOverlay
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.OverlayLoad

/** 注册系统监听后向本测试持有的接收器单独投递样本，禁止改变系统热状态和电源。 */
@RunWith(AndroidJUnit4::class)
class TvAdaptiveOverlayTest {
    private val inst = InstrumentationRegistry.getInstrumentation()

    @Test fun attachesOnlyWhileVisibleAndReleasesBeforeChangingChannels() = inst.runOnMainSync {
        val active = mutableSetOf<BroadcastReceiver>()
        var registrations = 0
        val context = object : ContextWrapper(inst.targetContext) {
            override fun getApplicationContext(): Context = this

            private fun record(receiver: BroadcastReceiver?, filter: IntentFilter) {
                if (receiver != null && filter.hasAction(Intent.ACTION_BATTERY_CHANGED)) {
                    check(active.add(receiver))
                    registrations++
                }
            }

            override fun registerReceiver(receiver: BroadcastReceiver?, filter: IntentFilter): Intent? =
                super.registerReceiver(receiver, filter).also { record(receiver, filter) }

            @android.annotation.TargetApi(33)
            override fun registerReceiver(receiver: BroadcastReceiver?, filter: IntentFilter, flags: Int): Intent? {
                check(Build.VERSION.SDK_INT >= 33)
                return super.registerReceiver(receiver, filter, flags).also { record(receiver, filter) }
            }

            override fun unregisterReceiver(receiver: BroadcastReceiver) {
                super.unregisterReceiver(receiver)
                active.remove(receiver)
            }
        }
        val view = DanmakuView(context)
        view.configure(DanmakuStyle(fps = 60))
        val binding = AdaptiveOverlay(view)
        fun watch(
            live: Boolean = true, playing: Boolean = true, background: Boolean = false,
            enabled: Boolean = true, adaptive: Boolean = true,
        ) = binding.playback(live = live, playing = playing, background = background,
            enabled = enabled, adaptive = adaptive)
        fun inactive() {
            assertFalse(binding.observing)
            assertTrue(active.isEmpty())
            assertEquals(OverlayLoad.NORMAL, view.load)
            assertEquals(60, view.effectiveFps)
        }
        val low = Intent(Intent.ACTION_BATTERY_CHANGED)
            .putExtra(BatteryManager.EXTRA_PRESENT, true)
            .putExtra(BatteryManager.EXTRA_PLUGGED, 0)
            .putExtra(BatteryManager.EXTRA_LEVEL, 12)
            .putExtra(BatteryManager.EXTRA_SCALE, 100)
        try {
            watch()
            inactive()
            binding.visibility(true)
            watch()
            assertTrue(binding.observing)
            assertEquals(1, registrations)
            val first = active.single()
            first.onReceive(context, low)
            assertNotEquals(OverlayLoad.NORMAL, view.load)
            binding.visibility(false)
            first.onReceive(context, low)
            inactive()

            binding.visibility(true)
            assertNotSame(first, active.single())
            watch(playing = false)
            inactive()
            watch()
            watch(background = true)
            inactive()
            watch()
            watch(enabled = false)
            inactive()
            watch()
            watch(adaptive = false)
            inactive()
            watch()
            binding.stop()
            inactive()
            assertEquals(6, registrations)
            // 本地样本、票据已释放或尚未建立时不能恢复监听。
            watch(live = false)
            binding.visibility(false)
            binding.visibility(true)
            inactive()
            assertEquals(6, registrations)
        } finally {
            binding.stop()
            view.stop()
        }
    }
}
