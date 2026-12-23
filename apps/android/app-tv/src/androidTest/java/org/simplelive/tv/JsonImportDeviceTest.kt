package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.content.Intent
import android.os.Bundle
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.ByteArrayInputStream
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit.SECONDS
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.Exchange
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LiveLibrary

/** 只替代文件选择器返回的流，保留共享线程池、内存库、Rust 预览和确认对话框。 */
@RunWith(AndroidJUnit4::class)
class JsonImportDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val db = Library(":memory:") { error("临时库操作失败") }
    private lateinit var host: MainActivity
    private lateinit var exchange: Exchange
    private val changes = AtomicInteger()
    private val dialog get() = checkNotNull(exchange.visibleDialog)
    private val message get() = dialog.findViewById<TextView>(android.R.id.message)?.text?.toString().orEmpty()

    private fun <T> ui(work: () -> T): T {
        val task = FutureTask { work() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun <T> storage(read: (LiveLibrary) -> T): T {
        val results = LinkedBlockingQueue<Result<T>>()
        db.run(read, { results.add(Result.failure(it)) }) { results.add(Result.success(it)) }
        return checkNotNull(results.poll(5, SECONDS)) { "数据库查询被文件读取阻塞" }.getOrThrow()
    }

    private fun words() = storage { it.keywords() }

    private fun await(ready: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 8_000
        do {
            if (ui(ready)) return
            SystemClock.sleep(30)
        } while (SystemClock.elapsedRealtime() < end)
        fail("等待预览或列表变更超时")
    }

    @Before fun start() {
        check(BuildConfig.DEBUG)
        val app = inst.targetContext.applicationContext as Application
        val callback = object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, state: Bundle?) {
                if (activity is MainActivity) {
                    exchange = Exchange(activity, db, onChanged = { changes.incrementAndGet() })
                }
            }
            override fun onActivityStarted(activity: Activity) = Unit
            override fun onActivityResumed(activity: Activity) = Unit
            override fun onActivityPaused(activity: Activity) = Unit
            override fun onActivityStopped(activity: Activity) = Unit
            override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) = Unit
            override fun onActivityDestroyed(activity: Activity) = Unit
        }
        app.registerActivityLifecycleCallbacks(callback)
        try {
            host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
                .putExtra("demo", "channels")) as MainActivity
        } finally {
            app.unregisterActivityLifecycleCallbacks(callback)
        }
        inst.prepareRemote(host)
        assertTrue(words().isEmpty())
    }

    @After fun close() {
        ui {
            if (::exchange.isInitialized) exchange.stop()
            if (::host.isInitialized) host.finish()
        }
        db.close()
    }

    private fun preview(kind: Kind, rows: String, merge: Boolean, overlay: Boolean, review: Boolean = false) {
        ui { exchange.openJson(kind) { rows.byteInputStream() } }
        await {
            exchange.visibleDialog?.window?.decorView?.hasWindowFocus() == true && message.contains("新增 ")
        }
        ui {
            val back = dialog.getButton(AlertDialog.BUTTON_NEGATIVE)
            assertTrue(back.hasFocus())
            assertEquals(if (merge || overlay) "取消" else "返回", back.text.toString())
            assertEquals(merge, dialog.getButton(AlertDialog.BUTTON_POSITIVE).isShown)
            val neutral = dialog.getButton(AlertDialog.BUTTON_NEUTRAL)
            assertEquals(overlay || review, neutral.isShown)
            if (review) assertEquals("查看待确认", neutral.text.toString())
        }
    }

    private fun confirmMerge() {
        val before = changes.get()
        ui { dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick() }
        await { exchange.visibleDialog == null && changes.get() == before + 1 }
    }

    private fun returnFromPreview() {
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        await { exchange.visibleDialog == null && host.hasWindowFocus() }
    }

    private fun checkReplacementWarning(vararg parts: String) {
        val preview = ui { dialog }
        ui {
            assertTrue(parts.all { message.contains(it) })
            assertTrue(preview.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus())
            preview.getButton(AlertDialog.BUTTON_NEUTRAL).performClick()
        }
        await {
            exchange.visibleDialog?.let { it !== preview && it.window?.decorView?.hasWindowFocus() == true } == true
        }
        ui {
            assertTrue(parts.all { message.contains(it) })
            assertTrue(dialog.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus())
            assertEquals("确认覆盖", dialog.getButton(AlertDialog.BUTTON_POSITIVE).text.toString())
        }
    }

    @Test fun zeroGroupRemovalsWarnAboutMembershipAndKeepTheFavorite() {
        val favorite = """[{"siteId":"huya","id":"huya_123","roomId":"123","addTime":"2026-01-18T12:00:00Z"}]"""
        val group = """[{"id":"g","tag":"游戏","userId":["huya_123"]}]"""
        val emptyGroup = """[{"id":"g","tag":"游戏","userId":[]}]"""
        val before = storage { library ->
            library.preview(Kind.FAVORITES, favorite.toByteArray()).plan.use { library.merge(it) }
            library.preview(Kind.TAGS, group.toByteArray()).plan.use { library.merge(it) }
            library.exportList(Kind.TAGS)
        }
        fun inspect() {
            preview(Kind.TAGS, emptyGroup, merge = false, overlay = true)
            checkReplacementWarning("移除 0 个分组", "只统计整组", "未列出的成员关系会移除", "不会取消关注")
        }
        inspect()
        returnFromPreview()
        assertEquals(0, changes.get())
        assertArrayEquals(before, storage { it.exportList(Kind.TAGS) })
        inspect()
        ui { dialog.getButton(AlertDialog.BUTTON_POSITIVE).performClick() }
        await { exchange.visibleDialog == null && changes.get() == 1 }
        assertTrue(storage { it.followed("huya", "123") })
        preview(Kind.TAGS, emptyGroup, merge = false, overlay = false)
        returnFromPreview()
    }

    @Test fun combinedFavoritePreviewExplainsSeparateGroupAndFollowEffects() {
        // 仅合成局域网联合预览的显示字段。不打开监听，不提交此计划。
        val row = """[{"siteId":"huya","id":"huya_123","roomId":"123","addTime":"2026-01-18T12:00:00Z"}]"""
        val sample = storage { it.preview(Kind.FAVORITES, row.toByteArray()) }
            .copy(tagCount = 1, sourceIp = "192.0.2.1", requestedOverlay = true)
        ui { exchange.preview(sample) }
        await { exchange.visibleDialog?.window?.decorView?.hasWindowFocus() == true }
        checkReplacementWarning("关注与整组合计", "不含成员关系", "未列出的关注会取消", "沿用自带分组")
        returnFromPreview()
        assertEquals(0, changes.get())
        assertFalse(storage { it.followed("huya", "123") })
    }

    @Test fun identicalFavoritesOnlyAllowReturnAndTimeOnlyConflictOffersOnlyReplacement() {
        val row = """[{"siteId":"huya","id":"huya_123","roomId":"123","userName":"甲","tag":"游戏","addTime":"2026-01-18 12:00:00.100Z"}]"""
        preview(Kind.FAVORITES, row, merge = true, overlay = true)
        confirmMerge()
        preview(Kind.FAVORITES, row, merge = false, overlay = false)
        ui {
            assertTrue(message.contains("与本机相同 1"))
            assertTrue(message.contains("没有可写入的更改"))
        }
        returnFromPreview()
        preview(Kind.FAVORITES, row.replace("2026-", "2025-"), merge = false, overlay = true)
        ui {
            assertTrue(message.contains("冲突 1") && message.contains("合并更新 0"))
            assertTrue(message.contains("保留本机添加时间"))
        }
        returnFromPreview()
        preview(Kind.FAVORITES, "[]", merge = false, overlay = false)
        returnFromPreview()
        assertEquals(1, changes.get())
    }

    @Test fun mixedFavoritesShowSkippedRowsAndOfflineIdentityReview() {
        val row = """{"siteId":"huya","roomId":"123","userName":"甲"}"""
        val mixed = """[
            $row, $row, {}, ${row.replace("huya", "other")},
            {"siteId":"虎牙直播","roomId":"https://www.huya.com/124?x=example"},
            {"siteId":"bilibili","roomId":"https://b23.tv/Test123"}
        ]"""
        preview(Kind.FAVORITES, mixed, merge = true, overlay = false)
        ui {
            assertTrue(message.contains("新增 2") && message.contains("跳过 4"))
            assertTrue(message.contains("来源内重复 1") && message.contains("损坏 1"))
            assertTrue(message.contains("不支持 2") && message.contains("待确认 2"))
            assertTrue(message.contains("已规范化 1") && message.contains("来源序号 4、6"))
            assertTrue(message.contains("更正来源后再导入"))
            assertFalse(message.contains("https://") || message.contains("Test123"))
        }
        returnFromPreview()
        assertEquals(0, changes.get())
    }

    @Test fun unresolvedRowsCanBeBrowsedWithoutOfferingWrites() {
        val rows = (1..8).joinToString(prefix = "[", postfix = "]") {
            """{"siteId":"other","roomId":"$it"}"""
        }
        preview(Kind.FAVORITES, rows, merge = false, overlay = false, review = true)
        ui {
            assertTrue(message.contains("待确认 8 项"))
            assertTrue(message.contains("来源序号（前 5 项） 1、2、3、4、5"))
            assertFalse(message.contains("、6"))
            dialog.getButton(AlertDialog.BUTTON_NEUTRAL).performClick()
        }
        await {
            exchange.visibleDialog?.window?.decorView?.hasWindowFocus() == true &&
                message.contains("第 1 / 1 页") && message.endsWith("8")
        }
        ui { assertTrue(dialog.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus()) }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        await { exchange.visibleDialog?.window?.decorView?.hasWindowFocus() == true && message.contains("待确认 8 项") }
        ui { assertTrue(dialog.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus()) }
        returnFromPreview()
        assertEquals(0, changes.get())
    }

    @Test fun pagingReviewPositionsKeepsOriginalPlanUntilExplicitMerge() {
        val valid = """{"siteId":"huya","roomId":"123"}"""
        val rows = (2..44).joinToString(prefix = "[$valid,", postfix = "]") {
            """{"siteId":"other","roomId":"$it"}"""
        }
        preview(Kind.FAVORITES, rows, merge = true, overlay = false, review = true)
        val original = ui { dialog }
        ui { check(dialog.getButton(AlertDialog.BUTTON_NEUTRAL).requestFocus()) }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        await {
            exchange.visibleDialog?.window?.decorView?.hasWindowFocus() == true &&
                message.contains("第 1 / 3 页") && message.endsWith("21")
        }
        ui { assertTrue(dialog.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus()) }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_PAGE_DOWN)
        await { message.contains("第 2 / 3 页") && message.endsWith("41") }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_PAGE_DOWN)
        await { message.contains("第 3 / 3 页") && message.endsWith("42　43　44") }
        ui { assertFalse(dialog.getButton(AlertDialog.BUTTON_POSITIVE).isEnabled) }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_PAGE_UP)
        await { message.contains("第 2 / 3 页") }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        await { exchange.visibleDialog === original && original.window?.decorView?.hasWindowFocus() == true }
        ui { assertTrue(original.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus()) }
        assertEquals(0, changes.get())
        confirmMerge()
        assertEquals(1, changes.get())
    }

    @Test fun historyShowsLocalTimesAndOnlyCountsNewerConflictsAsUpdates() {
        fun history(id: Int, time: String) = """{"siteId":"huya","id":"huya_$id","roomId":"$id","updateTime":"$time"}"""
        val original = "2025-02-03T04:55:00.000001Z"
        preview(Kind.HISTORY, "[${history(1, original)},${history(2, original)}]", merge = true, overlay = true)
        ui { assertFalse(message.contains("无时区")) }
        confirmMerge()
        val rows = listOf(history(1, "2025-02-03T12:55:00.000002+08:00"),
            history(2, "2025-02-03T12:55:00+08:00"), history(3, "2025-02-03 12:45:00.1"))
        preview(Kind.HISTORY, rows.joinToString(prefix = "[", postfix = "]"), merge = true, overlay = true)
        ui {
            assertTrue(message.contains("冲突 2") && message.contains("合并更新 1"))
            assertTrue(message.contains("1 条历史无时区") && message.contains("按本地时间比较，保留原值"))
        }
        returnFromPreview()
        assertEquals(1, changes.get())
    }

    @Test fun blockedReadDoesNotOccupyDatabaseAndCancelClosesOffMain() {
        val reading = CountDownLatch(1)
        val closed = CountDownLatch(1)
        val returned = CountDownLatch(1)
        val closedOnMain = AtomicBoolean()
        val closeCount = AtomicInteger()
        val stream = object : ByteArrayInputStream("""["过期词"]""".toByteArray()) {
            override fun read(bytes: ByteArray, offset: Int, length: Int): Int {
                reading.countDown()
                check(closed.await(15, SECONDS))
                returned.countDown()
                return super.read(bytes, offset, length)
            }
            override fun close() {
                closedOnMain.set(Looper.myLooper() === Looper.getMainLooper())
                closeCount.incrementAndGet()
                closed.countDown()
            }
        }
        ui { exchange.openJson(Kind.KEYWORDS) { stream } }
        assertTrue(reading.await(5, SECONDS))
        assertTrue(words().isEmpty())
        assertEquals(1L, closed.count)
        ui { checkNotNull(exchange.visibleDialog).getButton(AlertDialog.BUTTON_NEGATIVE).performClick() }
        assertTrue(returned.await(5, SECONDS))
        assertFalse(closedOnMain.get())
        assertEquals(1, closeCount.get())
        assertTrue(words().isEmpty())
        assertNull(ui { exchange.visibleDialog })
        assertEquals(0, changes.get())
    }

    @Test fun stopCancelsOpeningAndLateResultCannotReplaceNewPreview() {
        val opening = CountDownLatch(1)
        val cancelled = CountDownLatch(1)
        val release = CountDownLatch(1)
        val closed = CountDownLatch(1)
        val late = object : ByteArrayInputStream("""["过期词"]""".toByteArray()) {
            override fun close() { closed.countDown() }
        }
        ui {
            exchange.openJson(Kind.KEYWORDS) { signal ->
                signal.setOnCancelListener { cancelled.countDown() }
                opening.countDown()
                check(release.await(20, SECONDS))
                late
            }
        }
        try {
            assertTrue(opening.await(5, SECONDS))
            ui { exchange.stop() }
            assertTrue(cancelled.await(5, SECONDS))
            assertNull(ui { exchange.visibleDialog })
            ui { exchange.openJson(Kind.KEYWORDS) { """["合成词"]""".byteInputStream() } }
            await { exchange.visibleDialog?.getButton(AlertDialog.BUTTON_POSITIVE)?.text == "确认合并" }
        } finally {
            release.countDown()
        }
        assertTrue(closed.await(5, SECONDS))
        assertTrue(words().isEmpty())
        assertEquals(0, changes.get())
        ui { checkNotNull(exchange.visibleDialog).getButton(AlertDialog.BUTTON_POSITIVE).performClick() }
        await { changes.get() == 1 }
        assertEquals(listOf("合成词"), words())
    }
}
