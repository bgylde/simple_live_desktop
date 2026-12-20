package org.simplelive.tv

import android.content.BroadcastReceiver
import android.content.Context
import android.content.ContextWrapper
import android.content.Intent
import android.content.IntentFilter
import android.os.BatteryManager
import android.os.Build
import android.os.Looper
import android.os.PowerManager
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.PlaybackPower
import org.simplelive.android.PlaybackPowerSource
import org.simplelive.android.PlaybackPowerTimer
import org.simplelive.android.PowerPressure
import org.simplelive.android.PowerReading
import org.simplelive.android.PowerSubscription
import org.simplelive.danmaku.OverlayLoad
import org.simplelive.danmaku.OverlayLoad.*

/** 仅向本地对象送事件，不广播、不改系统电源状态。 */
@RunWith(AndroidJUnit4::class)
class PlaybackPowerDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val cool = PowerReading()
    private val hot = PowerReading(thermal = PowerPressure.SEVERE)
    private val saver = PowerReading(powerSave = true)

    private class Feed(var initial: PowerReading) : PlaybackPowerSource {
        var removed = 0
        val callbacks = mutableListOf<(PowerReading) -> Unit>()
        override fun subscribe(changed: (PowerReading) -> Unit): PowerSubscription {
            callbacks.add(changed)
            return PowerSubscription(initial) { removed++ }
        }
    }

    private class Clock : PlaybackPowerTimer {
        var now = 0L
        val tasks = mutableMapOf<Runnable, Long>()
        override fun nowMs() = now
        override fun at(uptimeMs: Long, task: Runnable) {
            check(tasks.isEmpty()) { "重复安排了定时任务" }
            tasks[task] = uptimeMs
        }

        override fun cancel(task: Runnable) { checkNotNull(tasks.remove(task)) }

        fun fire(time: Long) {
            now = time
            val next = tasks.keys.single()
            tasks.remove(next)
            next.run()
        }
    }

    @Test fun simulatedForegroundAndBackgroundDiscardOldObserversAndTimers() = inst.runOnMainSync {
        val feed = Feed(saver)
        val clock = Clock()
        val changes = mutableListOf<OverlayLoad>()
        val watcher = PlaybackPower(feed, clock) {
            assertSame(Looper.getMainLooper(), Looper.myLooper())
            changes.add(it)
        }
        watcher.start()
        watcher.start()
        val old = feed.callbacks.single()
        val stale = clock.tasks.keys.single()
        old(saver)
        assertEquals(listOf(REDUCED), changes)
        assertEquals(60_000L, clock.tasks[stale])
        watcher.stop()
        watcher.stop()
        assertTrue(clock.tasks.isEmpty())
        assertEquals(1, feed.removed)
        old(hot)
        stale.run()
        assertEquals(listOf(REDUCED, NORMAL), changes)

        clock.now = 120_000
        feed.initial = hot
        watcher.start()
        assertEquals(2, feed.callbacks.size)
        val current = feed.callbacks.last()
        current(cool)
        assertEquals(180_000L, clock.tasks.values.single())
        clock.now = 180_000
        old(saver)
        stale.run()
        assertEquals(listOf(REDUCED, NORMAL, SAVING), changes)
        clock.fire(180_000)
        assertEquals(240_000L, clock.tasks.values.single())
        clock.fire(240_000)
        watcher.stop()
        assertEquals(listOf(REDUCED, NORMAL, SAVING, REDUCED, NORMAL), changes)
        assertEquals(2, feed.removed)
        assertTrue(clock.tasks.isEmpty())
    }

    @Test fun staleDeadlineInCurrentSessionAndStopInsideCallback() = inst.runOnMainSync {
        val feed = Feed(cool)
        val clock = Clock()
        val changes = mutableListOf<OverlayLoad>()
        lateinit var watcher: PlaybackPower
        watcher = PlaybackPower(feed, clock) {
            changes.add(it)
            if (it == SAVING) watcher.stop()
        }
        watcher.start()
        assertTrue(changes.isEmpty())
        val send = feed.callbacks.single()
        send(saver)
        val obsolete = clock.tasks.keys.single()
        clock.now = 10_000
        send(cool)
        clock.now = 20_000
        send(saver)
        assertEquals(80_000L, clock.tasks.values.single())
        clock.now = 80_000
        obsolete.run()
        assertEquals(listOf(REDUCED), changes)
        clock.fire(80_000)
        assertEquals(listOf(REDUCED, SAVING, NORMAL), changes)
        assertEquals(1, feed.removed)
        assertTrue(clock.tasks.isEmpty())
        watcher.stop()
        feed.initial = hot
        watcher.start()
        assertEquals(2, feed.removed)
        assertEquals(listOf(REDUCED, SAVING, NORMAL, SAVING, NORMAL), changes)
    }

    private fun battery(percent: Int) = Intent(Intent.ACTION_BATTERY_CHANGED)
        .putExtra(BatteryManager.EXTRA_PRESENT, true)
        .putExtra(BatteryManager.EXTRA_LEVEL, percent)
        .putExtra(BatteryManager.EXTRA_SCALE, 100)

    @Test fun publicApiRegistersAndReleasesSyntheticBatteryReceiver() = inst.runOnMainSync {
        val registrations = mutableListOf<BroadcastReceiver>()
        val releases = mutableListOf<BroadcastReceiver>()
        var initial = battery(11)
        val context = object : ContextWrapper(inst.targetContext) {
            override fun getApplicationContext(): Context = this
            override fun getSystemService(name: String): Any? = null

            override fun registerReceiver(receiver: BroadcastReceiver?, filter: IntentFilter): Intent {
                assertTrue(Build.VERSION.SDK_INT < 33)
                return record(receiver, filter)
            }

            override fun registerReceiver(receiver: BroadcastReceiver?, filter: IntentFilter, flags: Int): Intent {
                assertEquals(Context.RECEIVER_NOT_EXPORTED, flags)
                return record(receiver, filter)
            }

            private fun record(receiver: BroadcastReceiver?, filter: IntentFilter): Intent {
                assertTrue(filter.hasAction(Intent.ACTION_BATTERY_CHANGED))
                assertTrue(filter.hasAction(PowerManager.ACTION_POWER_SAVE_MODE_CHANGED))
                registrations.add(checkNotNull(receiver))
                return initial
            }

            override fun unregisterReceiver(receiver: BroadcastReceiver) { releases.add(receiver) }
        }
        val changes = mutableListOf<OverlayLoad>()
        val watcher = PlaybackPower(context) { changes.add(it) }
        try {
            watcher.start()
            watcher.start()
            val previous = registrations.single()
            assertEquals(listOf(REDUCED), changes)
            watcher.stop()
            assertSame(previous, releases.single())
            initial = battery(10).putExtra(BatteryManager.EXTRA_PLUGGED, BatteryManager.BATTERY_PLUGGED_AC)
            watcher.start()
            previous.onReceive(context, battery(2))
            val current = registrations.last()
            current.onReceive(context, battery(0).putExtra(BatteryManager.EXTRA_PRESENT, false))
            assertEquals(listOf(REDUCED, NORMAL), changes)
            current.onReceive(context, battery(15))
            assertEquals(listOf(REDUCED, NORMAL, REDUCED), changes)
        } finally {
            watcher.stop()
        }
        assertEquals(registrations, releases)
        assertEquals(listOf(REDUCED, NORMAL, REDUCED, NORMAL), changes)
    }
}
