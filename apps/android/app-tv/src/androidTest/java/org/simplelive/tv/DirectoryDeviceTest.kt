package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.Window
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.TextView
import androidx.lifecycle.Lifecycle
import androidx.recyclerview.widget.GridLayoutManager
import androidx.recyclerview.widget.RecyclerView
import androidx.test.core.app.ActivityScenario
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.CategoryInfo
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.RoomPage

private fun sample(id: Int, site: String = "huya") =
    RoomInfo(site, id.toString(), "主播 $id", "测试直播间 $id", "", "", 0, false)

/** 只替换数据源，复用实际页面、对话框、遥控器事件和 DiffUtil。没有真实库读写或站点请求。 */
private class TestDirectory : DirectorySource {
    override var site = "huya"
    val calls = mutableListOf<DirectoryQuery>()
    val following = mutableListOf(sample(1), sample(2, "douyu"))
    val history = MutableList(49) { sample(it + 1) }
    var delayNext = false
    var deferred: ((Throwable?) -> Unit)? = null
    var delayWrites = false
    var deferredWrite: (() -> Unit)? = null
    var emptySearch = false
    var continuation = false
    val statusUpdates = mutableListOf<() -> Unit>()
    var sections = listOf(CategoryInfo("1", "A", "篮球", "运动", ""), CategoryInfo("1", "B", "放映厅", "娱乐", ""))

    override fun cancel() = Unit // 故意让过期结果仍可回调

    override fun page(query: DirectoryQuery, failed: (Throwable) -> Unit, done: (DirectoryPage) -> Unit) {
        calls.add(query)
        fun finish(error: Throwable?) {
            if (error != null) return failed(error)
            if (query.tab == Tab.HISTORY || query.tab == Tab.FOLLOW) {
                val rows = if (query.tab == Tab.HISTORY) history else following
                return done(storedPage(query.number) { page ->
                    val last = maxOf(1, (rows.size + 47) / 48)
                    val actual = minOf(last, page)
                    RoomPage(rows.drop((actual - 1) * 48).take(48), actual < last)
                })
            }
            if (continuation && query.tab == Tab.HOME && query.site == "huya") {
                val start = if (query.number == 1) 1 else 32
                val rows = List(32) { sample(it + start, query.site) }
                return done(DirectoryPage(query.number, RoomPage(rows, true)))
            }
            val rooms = if (query.tab == Tab.SEARCH && emptySearch) emptyList()
                else List(32) { sample(it + 1, query.site) }
            done(DirectoryPage(query.number, RoomPage(rooms, false)))
        }
        if (delayNext) {
            delayNext = false
            deferred = ::finish
        } else finish(null)
    }

    override fun categories(site: String, failed: (Throwable) -> Unit, done: (List<CategoryInfo>) -> Unit) {
        done(sections)
    }

    override fun status(rows: List<RoomInfo>, failed: (Throwable) -> Unit, changed: (List<RoomInfo>) -> Unit) {
        statusUpdates.add { changed(rows.map { it.copy(live = true) }) }
    }
    override fun followed(room: RoomInfo, done: (Boolean) -> Unit) = done(following.any { it.key == room.key })
    private fun written(done: () -> Unit) {
        if (delayWrites) deferredWrite = done else done()
    }

    fun finishWrite() {
        val done = checkNotNull(deferredWrite)
        deferredWrite = null
        done()
    }

    override fun follow(room: RoomInfo, enabled: Boolean, done: () -> Unit) {
        if (enabled) following.add(room) else following.removeAll { it.key == room.key }
        written(done)
    }

    override fun forget(room: RoomInfo, done: () -> Unit) {
        history.removeAll { it.key == room.key }
        written(done)
    }
}

