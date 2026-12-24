package org.simplelive.tv

import android.content.Intent
import android.os.SystemClock
import android.view.KeyEvent
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.RoomInfo
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit

/** 本地播放页接收遥控事件，替换开播回填结果。不请求站点或占用视频解码器。 */
@RunWith(AndroidJUnit4::class)
class TvChannelSnapshotTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var host: MainActivity
    private lateinit var library: Library
    private lateinit var screen: WatchScreen
    private lateinit var prefs: Preferences
    private val storage = "instrumentation-channel-order"
    private val down = KeyEvent.KEYCODE_DPAD_DOWN
    private val up = KeyEvent.KEYCODE_DPAD_UP
    private val center = KeyEvent.KEYCODE_DPAD_CENTER
    private val rows = (1..7).associateWith {
        RoomInfo("local", it.toString(), "频道 $it", "频道 $it", "", "", 0, it != 7)
    }

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get(5, TimeUnit.SECONDS)
    }

    private fun field(name: String) = WatchScreen::class.java.getDeclaredField(name).apply { isAccessible = true }
    private fun fill(vararg ids: Int) = field("channels").set(screen, ids.map { rows.getValue(it) })
    private fun room() = field("room").get(screen) as RoomInfo
    private fun pending(id: Int) = assertEquals(rows.getValue(id), field("queued").get(screen))

    private fun cleared() {
        for (name in listOf("channelSnapshot", "channelKey", "queued")) assertNull(name, field(name).get(screen))
    }

    private fun press(code: Int, repeat: Int = 0, flags: Int = 0) {
        val now = SystemClock.uptimeMillis()
        assertTrue(screen.dispatchKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, code, repeat, 0, -1, 0, flags)))
    }

    private fun release(code: Int, cancel: Boolean = false) {
        val now = SystemClock.uptimeMillis()
        val flags = if (cancel) KeyEvent.FLAG_CANCELED else 0
        assertTrue(screen.dispatchKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_UP, code, 0, 0, -1, 0, flags)))
    }

    @Before fun launch() {
        host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        library = Library(":memory:") {}
        host.clearTestPreferences(storage)
        ui {
            prefs = Preferences(host, library, host.getSharedPreferences(storage, 0))
            val directory = listOf(1, 7, 2, 3, 4).map { rows.getValue(it) }
            screen = WatchScreen(host, library, prefs, rows.getValue(1), "danmaku", directory, 1) {}
            checkNotNull(host.findViewById<ViewGroup>(android.R.id.content)).addView(screen)
            screen.start()
        }
    }

    @After fun finish() {
        ui {
            if (::screen.isInitialized) screen.close()
            if (::library.isInitialized) library.close()
            if (::host.isInitialized) host.finish()
            Unit
        }
        inst.targetContext.clearTestPreferences(storage)
    }

    private fun await(reason: String, timeout: Long = 5000, ready: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + timeout
        do {
            if (ui(ready)) return
            SystemClock.sleep(30)
        } while (SystemClock.elapsedRealtime() < deadline)
        fail(reason)
    }

    private fun prepareRemote() {
        await("窗口尚未就绪") { host.hasWindowFocus() }
        inst.prepareRemote(host)
        ui { assertTrue(screen.requestFocus()) }
    }

    @Test fun longConfirmWithoutRepeatsTogglesOnceAndSuppressesRelease() {
        prepareRemote()
        ui {
            assertTrue(prefs.enabled)
            press(center)
        }
        await("持续按住确认键未切换弹幕", ViewConfiguration.getLongPressTimeout() + 3000L) {
            !prefs.enabled
        }
        ui {
            press(center, 1, KeyEvent.FLAG_LONG_PRESS)
            press(center, 2)
            release(center)
            assertFalse(prefs.enabled)
            assertTrue(screen.isFocused)
            press(center)
            release(center)
        }
        await("下一次短按没有正常打开控制栏") { (screen.findFocus() as? TextView)?.text == "开启弹幕" }
    }

    @Test fun delayedShortConfirmAcrossMainLoopTurnsOpensControlsWithoutTogglingDanmaku() {
        prepareRemote()
        // 系统输入队列可能积压。事件本身只持续 30 ms，按下和松开分两轮送到主线程。
        val released = ui {
            val downAt = SystemClock.uptimeMillis() - ViewConfiguration.getLongPressTimeout() - 50L
            assertTrue(prefs.enabled)
            assertTrue(screen.dispatchKeyEvent(KeyEvent(downAt, downAt, KeyEvent.ACTION_DOWN, center, 0)))
            FutureTask {
                screen.dispatchKeyEvent(KeyEvent(downAt, downAt + 30, KeyEvent.ACTION_UP, center, 0))
            }.also { assertTrue(screen.post(it)) }
        }
        assertTrue(released.get(5, TimeUnit.SECONDS))
        ui { assertTrue("迟到的短按切换了弹幕", prefs.enabled) }
        await("迟到的短按未打开控制栏") { (screen.findFocus() as? TextView)?.text == "关闭弹幕" }
    }

    @Test fun queuedShortConfirmStillOpensControlsWhenReleaseWaitsAnotherLongPressWindow() {
        prepareRemote()
        val timeout = ViewConfiguration.getLongPressTimeout().toLong()
        val released = ui {
            // 按下到达时已经积压一个长按周期，实际仅按了 30 ms。松键比按下额外等待一个周期。
            val downAt = SystemClock.uptimeMillis() - timeout - 50
            assertTrue(prefs.enabled)
            assertTrue(screen.dispatchKeyEvent(KeyEvent(downAt, downAt, KeyEvent.ACTION_DOWN, center, 0)))
            FutureTask {
                screen.dispatchKeyEvent(KeyEvent(downAt, downAt + 30, KeyEvent.ACTION_UP, center, 0))
            }.also { assertTrue(screen.postDelayed(it, timeout + 80)) }
        }
        assertTrue(released.get(timeout + 5000, TimeUnit.MILLISECONDS))
        ui { assertTrue("排队的短按在松键前切换了弹幕", prefs.enabled) }
        await("短按松键未打开控制栏") { (screen.findFocus() as? TextView)?.text == "关闭弹幕" }
    }

    @Test fun queuedConfirmUsesLongPressSignalOrReleaseAndSuppressesCanceledKeys() {
        prepareRemote()
        ui {
            val timeout = ViewConfiguration.getLongPressTimeout().toLong()
            val downAt = SystemClock.uptimeMillis() - timeout - 50
            fun dispatch(action: Int, delta: Long, repeat: Int = 0, flags: Int = 0) {
                assertTrue(screen.dispatchKeyEvent(KeyEvent(downAt, downAt + delta, action, center,
                    repeat, 0, -1, 0, flags)))
            }
            dispatch(KeyEvent.ACTION_DOWN, 0)
            dispatch(KeyEvent.ACTION_UP, timeout, flags = KeyEvent.FLAG_CANCELED)
            assertTrue(prefs.enabled)
            dispatch(KeyEvent.ACTION_DOWN, 0)
            dispatch(KeyEvent.ACTION_UP, timeout)
            assertFalse(prefs.enabled)
            dispatch(KeyEvent.ACTION_DOWN, 0)
            dispatch(KeyEvent.ACTION_DOWN, timeout, 1, KeyEvent.FLAG_LONG_PRESS)
            assertTrue(prefs.enabled)
            dispatch(KeyEvent.ACTION_UP, timeout + 1)
            assertTrue(prefs.enabled)
            assertTrue(screen.isFocused)
        }
    }

    @Test fun lateConfirmReleaseAndCanceledGesturesDoNotOpenControls() {
        prepareRemote()
        ui {
            // 同一主线程任务中送达，确保超时回调还来不及运行。
            val end = SystemClock.uptimeMillis()
            val start = end - ViewConfiguration.getLongPressTimeout() - 1
            val key = KeyEvent.KEYCODE_ENTER
            assertTrue(screen.dispatchKeyEvent(KeyEvent(start, start, KeyEvent.ACTION_DOWN, key, 0)))
            assertTrue(screen.dispatchKeyEvent(KeyEvent(start, end, KeyEvent.ACTION_UP, key, 0)))
            assertFalse(prefs.enabled)
            press(key)
            release(key, cancel = true)
            press(center)
            screen.background()
            screen.foreground()
            release(center)
            assertFalse(prefs.enabled)
            assertTrue(screen.isFocused)
            press(center)
            press(center, 1, KeyEvent.FLAG_LONG_PRESS)
            release(center)
            assertTrue(prefs.enabled)
            assertTrue(screen.isFocused)
        }
    }

    @Test fun openingQuickSettingsDuringChannelHoldCommitsOnlyLastSelection() {
        prepareRemote()
        ui {
            press(down)
            press(down, 1)
            pending(3)
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            cleared()
            assertEquals(rows.getValue(3), room())
        }
        await("快捷设置未获得焦点") { screen.drawers.isOpen && screen.drawers.side == WatchDrawerHost.Side.RIGHT }
        // 抽屉消费返回键，关闭后焦点回到播放页。
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        await("关闭快捷设置没有回到播放页") {
            host.hasWindowFocus() && !screen.drawers.isOpen && screen.dialogs.visibleDialog == null && screen.isFocused
        }
        ui {
            press(down, 2)
            release(down)
            cleared()
            assertEquals(rows.getValue(3), room())
        }
    }

    @Test fun openingControlsDuringChannelDebounceKeepsVerticalFocusInBar() {
        prepareRemote()
        ui {
            press(down)
            release(down)
            pending(2)
            press(center)
            release(center)
            cleared()
            assertEquals(rows.getValue(2), room())
        }
        fun focused(label: String) = (screen.findFocus() as? TextView)?.text == label
        await("未聚焦弹幕开关") { focused("关闭弹幕") }
        inst.sendKeyDownUpSync(down)
        await("下键未将控制栏焦点移到设置") { focused("设置") }
        inst.sendKeyDownUpSync(up)
        await("上键未将焦点移回弹幕开关") { focused("关闭弹幕") }
        ui {
            screen.back()
            assertTrue(screen.isFocused)
            cleared()
            assertEquals(rows.getValue(2), room())
        }
    }

    @Test fun directoryOrderSurvivesLiveUpdatesAndRapidRepressUntilCommit() {
        ui {
            press(down)
            pending(2) // 当前目录里的频道 7 未开播。
            fill(1, 2, 5, 3, 4)
            press(down, repeat = 1)
            pending(3)
            release(down)
            // 在同一个主线程任务内重新按键，不依赖测试机调度能否赶上合并窗口。
            fill(1, 2, 5, 3, 6, 4)
            press(down)
            pending(4)
            release(down)
            assertEquals(rows.getValue(1), room())
        }
        val deadline = SystemClock.elapsedRealtime() + 3_000
        while (ui { room().id == "1" } && SystemClock.elapsedRealtime() < deadline) SystemClock.sleep(30)
        ui {
            assertEquals(rows.getValue(4), room())
            cleared()
            press(up)
            pending(6) // 新一轮使用最新关注列表。
            release(up, cancel = true)
            assertEquals(rows.getValue(4), room())
            cleared()
        }
    }

    @Test fun liveOrderIsReleasedOnCancelBackgroundAndClose() = ui {
        fill(1, 2, 4)
        press(KeyEvent.KEYCODE_CHANNEL_DOWN)
        pending(2)
        fill(1, 2, 3, 4)
        press(KeyEvent.KEYCODE_CHANNEL_DOWN, repeat = 1)
        pending(4)
        release(KeyEvent.KEYCODE_CHANNEL_DOWN, cancel = true)
        cleared()
        assertEquals(rows.getValue(1), room())
        fill(1, 5, 3)
        press(down)
        pending(5)
        release(down)
        screen.background()
        assertEquals(rows.getValue(5), room())
        cleared()
        screen.foreground()
        fill(1, 5, 6)
        press(down)
        pending(6)
        screen.close()
        cleared()
    }
}
