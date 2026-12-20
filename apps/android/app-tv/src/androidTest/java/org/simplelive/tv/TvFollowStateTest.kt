package org.simplelive.tv

import android.view.KeyEvent
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import java.util.concurrent.CompletableFuture
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest

/** 预览房间会在数据库查询完成前立即显示控制栏。仅使用内存库和模拟请求。 */
@RunWith(AndroidJUnit4::class)
internal class TvFollowStateTest : TvPlaybackScenario() {
    private val first = RoomInfo("huya", "1", "预览一", "频道一", "", "", 0L, true)
    private val next = first.copy(id = "2", title = "预览二", anchor = "频道二")
    private val open = CountDownLatch(1)
    private val attempts = AtomicInteger()
    private val gates = mutableListOf<Gate>()
    private lateinit var db: Library

    private class Gate {
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
    }

    @After fun unblock() {
        open.countDown()
        gates.forEach { it.release.countDown() }
    }

    /** 只拦住存储线程，不阻塞主线程。两个门之间的读写结果在第二个门开始前已投递。 */
    private fun blockStorage() = Gate().also { gate ->
        gates += gate
        db.run({
            gate.entered.countDown()
            check(gate.release.await(25, TimeUnit.SECONDS))
        })
    }

    private fun <T> storage(work: (LiveLibrary) -> T): T {
        val result = CompletableFuture<T>()
        db.run(work, failed = { result.completeExceptionally(it) }) { result.complete(it) }
        return result.get(8, TimeUnit.SECONDS)
    }

    private fun awaitFocus(label: String): TextView {
        waitFor("遥控器焦点未到达 $label") {
            ui {
                val view = screen.findFocus() as? TextView
                view != null && view.isLaidOut && view.width > 0 && view.text.toString() == label
            }
        }
        return ui { screen.findFocus() as TextView }
    }

    private fun preview(followed: Boolean, limitRetries: Boolean = false): Gate {
        launch(first, RequestSlot {
            object : SiteRequest(NoHandle) {
                override fun openRoom(site: String, id: String): RoomEntry {
                    check(open.await(20, TimeUnit.SECONDS))
                    if (attempts.incrementAndGet() > 1 && limitRetries) throw LiveException.RateLimited()
                    val room = listOf(first, next).single { it.site == site && it.id == id }
                    return RoomEntry(room, emptyList(), emptyList(), null)
                }
                override fun cancel() = Unit
            }
        })
        db = ui { screen.field("library") as Library }
        // 确保初次频道扫描已读取空库。后续只操作目录中已知正在开播的第一个频道。
        storage<Unit> { if (followed) it.follow(first, true) }
        val read = blockStorage()
        assertTrue(read.entered.await(8, TimeUnit.SECONDS))
        open.countDown()
        awaitFocus("重试")
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        awaitFocus("关注查询中")
        return read
    }

    private fun switchChannel(): TextView {
        ui {
            screen.back()
            WatchScreen::class.java.getDeclaredField("channels").apply { isAccessible = true }
                .set(screen, listOf(first, next))
        }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        awaitFocus("重试")
        assertEquals(next, ui { entry().room })
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        return awaitFocus("关注查询中")
    }

    @Test fun previewKeepsFocusAndRejectsClicksUntilReadAndWriteFinish() {
        val read = preview(true)
        val button = awaitFocus("关注查询中")
        center()
        assertSame(button, awaitFocus("关注查询中"))
        read.release.countDown()
        assertSame(button, awaitFocus("取消关注"))
        assertTrue(storage { it.followed(first.site, first.id) })

        val write = blockStorage()
        assertTrue(write.entered.await(8, TimeUnit.SECONDS))
        center()
        assertSame(button, awaitFocus("保存中"))
        assertFalse(ui { button.isClickable })
        center()
        assertSame(button, awaitFocus("保存中"))
        write.release.countDown()
        assertSame(button, awaitFocus("关注"))
        assertFalse(storage { it.followed(first.site, first.id) })
        center()
        assertSame(button, awaitFocus("取消关注"))
        assertTrue(storage { it.followed(first.site, first.id) })
    }

    @Test fun wakeKeepsManualRetryForPreviewAndRejectedRoom() {
        preview(false, limitRetries = true).release.countDown()
        awaitFocus("关注")
        fun wake(expected: Int, message: String) {
            ui {
                screen.back()
                screen.background()
                screen.foreground()
            }
            state() // 等待播放器处理前后台命令，再检查界面上的进房错误。
            inst.waitForIdleSync()
            center()
            awaitFocus("重试")
            assertEquals(expected, attempts.get())
            assertEquals(message, ui { (screen.field("status") as TextView).text.toString() })
        }
        wake(1, "当前仅能预览，请在原站完成验证")
        center()
        waitFor("未按用户操作重试进房") { attempts.get() == 2 && ui { !screen.busy } }
        awaitFocus("重试")
        wake(2, "访问频率受限，请稍后再试")
    }

    @Test fun lateReadCannotEnableTheNewChannelsButton() {
        val firstRead = preview(true)
        val nextRead = blockStorage()
        val button = switchChannel()
        firstRead.release.countDown()
        assertTrue(nextRead.entered.await(8, TimeUnit.SECONDS))
        assertSame(button, awaitFocus("关注查询中"))
        nextRead.release.countDown()
        assertSame(button, awaitFocus("关注"))
        assertTrue(storage { it.followed(first.site, first.id) })
        assertFalse(storage { it.followed(next.site, next.id) })
    }

    @Test fun lateSaveOnlyChangesTheRequestedChannel() {
        preview(false).release.countDown()
        awaitFocus("关注")
        val write = blockStorage()
        assertTrue(write.entered.await(8, TimeUnit.SECONDS))
        center()
        awaitFocus("保存中")
        val nextRead = blockStorage()
        val button = switchChannel()
        write.release.countDown()
        assertTrue(nextRead.entered.await(8, TimeUnit.SECONDS))
        assertSame(button, awaitFocus("关注查询中"))
        nextRead.release.countDown()
        assertSame(button, awaitFocus("关注"))
        assertTrue(storage { it.followed(first.site, first.id) })
        assertFalse(storage { it.followed(next.site, next.id) })
    }
}
