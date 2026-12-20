package org.simplelive.tv

import android.content.Intent
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.ViewGroup
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest

/** 真实内存库、分页、后台请求槽和观看页。站点请求只返回预览，不访问网络或创建解码器。 */
@RunWith(AndroidJUnit4::class)
class TvFavoriteChannelsTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var screen: WatchScreen
    private val up = KeyEvent.KEYCODE_DPAD_UP
    private val down = KeyEvent.KEYCODE_DPAD_DOWN

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get(5, TimeUnit.SECONDS)
    }

    private fun await(reason: String, ready: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 8000
        do {
            if (ui(ready)) return
            SystemClock.sleep(30)
        } while (SystemClock.elapsedRealtime() < end)
        fail(reason)
    }

    private fun field(name: String) =
        WatchScreen::class.java.getDeclaredField(name).apply { isAccessible = true }.get(screen)

    private fun channels() = (field("channels") as List<*>).map { (it as RoomInfo).id.toInt() }
    private fun opened(id: Int) = !screen.busy && (field("ticket") as? RoomEntry)?.room?.id == "$id"

    private fun press(key: Int, expected: Int, repeat: Int = 0) {
        val now = SystemClock.uptimeMillis()
        assertTrue(screen.dispatchKeyEvent(KeyEvent(now, now, KeyEvent.ACTION_DOWN, key, repeat)))
        assertEquals("$expected", (field("queued") as? RoomInfo)?.id)
    }

    private fun release(key: Int) {
        assertTrue(screen.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_UP, key)))
    }

    private fun withFavorites(
        rows: List<RoomInfo>, directory: List<RoomInfo>, page: Int, status: RequestSlot,
        verify: (List<Int>) -> Unit,
    ) {
        val opens = CopyOnWriteArrayList<Int>()
        val requests = RequestSlot {
            object : SiteRequest(NoHandle) {
                override fun openRoom(site: String, id: String): RoomEntry {
                    opens.add(id.toInt())
                    return RoomEntry(rows[id.toInt() - 1], emptyList(), emptyList(), null)
                }
                override fun cancel() = Unit
            }
        }
        val host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        val storage = "instrumentation-multi-page-channels"
        val library = Library(":memory:") { throw it }
        try {
            val seed = CompletableFuture<Unit>()
            library.run({ db -> rows.asReversed().forEach { db.follow(it, true) } },
                failed = { seed.completeExceptionally(it) }) { seed.complete(Unit) }
            seed.get(8, TimeUnit.SECONDS)
            ui {
                val prefs = Preferences(host, library, host.getSharedPreferences(storage, 0))
                screen = WatchScreen(host, library, prefs, directory.first(), null, directory,
                    page, requests, SavedChannels(library, status)) {}
                checkNotNull(host.findViewById<ViewGroup>(android.R.id.content)).addView(screen)
                screen.start()
            }
            verify(opens)
        } finally {
            ui {
                if (::screen.isInitialized) screen.close()
                library.close()
                host.finish()
            }
            inst.targetContext.deleteSharedPreferences(storage)
        }
    }

    @Test fun middlePageWrapsThroughAllFavoritesAndResumesAfterRapidSwitch() {
        val rows = (1..99).map { RoomInfo("huya", "$it", "频道 $it", "测试", "", "", 0, true) }
        val active = listOf(1, 47, 48, 49, 51, 96, 97, 99)
        val probes = CopyOnWriteArrayList<Int>()
        val started = CountDownLatch(1)
        val cancelled = CountDownLatch(1)
        val proceed = CountDownLatch(1)
        val first = AtomicBoolean(true)
        val status = RequestSlot {
            val old = first.getAndSet(false)
            object : SiteRequest(NoHandle) {
                override fun liveStatus(site: String, id: String): Boolean {
                    check(Looper.myLooper() != Looper.getMainLooper())
                    if (old) {
                        started.countDown()
                        check(proceed.await(20, TimeUnit.SECONDS))
                        return true // 被取消的结果刻意包含未开播的频道。
                    }
                    probes.add(id.toInt())
                    return id.toInt() in active
                }
                override fun cancel() { if (old) cancelled.countDown() }
            }
        }
        try {
            withFavorites(rows, listOf(rows[48], rows[50]), 2, status) { opens ->
                assertTrue(started.await(8, TimeUnit.SECONDS))
                await("首批状态未返回前应能切换已知开播的关注") { opened(49) && channels() == listOf(49, 51) }
                ui {
                    screen.back()
                    press(down, 51)
                    release(down)
                }
                assertTrue(cancelled.await(5, TimeUnit.SECONDS))
                await("切台后未继续检查第三页和第一页") { opened(51) && channels() == active }
                proceed.countDown()
                assertEquals((50..99).filterNot { it == 51 } + (1..48), probes)
                ui {
                    screen.back()
                    press(up, 49)
                    press(up, 48, repeat = 1)
                    release(up)
                }
                await("长按未跨到第 48 项") { opened(48) }
                ui {
                    screen.back()
                    press(down, 49)
                    release(down)
                    press(down, 51)
                    release(down)
                }
                await("连按未跳过第 50 项") { opened(51) }
                assertEquals(listOf(49, 51, 48, 51), opens)
                assertEquals(active, ui { channels() })
            }
        } finally {
            proceed.countDown()
        }
    }

    @Test fun wakeDropsOldPickerAndOnlySwitchesToRecheckedFavorites() {
        val rows = (1..7).map { RoomInfo("huya", "$it", "频道 $it", "测试", "", "", 0, true) }
        val waking = AtomicBoolean()
        val probes = CopyOnWriteArrayList<Int>()
        val first = CountDownLatch(1)
        val rechecking = CountDownLatch(1)
        val proceed = CountDownLatch(1)
        val status = RequestSlot {
            val resumed = waking.get()
            object : SiteRequest(NoHandle) {
                override fun liveStatus(site: String, id: String): Boolean {
                    if (!resumed) {
                        if (id == "6") first.countDown()
                        return false
                    }
                    probes.add(id.toInt())
                    rechecking.countDown()
                    check(proceed.await(20, TimeUnit.SECONDS))
                    if (id == "5") throw LiveException.RateLimited()
                    return id == "3" || id == "4"
                }
                override fun cancel() = Unit
            }
        }
        fun picker() {
            assertTrue(screen.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, KeyEvent.KEYCODE_DPAD_LEFT)))
            release(KeyEvent.KEYCODE_DPAD_LEFT)
        }
        try {
            // 1 仅能预览，2 在休眠时停播，7 是推荐而非关注。
            withFavorites(rows.take(6), listOf(rows[0], rows[1], rows[6]), 1, status) { opens ->
                assertTrue(first.await(8, TimeUnit.SECONDS))
                await("未显示初次开播状态") { opened(1) && channels() == listOf(1, 2) }
                ui {
                    screen.back()
                    picker()
                    assertNotNull(screen.dialogs.visibleDialog)
                    waking.set(true)
                    screen.background()
                    assertNull(screen.dialogs.visibleDialog)
                    screen.foreground()
                }
                assertTrue(rechecking.await(8, TimeUnit.SECONDS))
                ui {
                    assertTrue(channels().isEmpty())
                    picker()
                    assertNull(screen.dialogs.visibleDialog)
                    assertTrue(screen.dispatchKeyEvent(KeyEvent(KeyEvent.ACTION_DOWN, down)))
                    release(down)
                    assertNull(field("queued"))
                }
                proceed.countDown()
                await("限流后应保留已确认开播的两项") { channels() == listOf(3, 4) }
                ui {
                    press(down, 3)
                    release(down)
                }
                await("未切到已确认开播的关注") { opened(3) }
                ui {
                    screen.back()
                    press(down, 4)
                    release(down)
                }
                await("第二个已确认频道不可达") { opened(4) }
                assertEquals(listOf(1, 3, 4), opens)
                assertEquals(listOf(2, 3, 4, 5), probes)
            }
        } finally {
            proceed.countDown()
        }
    }
}
