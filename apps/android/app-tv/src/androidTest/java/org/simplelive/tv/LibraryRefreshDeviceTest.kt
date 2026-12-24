package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import org.simplelive.bridge.Library
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.RoomPage

/** 同一个内存 SQLite 供导入、撤销、分页和 DiffUtil 使用。只跳过文件选择与外网开播检查。 */
@RunWith(AndroidJUnit4::class)
class LibraryRefreshDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val db = Library(":memory:") { error("临时列表操作失败") }
    private lateinit var host: MainActivity
    private lateinit var exchange: Exchange
    private lateinit var dav: WebDav
    private var reads = 0

    private fun <T> ui(work: () -> T): T {
        val task = FutureTask { work() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun <T> storage(work: (LiveLibrary) -> T): T {
        val results = LinkedBlockingQueue<Result<T>>()
        db.run(work, { results.add(Result.failure(it)) }) { results.add(Result.success(it)) }
        return checkNotNull(results.poll(12, TimeUnit.SECONDS)).getOrThrow()
    }

    private fun views(root: View = host.window.decorView): Sequence<View> = sequence {
        yield(root)
        if (root is ViewGroup) for (index in 0 until root.childCount) yieldAll(views(root.getChildAt(index)))
    }

    private val grid get() = views().filterIsInstance<RecyclerView>().single()
    private val rows get() = (grid.adapter as RoomGrid).currentList
    private val focused get() = grid.focusedChild?.let { rows.getOrNull(grid.getChildAdapterPosition(it)) }
    private fun button(text: String) = views().firstOrNull {
        it.isShown && it.isClickable && ((it as? TextView)?.text == text || it.contentDescription == text)
    }

    private fun await(label: String, ready: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 12_000
        do {
            if (ui(ready)) return
            SystemClock.sleep(40)
        } while (SystemClock.elapsedRealtime() < end)
        fail("$label；目录请求次数 " + ui { reads })
    }

    @Before fun open() {
        check(BuildConfig.DEBUG)
        WebDavStore.clear(inst.targetContext)
        val app = inst.targetContext.applicationContext as Application
        val callback = object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, state: Bundle?) {
                if (activity !is MainActivity) return
                val local = LiveDirectory({ db }, { error("不读取用户偏好") })
                activity.directory = object : DirectorySource by local {
                    override var site = "huya"
                    override fun page(query: DirectoryQuery, failed: (Throwable) -> Unit, done: (DirectoryPage) -> Unit) {
                        check(query.tab == Tab.HISTORY || query.tab == Tab.FOLLOW)
                        reads++
                        local.page(query, failed, done)
                    }
                    override fun status(rows: List<RoomInfo>, failed: (Throwable) -> Unit, changed: (List<RoomInfo>) -> Unit) = Unit
                }
                exchange = Exchange(activity, db, activity::libraryChanged, dialogHost = TvSyncDialogHost(activity))
                dav = WebDav(activity, db, onChanged = activity::libraryChanged, dialogHost = TvSyncDialogHost(activity))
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
        await("合成目录未就绪") { host.hasWindowFocus() && rows.size == 32 }
    }

    @After fun close() {
        WebDavStore.clear(inst.targetContext)
        ui {
            if (::exchange.isInitialized) exchange.stop()
            if (::dav.isInitialized) dav.stop()
            if (::host.isInitialized) host.finish()
        }
        db.close()
    }

    private fun data(kind: Kind, range: IntRange): ByteArray {
        val time = if (kind == Kind.HISTORY) "updateTime" else "addTime"
        return range.joinToString(prefix = "[", postfix = "]") { id ->
            """{"siteId":"huya","id":"huya_$id","roomId":"$id","userName":"合成$id","face":"","$time":"2026-01-18T12:00:00Z"}"""
        }.toByteArray()
    }

    private fun seed(kind: Kind, count: Int) {
        val added = storage { db -> db.preview(kind, data(kind, 1..count)).plan.use { db.merge(it) } }
        assertEquals(count, added)
        ui { checkNotNull(button(if (kind == Kind.HISTORY) "历史" else "关注")).performClick() }
        await("首批本机记录没有完成布局") {
            grid.isShown && !grid.isLayoutRequested && rows.size == 48 && reads == 1
        }
    }

    private fun preview(kind: Kind, range: IntRange): TvModal {
        val summary = storage { it.preview(kind, data(kind, range)) }
        ui { exchange.preview(summary) }
        await("未显示预览") { exchange.visibleDialog?.window?.decorView?.hasWindowFocus() == true }
        return ui { checkNotNull(exchange.visibleDialog as? TvModal) }
    }

    private fun accept(dialog: TvModal) {
        ui { check(checkNotNull(dialog.positiveButton).performClick()) }
        await("确认后没有回到目录") { host.hasWindowFocus() && !dialog.isShowing }
    }

    @Test fun returningFromFavoriteRestoresOffsetAndNearestVisibleCardAfterRemoval() {
        // 使用与本地演示一致的频道键，进房和退出均经过真实观看页，不访问站点。
        val favorites = MutableList(36) {
            RoomInfo("local", (it + 1).toString(), "本地关注", "测试频道", "", "", 0, true)
        }
        ui {
            val original = host.directory
            host.directory = object : DirectorySource by original {
                override fun page(query: DirectoryQuery, failed: (Throwable) -> Unit, done: (DirectoryPage) -> Unit) {
                    check(query.tab == Tab.FOLLOW && query.number == 1)
                    done(DirectoryPage(1, RoomPage(favorites.toList(), false)))
                }
            }
            check(checkNotNull(button("关注")).requestFocus())
        }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        await("本地关注未完成布局") { grid.isShown && !grid.isLayoutRequested && rows.size == 36 }
        ui { (grid.layoutManager as GridLayoutManager).scrollToPositionWithOffset(12, 24) }
        await("不能聚焦第 13 项") {
            !grid.isLayoutRequested && grid.findViewHolderForAdapterPosition(12)?.itemView?.requestFocus() == true
        }
        await("第 13 项焦点未稳定") { !grid.isLayoutRequested && focused?.id == "13" }
        val top = ui { checkNotNull(grid.focusedChild).top }

        fun visit(change: () -> Unit) {
            inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
            await("没有进入合成关注频道") { views().any { it is WatchScreen && it.isShown } }
            ui(change)
            inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        }
        visit {}
        await("未恢复同一关注及其原滚动偏移") {
            grid.isShown && !grid.isLayoutRequested && focused?.id == "13" && grid.focusedChild?.top == top
        }
        visit { favorites.removeAll { it.id in setOf("1", "2", "3", "4", "13") } }
        await("第 13 项消失后应回到第 14 项，而非旧下标对应的第 18 项") {
            grid.isShown && !grid.isLayoutRequested && rows.size == 31 &&
                focused?.id == "14" && grid.focusedChild?.top == top
        }
    }

    @Test fun cancelledPreviewAndSuccessfulMergePreserveSecondPageCardAndOffset() {
        seed(Kind.FAVORITES, 80)
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_PAGE_DOWN)
        await("未追加后续关注") { rows.size == 80 && focused?.key == rows[48].key && button("上一页") == null }
        ui { (grid.layoutManager as GridLayoutManager).scrollToPositionWithOffset(60, 24) }
        await("不能聚焦第二批的第 13 张卡片") {
            !grid.isLayoutRequested && grid.findViewHolderForAdapterPosition(60)?.itemView?.requestFocus() == true
        }
        await("第二批焦点未稳定") { !grid.isLayoutRequested && focused?.key == rows[60].key }
        val key = ui { checkNotNull(focused).key }
        val top = ui { checkNotNull(grid.focusedChild).top }
        preview(Kind.FAVORITES, 81..84)
        assertEquals(2, ui { reads })
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        await("取消预览未恢复原焦点") { exchange.visibleDialog == null && host.hasWindowFocus() && focused?.key == key }
        assertEquals(2, ui { reads })
        accept(preview(Kind.FAVORITES, 81..84))
        await("合并后未恢复第二页的同一房间和偏移") {
            grid.isShown && !grid.isLayoutRequested && rows.size == 84 && button("上一页") == null &&
                focused?.key == key && grid.focusedChild?.top == top
        }
        assertEquals(4, ui { reads })
    }

    @Test fun undoFromBackupMenuClampsEmptyLastHistoryPageWithoutRefreshingOnCancel() {
        seed(Kind.HISTORY, 48)
        accept(preview(Kind.HISTORY, 49..49))
        await("新增历史后没有更新目录") { grid.isShown && !grid.isLayoutRequested && button("下一页") == null && reads == 2 }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_PAGE_DOWN)
        await("第二页没有聚焦唯一记录") { rows.size == 49 && focused?.key == rows.last().key && reads == 3 }
        fun undo(): TvModal {
            ui { dav.menu() }
            await("备份菜单未显示") { (dav.visibleDialog as? TvModal)?.choiceCount == 3 }
            ui {
                val modal = checkNotNull(dav.visibleDialog as? TvModal)
                check(modal.clickChoice(2))
            }
            await("未出现撤销确认") {
                val dialog = dav.visibleDialog as? TvModal
                dialog?.window?.decorView?.hasWindowFocus() == true &&
                    dialog.positiveButton?.text?.toString() == "撤销"
            }
            return ui { checkNotNull(dav.visibleDialog as? TvModal) }
        }
        undo()
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        await("取消撤销后焦点丢失") { dav.visibleDialog == null && host.hasWindowFocus() && rows.size == 49 && focused?.key == rows.last().key }
        assertEquals(3, ui { reads })
        accept(undo())
        await("撤销后没有回到上一页最后一张卡片") {
            rows.size == 48 && focused?.key == rows.last().key && button("上一页") == null && button("下一页") == null
        }
        assertEquals(4, ui { reads })
    }

    @Test fun unrelatedImportAndStalePlanDoNotRefreshOrMoveTabFocus() {
        seed(Kind.FAVORITES, 48)
        ui { check(checkNotNull(button("设置")).requestFocus()) }
        accept(preview(Kind.HISTORY, 1..2))
        storage { it.rooms(true, 1) }.also { assertEquals(2, it.rooms.size) }
        assertEquals(1, ui { reads })
        val stale = preview(Kind.FAVORITES, 49..49)
        storage { it.saveKeywords("""["合成"]""".toByteArray()) }
        accept(stale)
        assertFalse(storage { it.rooms(false, 1).hasMore })
        assertEquals(1, ui { reads })
        accept(preview(Kind.FAVORITES, 49..49))
        await("被动刷新不应把设置行的焦点移入网格") {
            grid.isShown && button("下一页") == null && button("设置")?.hasFocus() == true && reads == 2
        }
    }
}