@RunWith(AndroidJUnit4::class)
class DirectoryDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val app = inst.targetContext.applicationContext as Application
    private lateinit var callback: Application.ActivityLifecycleCallbacks
    private lateinit var scenario: ActivityScenario<MainActivity>
    private lateinit var host: MainActivity
    private val source = TestDirectory()

    private fun views(root: View = host.window.decorView): Sequence<View> = sequence {
        yield(root)
        if (root is ViewGroup) for (i in 0 until root.childCount) yieldAll(views(root.getChildAt(i)))
    }
    private val grid get() = views().filterIsInstance<RecyclerView>().single { it.adapter is RoomGrid }
    private val rooms get() = (grid.adapter as RoomGrid).currentList
    private val focused get() = (host.currentFocus as? TextView)?.text?.toString()
    private val card get() = grid.focusedChild?.let { rooms.getOrNull(grid.getChildAdapterPosition(it)) }
    private val dialog get() = host.dialogs.visibleDialog
    private fun ui(block: () -> Unit) = inst.runOnMainSync(block)
    private fun key(code: Int) = inst.sendKeyDownUpSync(code)
    private fun button(title: String) = views().filterIsInstance<TextView>().firstOrNull {
        it.isShown && it.isClickable && it.text.toString() == title
    }
    private fun icon(title: String) = views().filterIsInstance<android.widget.ImageButton>().firstOrNull {
        it.isShown && it.contentDescription == title && it.drawable != null && it.isFocusable
    }
    private fun click(title: String) = ui { checkNotNull(button(title) ?: icon(title)) { "未找到 $title" }.performClick() }

    private fun await(message: String, diagnostic: (() -> String)? = null, test: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 8_000
        while (SystemClock.elapsedRealtime() < end) {
            var ok = false
            ui { ok = test() }
            if (ok) return
            SystemClock.sleep(40)
        }
        var state = ""
        ui {
            state = "窗口焦点=${host.hasWindowFocus()} 菜单项=${dialog?.listView?.count} " +
                "菜单焦点=${dialog?.window?.decorView?.hasWindowFocus()} 卡片焦点=${grid.hasFocus()}"
            if (diagnostic != null) state += " ${diagnostic()}"
        }
        fail("$message ($state)")
    }

    @Before fun open() {
        callback = object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, state: Bundle?) {
                if (activity is MainActivity) activity.directory = source
            }
            override fun onActivityStarted(activity: Activity) = Unit
            override fun onActivityResumed(activity: Activity) = Unit
            override fun onActivityPaused(activity: Activity) = Unit
            override fun onActivityStopped(activity: Activity) = Unit
            override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) = Unit
            override fun onActivityDestroyed(activity: Activity) = Unit
        }
        app.registerActivityLifecycleCallbacks(callback)
        scenario = ActivityScenario.launch<MainActivity>(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK))
        scenario.onActivity { host = it }
        await("合成目录未完成布局") { host.hasWindowFocus() && rooms.size == 32 && grid.childCount > 0 }
    }

    @After fun close() {
        try {
            if (::scenario.isInitialized) scenario.close()
        } finally {
            if (::callback.isInitialized) app.unregisterActivityLifecycleCallbacks(callback)
        }
    }

    private fun backgroundAndResume() {
        scenario.moveToState(Lifecycle.State.CREATED)
        scenario.moveToState(Lifecycle.State.RESUMED)
        // 延迟目录结果时进度条仍在刷新。只检查原 Activity，避免等待整个消息队列空闲。
        await("恢复后已更换 Activity 或未返回前台") {
            host.lifecycle.currentState == Lifecycle.State.RESUMED && host.hasWindowFocus()
        }
    }

    private fun focusAt(position: Int) {
        ui { (grid.layoutManager as GridLayoutManager).scrollToPositionWithOffset(position, 0) }
        await("目标卡片不在视口内") {
            grid.isShown && !grid.isLayoutRequested &&
                grid.findViewHolderForAdapterPosition(position)?.itemView?.requestFocus() == true
        }
        await("卡片未完成聚焦") { card?.key == rooms[position].key && !grid.isLayoutRequested }
    }

    private fun choose(index: Int, label: String) {
        await("菜单中没有 $label") {
            val list = dialog?.listView ?: return@await false
            // 布局可以早于窗口接管按键。此时立即关闭会把下一次返回键发给正在退出的弹窗。
            list.hasWindowFocus() && list.childCount > index &&
                list.getItemAtPosition(index)?.toString()?.startsWith(label) == true
        }
        ui {
            val list = checkNotNull(dialog).listView
            list.performItemClick(list.getChildAt(index), index, list.getItemIdAtPosition(index))
        }
    }

    @Test fun retryKeepsCardAndOffsetAndLateRefreshDoesNotStealFocus() {
        focusAt(12)
        var top = 0
        ui {
            top = checkNotNull(grid.focusedChild).top
            source.delayNext = true
        }
        click("刷新")
        await("加载时没有可聚焦操作") { focused == "重新加载" && button("返回栏目") != null }
        ui { checkNotNull(source.deferred)(LiveException.Network()) }
        await("失败时没有定位重试") { focused == "重试" }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("重试未恢复原卡片与滚动位置") { card?.id == "13" && grid.focusedChild?.top == top }
        ui { source.delayNext = true }
        click("刷新")
        ui {
            checkNotNull(button("历史")).requestFocus()
            checkNotNull(source.deferred)(null)
        }
        await("请求完成后抢走了其他栏目的焦点") { grid.isShown && focused == "历史" }
    }

    @Test fun resumeKeepsTabAndRestoresFocusedHistoryCard() {
        inst.prepareRemote(host)
        click("关注")
        await("未进入关注") { grid.isShown && rooms.size == 2 }
        focusAt(1)
        key(KeyEvent.KEYCODE_BACK)
        await("没有返回关注栏目") { focused == "关注" }
        ui {
            source.following.add(sample(3))
            source.delayNext = true
        }
        backgroundAndResume()
        await("恢复加载期间抢走栏目焦点") {
            host.hasWindowFocus() && source.deferred != null && focused == "关注"
        }
        ui { checkNotNull(source.deferred)(null) }
        await("恢复后未刷新关注或焦点跳回卡片") {
            grid.isShown && !grid.isLayoutRequested && rooms.size == 3 && focused == "关注"
        }

        click("历史")
        await("未进入历史") { grid.isShown && rooms.size == 48 }
        focusAt(12)
        var top = 0
        ui {
            top = checkNotNull(grid.focusedChild).top
            source.history.subList(0, 4).clear()
        }
        backgroundAndResume()
        await("恢复后未按房间键找回历史卡片和原偏移") {
            host.hasWindowFocus() && grid.isShown && !grid.isLayoutRequested && rooms.size == 45 &&
                card?.id == "13" && grid.focusedChild?.top == top
        }
    }

    @Test fun resumeKeepsFilterFocusUntilLastFavoriteIsRemoved() {
        inst.prepareRemote(host)
        click("关注")
        val filter = "全部站点"
        await("没有关注筛选按钮") { grid.isShown && button(filter) != null }
        ui {
            check(checkNotNull(button(filter)).requestFocus())
            source.delayNext = true
        }
        backgroundAndResume()
        await("恢复加载期间丢失筛选焦点") {
            host.hasWindowFocus() && source.deferred != null && focused == filter
        }
        ui { checkNotNull(source.deferred)(null) }
        await("恢复结果未保留筛选焦点") { grid.isShown && !grid.isLayoutRequested && focused == filter }

        ui { source.following.clear() }
        backgroundAndResume()
        await("最后一项移除后没有退回工具栏刷新按钮") {
            host.hasWindowFocus() && button(filter) == null && button("重新加载") != null && focused == "刷新"
        }
    }

    @Test fun delayedRemovalKeepsNewCardAndTabFocus() {
        inst.prepareRemote(host)
        click("历史")
        await("未进入历史") { grid.isShown && rooms.size == 48 }
        focusAt(12)
        ui {
            source.delayWrites = true
            checkNotNull(grid.focusedChild).performLongClick()
        }
        choose(2, "删除此记录")
        await("未返回历史卡片") { dialog == null && host.hasWindowFocus() && source.deferredWrite != null && card?.id == "13" }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("没有移到第 15 项") { card?.id == "15" && !grid.isLayoutRequested }
        var top = 0
        ui {
            top = checkNotNull(grid.focusedChild).top
            source.finishWrite()
        }
        await("删除回调把焦点移回旧邻居") {
            grid.isShown && !grid.isLayoutRequested && rooms.none { it.id == "13" } &&
                card?.id == "15" && grid.focusedChild?.top == top
        }

        click("关注")
        await("未进入关注") { grid.isShown && rooms.size == 2 }
        focusAt(0)
        ui { checkNotNull(grid.focusedChild).performLongClick() }
        choose(1, "取消关注")
        await("未返回关注卡片") { dialog == null && host.hasWindowFocus() && source.deferredWrite != null && card?.id == "1" }
        key(KeyEvent.KEYCODE_BACK)
        await("没有返回关注栏目") { focused == "关注" }
        ui { source.finishWrite() }
        await("取消关注回调抢走栏目焦点") {
            grid.isShown && !grid.isLayoutRequested && rooms.singleOrNull()?.id == "2" && focused == "关注"
        }
    }

    @Test fun pendingReturnActionSurvivesNetworkErrorAndEmptyFavorites() {
        inst.prepareRemote(host)
        val keys = StringBuilder()
        fun ready(title: String) = button(title)?.run {
            hasWindowFocus() && !isInTouchMode && isEnabled && isLaidOut && !isLayoutRequested && width > 0 && height > 0
        } == true
        fun diagnostic(): String {
            val label = focused?.takeIf { it in listOf("推荐", "关注", "刷新", "重新加载", "返回栏目", "返回推荐") }
            return "焦点=${label ?: "其他"} 触摸=${host.window.decorView.isInTouchMode} " +
                "请求数=${source.calls.size} 等待请求=${source.delayNext} 已挂起=${source.deferred != null} " +
                "加载按钮=${button("重新加载") != null} 确认键=$keys"
        }
        fun press(title: String) {
            await("$title 尚未完成布局", ::diagnostic) { ready(title) }
            ui { check(checkNotNull(button(title)).requestFocus()) }
            await("确认前未定位 $title", ::diagnostic) { ready(title) && host.currentFocus === button(title) }
            // 保留真实按键与原窗口分发，只记录按下、松开时是否仍聚焦目标及窗口是否消费。
            lateinit var original: Window.Callback
            ui {
                keys.clear()
                original = host.window.callback
                host.window.callback = object : Window.Callback by original {
                    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                        if (event.keyCode != KeyEvent.KEYCODE_DPAD_CENTER) return original.dispatchKeyEvent(event)
                        val target = focused == title
                        val consumed = original.dispatchKeyEvent(event)
                        keys.append("[${event.action}/${event.repeatCount} 目标=$target 取消=${event.isCanceled} 消费=$consumed]")
                        return consumed
                    }
                }
            }
            try {
                key(KeyEvent.KEYCODE_DPAD_CENTER)
            } finally {
                ui { host.window.callback = original }
            }
        }
        fun selectReturn(title: String) {
            var expected = 0
            ui {
                expected = source.calls.size + 1
                source.deferred = null
                source.delayNext = true
            }
            press("刷新")
            await("刷新未发起唯一请求或加载中没有定位重新加载", ::diagnostic) {
                source.calls.size == expected && !source.delayNext && source.deferred != null &&
                    focused == "重新加载" && ready("重新加载") && ready(title)
            }
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            await("方向键未定位 $title", ::diagnostic) { focused == title }
        }

        selectReturn("返回栏目")
        ui { checkNotNull(source.deferred)(LiveException.Network()) }
        await("网络错误把返回动作改成了重试") { focused == "返回栏目" && button("重试") != null }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("应返回栏目而非重复发起请求") { focused == "推荐" && source.calls.size == 2 }

        press("关注")
        await("未进入关注", ::diagnostic) { grid.isShown && rooms.size == 2 }
        selectReturn("返回推荐")
        ui {
            source.following.clear()
            checkNotNull(source.deferred)(null)
        }
        await("空结果把返回动作改成了重新加载") {
            focused == "返回推荐" && views().filterIsInstance<TextView>().any {
                it.isShown && it.text.startsWith("还没有关注")
            }
        }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("确认没有按所选动作返回推荐") {
            source.calls.last().tab == Tab.HOME && grid.isShown && rooms.size == 32 && focused == "推荐"
        }
    }

    @Test fun searchRejectsBlankWithoutLosingResultsAndEmptySearchCanBeEdited() {
        click("搜索")
        await("未打开搜索框") { host.searchDialog?.isShowing == true }
        ui {
            val box = checkNotNull(host.searchDialog)
            val field = views(checkNotNull(box.window).decorView).filterIsInstance<EditText>().single()
            field.setText("  ")
            box.getButton(AlertDialog.BUTTON_POSITIVE).performClick()
            assertTrue(box.isShowing)
            assertNotNull(field.error)
            box.getButton(AlertDialog.BUTTON_NEUTRAL).performClick()
            assertTrue(box.isShowing)
            assertEquals(1, source.calls.size)
            source.emptySearch = true
            field.setText("  游戏  ")
            field.onEditorAction(EditorInfo.IME_ACTION_SEARCH)
        }
        await("搜索无结果后无法重新搜索") { focused == "重新加载" && button("换个关键词") != null }
        click("换个关键词")
        ui {
            val box = checkNotNull(host.searchDialog)
            val field = views(checkNotNull(box.window).decorView).filterIsInstance<EditText>().single()
            assertEquals("游戏", field.text.toString())
            field.setText("")
            box.getButton(AlertDialog.BUTTON_POSITIVE).performClick()
            assertTrue(box.isShowing)
            box.cancel()
            assertEquals("游戏", source.calls.last().keyword)
            source.emptySearch = false
        }
        click("重新加载")
        await("取消编辑后旧关键词没有保留") { card?.id == "1" && source.calls.last().keyword == "游戏" }
    }

    @Test fun headerPlacesIconsAfterClockAndUsesDesktopPlatformOrder() {
        inst.prepareRemote(host)
        ui {
            val clock = views().filterIsInstance<android.widget.TextClock>().single()
            val search = checkNotNull(icon("搜索"))
            val settings = checkNotNull(icon("设置"))
            val tabs = listOf("关注", "推荐", "分类", "历史").map { checkNotNull(button(it)) }
            assertEquals("推荐", focused)
            assertTrue(tabs[1].isSelected)
            assertTrue((tabs + listOf(clock, search, settings)).zipWithNext().all { (a, b) ->
                a.parent === b.parent && a.right <= b.left && a.width > 0
            })
            assertTrue(settings.right <= (settings.parent as View).width)
            val sites = listOf("哔哩哔哩", "斗鱼", "虎牙", "抖音").map { checkNotNull(button(it)) }
            assertTrue(sites.zipWithNext().all { (a, b) -> a.right <= b.left })
            assertTrue(sites.all { it.compoundDrawables[0] != null })
            assertNull(button("搜索"))
            assertNull(button("设置"))
        }
        repeat(3) { key(KeyEvent.KEYCODE_DPAD_RIGHT) }
        await("无法选择搜索图标") { host.currentFocus === icon("搜索") }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("设置应直接在当前窗口内显示") { dialog == null && focused == "播放与弹幕" && !grid.isShown }
        key(KeyEvent.KEYCODE_BACK)
        await("未回到原设置图标") { grid.isShown && host.currentFocus === icon("设置") }
    }

    @Test fun switchSiteRejectsLatePageAndCategoryUsesInlineGrid() {
        inst.prepareRemote(host)
        ui { source.delayNext = true }
        click("刷新")
        click("斗鱼")
        ui { checkNotNull(source.deferred)(LiveException.Network()) }
        await("旧请求覆盖了新站点") { grid.isShown && rooms.firstOrNull()?.site == "douyu" }
        click("分类")
        await("未在分类页面选中首个子分区") {
            dialog == null && focused == "篮球" && button("娱乐") != null && !grid.isShown
        }
        key(KeyEvent.KEYCODE_DPAD_LEFT)
        await("未回到当前分组") { focused == "运动" }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        await("分组没有更新右侧分区") { focused == "娱乐" && button("放映厅") != null }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("未进入右侧分区") { focused == "放映厅" }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("子分区没有进入当前站点的列表") {
            card != null && source.calls.last().let { it.category?.parentId == "B" && it.site == "douyu" }
        }
        key(KeyEvent.KEYCODE_BACK)
        await("从房间列表返回后未定位原分区") {
            dialog == null && focused == "放映厅" && button("娱乐")?.isSelected == true
        }
        key(KeyEvent.KEYCODE_BACK)
        await("未回到分类栏目") { focused == "分类" }
    }

    @Test fun filterAndUnfollowFallBackToTheRemainingCardThenEmptyPage() {
        click("关注")
        await("关注页未显示") { grid.isShown && rooms.size == 2 }
        click("全部站点")
        choose(1, "斗鱼")
        await("站点筛选未生效") { rooms.size == 1 && card?.site == "douyu" }
        ui { checkNotNull(grid.focusedChild).performLongClick() }
        choose(1, "取消关注")
        await("移除组内最后一项后未定位邻居") { card?.site == "huya" && button("全部站点") != null }
        ui { checkNotNull(grid.focusedChild).performLongClick() }
        choose(1, "取消关注")
        await("空关注页无法重新加载或返回推荐") {
            dialog == null && host.hasWindowFocus() && focused == "重新加载" &&
                button("返回推荐")?.isLaidOut == true
        }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("方向键未选中返回推荐") { focused == "返回推荐" }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("空列表返回入口无效") { grid.isShown && rooms.size == 32 && focused == "推荐" }
    }

    @Test fun removingLastCardInSiteFilterSelectsNeighborFromFullPage() {
        ui {
            source.following.clear()
            source.following.addAll((1..28).map { sample(it, if (it == 13) "douyu" else "huya") })
        }
        click("关注")
        await("未显示整页关注") { grid.isShown && rooms.size == 28 }
        click("全部站点")
        choose(1, "斗鱼")
        await("筛选没有定位第 13 项") { rooms.size == 1 && card?.id == "13" }
        ui { checkNotNull(grid.focusedChild).performLongClick() }
        choose(1, "取消关注")
        await("退出已空筛选应定位原列表中的相邻关注") {
            rooms.size == 27 && card?.id == "14" && button("全部站点") != null
        }
    }

    @Test fun continuationKeepsTheGridOnFailureAndIgnoresLateRowsAfterChangingSites() {
        inst.prepareRemote(host)
        ui { source.continuation = true }
        click("刷新")
        await("刷新未回到首张卡片") { grid.isShown && card?.id == "1" && !grid.isLayoutRequested }
        ui { source.delayNext = true }
        focusAt(28)
        await("底部未发起续载") { source.deferred != null && source.calls.last().number == 2 }
        ui {
            assertEquals(1, source.calls.count { it.number == 2 })
            checkNotNull(source.deferred)(LiveException.Network())
            source.deferred = null
            assertTrue(grid.isShown)
            assertEquals("29", card?.id)
            assertEquals(32, rooms.size)
        }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        await("重试未追加新卡片或覆盖了原焦点") {
            rooms.size == 63 && rooms.map { it.key }.distinct().size == 63 && card?.id == "29"
        }
        ui {
            assertEquals(2, source.calls.count { it.number == 2 })
            source.delayNext = true
        }
        focusAt(60)
        await("没有请求后续批次") { source.deferred != null && source.calls.last().number == 3 }
        click("斗鱼")
        await("新站点没有显示") { grid.isShown && rooms.size == 32 && rooms.all { it.site == "douyu" } }
        ui { checkNotNull(source.deferred)(null) }
        inst.waitForIdleSync()
        ui {
            assertTrue(rooms.all { it.site == "douyu" })
            assertTrue(views().filterIsInstance<TextView>().none {
                it.isShown && (it.text == "上一页" || it.text == "下一页" || it.text.startsWith("第 1 页"))
            })
        }
    }

    @Test fun lateFavoriteStatusDuringAppendKeepsTheNextBatchReachable() {
        ui {
            source.following.clear()
            source.following.addAll(List(99) { sample(it + 1) })
        }
        click("关注")
        await("首批关注未显示") { grid.isShown && rooms.size == 48 && source.statusUpdates.size == 1 }
        ui { source.delayNext = true }
        focusAt(44)
        await("没有自动加载第二批关注") { source.deferred != null }
        ui {
            // 第一次提交的 DiffUtil 回调可能被紧随其后的开播状态更新合并。
            checkNotNull(source.deferred)(null)
            source.statusUpdates.first().invoke()
        }
        await("开播状态回填丢失了新卡片或焦点") {
            rooms.size == 96 && rooms.take(48).all { it.live } && !rooms.last().live &&
                card?.id == "45" && source.statusUpdates.size == 2
        }
        focusAt(92)
        await("连续状态回填后没有继续加载") {
            rooms.size == 99 && card?.id == "93" && source.statusUpdates.size == 3
        }
        ui {
            assertEquals(listOf(1, 2, 3), source.calls.filter { it.tab == Tab.FOLLOW }.map { it.number })
        }
    }

    private fun assertGridPosition(list: RecyclerView, expected: Int) {
        await("上移后没有聚焦第 ${expected + 1} 项", {
            "焦点=${focused ?: "卡片"} 下标=${list.focusedChild?.let(list::getChildAdapterPosition)}"
        }) {
            val position = list.focusedChild?.let(list::getChildAdapterPosition)
            if (!list.hasFocus()) fail("到达首行前焦点离开网格，期望下标 $expected，实际焦点 $focused")
            position == expected && !list.isLayoutRequested
        }
    }

    @Test fun upStaysInSameColumnUntilFirstRowAfterAppending() {
        inst.prepareRemote(host)
        click("历史")
        await("首批历史未加载") { grid.isShown && rooms.size == 48 }
        focusAt(44)
        await("未加载最后一条历史") { rooms.size == 49 && !grid.isLayoutRequested }
        focusAt(48)
        lateinit var list: RecyclerView
        ui { list = grid }
        for (target in 44 downTo 0 step 4) {
            key(KeyEvent.KEYCODE_DPAD_UP)
            assertGridPosition(list, target)
        }
        await("历史首行未滚入视口") { !list.canScrollVertically(-1) && list.scrollState == RecyclerView.SCROLL_STATE_IDLE }
        key(KeyEvent.KEYCODE_DPAD_UP)
        await("首行上移应该回到工具栏", { "焦点=$focused 卡片=${card?.id}" }) {
            !grid.hasFocus() && focused == "全部站点"
        }
    }

    @Test fun repeatedUpSurvivesOffscreenRowsAndDirectionChanges() {
        inst.prepareRemote(host)
        focusAt(18)
        lateinit var list: RecyclerView
        ui { list = grid }
        val downAt = SystemClock.uptimeMillis()
        // 长按会产生多余的重复事件，到达首行后松手前应一直留在列表。
        repeat(8) { repeat ->
            inst.sendKeySync(KeyEvent(downAt, SystemClock.uptimeMillis(), KeyEvent.ACTION_DOWN,
                KeyEvent.KEYCODE_DPAD_UP, repeat))
            SystemClock.sleep(65)
        }
        inst.sendKeySync(KeyEvent(downAt, SystemClock.uptimeMillis(), KeyEvent.ACTION_UP,
            KeyEvent.KEYCODE_DPAD_UP, 0))
        assertGridPosition(list, 2)
        repeat(4) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
        assertGridPosition(list, 18)
        key(KeyEvent.KEYCODE_DPAD_UP)
        assertGridPosition(list, 14)
    }

    @Test fun categoryUpKeepsItsGroupAndColumnAcrossRecycledRows() {
        inst.prepareRemote(host)
        ui {
            source.sections = List(120) { CategoryInfo(it.toString(), "A", "分区 $it", "运动", "") } +
                CategoryInfo("0", "B", "放映厅", "娱乐", "")
        }
        click("分类")
        await("未打开长分区列表") { focused == "分区 0" }
        lateinit var list: RecyclerView
        lateinit var manager: GridLayoutManager
        var span = 0
        ui {
            list = views().filterIsInstance<RecyclerView>().single { it.adapter !is RoomGrid }
            manager = list.layoutManager as GridLayoutManager
            span = manager.spanCount
        }
        val start = span * 10 + 1
        ui { manager.scrollToPositionWithOffset(start, 0) }
        await("长分区列表目标项不可见") {
            !list.isLayoutRequested && manager.findViewByPosition(start)?.requestFocus() == true
        }
        for (target in start - span downTo 1 step span) {
            key(KeyEvent.KEYCODE_DPAD_UP)
            assertGridPosition(list, target)
        }
        ui { assertEquals("分区 1", focused) }
        await("分区首行未滚入视口") { !list.canScrollVertically(-1) && list.scrollState == RecyclerView.SCROLL_STATE_IDLE }
        key(KeyEvent.KEYCODE_DPAD_UP)
        await("首行上移没有返回平台栏", { "焦点=$focused" }) { focused in sites.values || focused == "刷新" }
    }

    @Test fun remoteLongPressDeletesLastHistoryItemAndFocusesPreviousCard() {
        click("历史")
        await("历史列表没有显示") { grid.isShown && rooms.size == 48 && button("下一页") == null }
        focusAt(44)
        await("滚动到底部未自动加载") { rooms.size == 49 && card?.id == "45" && !grid.isLayoutRequested }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        await("未连续移动到第 49 张卡片") { card?.id == "49" }
        val down = SystemClock.uptimeMillis()
        fun press(action: Int) = inst.sendKeySync(
            KeyEvent(down, SystemClock.uptimeMillis(), action, KeyEvent.KEYCODE_DPAD_CENTER, 0))
        press(KeyEvent.ACTION_DOWN)
        SystemClock.sleep(ViewConfiguration.getLongPressTimeout().toLong() + 150)
        press(KeyEvent.ACTION_UP)
        choose(2, "删除此记录")
        await("删除最后一条历史后焦点不正确") {
            rooms.size == 48 && card?.id == "48" && button("上一页") == null && button("下一页") == null
        }
        ui { assertNull(views().filterIsInstance<WatchScreen>().firstOrNull()) }
    }
}
