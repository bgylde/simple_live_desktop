package org.simplelive.tv

import android.app.AlertDialog
import android.app.Instrumentation
import android.content.Intent
import android.graphics.Rect
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.ScrollView
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.DouyinLoginFrame
import org.simplelive.bridge.Library
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.OverlayLoad
import org.simplelive.danmaku.availableOverlayFps
import org.simplelive.player.Backend
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackState

/** 平板转译抽测与 TV 使用相同的方向键起点。触摸模式下系统会先吞掉一次方向键。 */
internal fun Instrumentation.prepareRemote(host: MainActivity) {
    var touchMode = false
    runOnMainSync { touchMode = host.window.decorView.isInTouchMode }
    if (touchMode) {
        setInTouchMode(false)
        waitForIdleSync()
    }
}

/** 只记录测试确认键的分发状态，不读焦点文案。单次发键，不重发或更改长按阈值。 */
internal fun Instrumentation.pressWatchCenter(activity: MainActivity, barVisible: () -> Boolean): String {
    val dispatch = StringBuilder()
    lateinit var originalCallback: android.view.Window.Callback
    runOnMainSync {
        originalCallback = activity.window.callback
        activity.window.callback = object : android.view.Window.Callback by originalCallback {
            override fun dispatchKeyEvent(event: KeyEvent): Boolean {
                val consumed = originalCallback.dispatchKeyEvent(event)
                if (event.keyCode == KeyEvent.KEYCODE_DPAD_CENTER) {
                    dispatch.append(" 事件=").append(event.action).append('/').append(event.repeatCount)
                        .append(" 持续=").append(event.eventTime - event.downTime)
                        .append(" 等待=").append(SystemClock.uptimeMillis() - event.eventTime)
                        .append(" 窗口=").append(activity.hasWindowFocus())
                        .append(" 取消=").append(event.isCanceled).append(" 处理=").append(consumed)
                        .append(" 控制栏=").append(barVisible())
                        .append(" 触摸=").append(activity.window.decorView.isInTouchMode)
                        .append(" 焦点=").append(activity.currentFocus?.javaClass?.simpleName)
                }
                return consumed
            }
        }
    }
    val press = SystemClock.uptimeMillis()
    try {
        sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
    } finally {
        runOnMainSync { activity.window.callback = originalCallback }
    }
    val elapsed = SystemClock.uptimeMillis() - press
    val detail = "确认键发送耗时 $elapsed ms$dispatch"
    sendStatus(0, android.os.Bundle().apply { putString("stream", "\nSLTVKEY $detail\n") })
    return detail
}

@RunWith(AndroidJUnit4::class)
class TvFlowTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val context = inst.targetContext

    private fun await(reason: String = "未在规定时间内进入预期界面", timeout: Long = 18000, condition: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + timeout
        while (SystemClock.elapsedRealtime() < end) {
            var success = false
            inst.runOnMainSync { success = condition() }
            if (success) return
            SystemClock.sleep(100)
        }
        fail(reason)
    }

    private fun children(root: View): Sequence<View> = sequence {
        yield(root)
        if (root is ViewGroup) for (i in 0 until root.childCount) yieldAll(children(root.getChildAt(i)))
    }

    private fun key(code: Int) = inst.sendKeyDownUpSync(code)

    private fun TvDialogs.focused(label: String): Boolean = visibleDialog?.let {
        it.window?.decorView?.hasWindowFocus() == true &&
            it.focusedChoiceLabel()?.startsWith(label) == true
    } == true

    private fun TvDialogs.moveTo(label: String) {
        var steps = -1
        inst.runOnMainSync {
            val modal = checkNotNull(visibleDialog)
            val index = (0 until modal.choiceCount).indexOfFirst { modal.choiceLabel(it)?.startsWith(label) == true }
            check(index >= 0) { "未找到 $label" }
            steps = index - modal.focusedChoiceIndex().coerceAtLeast(0)
        }
        repeat(kotlin.math.abs(steps)) { key(if (steps > 0) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP) }
        await("焦点未移至 $label") { focused(label) }
    }

    private inner class Directory(val activity: MainActivity) {
        private val views get() = children(activity.window.decorView)
        val grid get() = views.filterIsInstance<RecyclerView>().single { it.adapter is RoomGrid }
        fun visible(value: String) = views.filterIsInstance<TextView>().any { it.isShown && value in it.text }
        val panel get() = views.filterIsInstance<SettingsPanel>().singleOrNull()

        private fun View.setting() = (this as? TextView)?.text?.toString()
            ?: contentDescription?.toString()?.substringBefore('　')

        fun focusedSetting(label: String): Boolean {
            val focus = panel?.findFocus() ?: return false
            return activity.dialogs.visibleDialog == null && activity.hasWindowFocus() &&
                focus.setting() == label && focus.getGlobalVisibleRect(Rect())
        }

        /** 沿当前栏逐项按方向键，包含滚动后才会出现的设置项。 */
        fun moveSetting(label: String) {
            var steps = 0
            inst.runOnMainSync {
                val current = checkNotNull(panel?.findFocus())
                val column = current.parent as ViewGroup
                val index = (0 until column.childCount).first { column.getChildAt(it).setting() == label }
                steps = index - column.indexOfChild(current)
            }
            repeat(kotlin.math.abs(steps)) { key(if (steps > 0) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP) }
            await("焦点未移至设置项 $label") { focusedSetting(label) }
        }

        var departure: PlaybackState? = null
            private set

        private fun playback(): PlaybackState {
            val screen = views.filterIsInstance<WatchScreen>().single()
            val player = WatchScreen::class.java.getDeclaredField("player").apply { isAccessible = true }.get(screen)
            return LivePlayer::class.java.getDeclaredField("state").apply { isAccessible = true }
                .get(player) as PlaybackState
        }

        // 列表返回用例刻意保留准备中退出的路径，不等待首帧或清理完成。
        fun leaving(ready: Boolean): Boolean {
            if (!ready) return false
            departure = playback()
            return true
        }

        fun awaitChannel(session: Long) {
            await("频道未出画") {
                val current = playback()
                departure = current
                current.session != session || current.phase == Phase.FAILED ||
                    (current.phase == Phase.PLAYING && current.frames.firstCallbackMs != null)
            }
            val current = checkNotNull(departure)
            assertEquals(current.progressSummary(), session, current.session)
            assertEquals(current.progressSummary(), Phase.PLAYING, current.phase)
        }

        fun focusedId(): Int? {
            val current = grid
            val child = current.focusedChild ?: return null
            return (current.adapter as RoomGrid).currentList
                .getOrNull(current.getChildAdapterPosition(child))?.id?.toInt()
        }
    }

    /** 同一套目录、播放和按键处理，输入取自调试包的本地样本。 */
    private fun withDirectory(body: Directory.() -> Unit) {
        val host = inst.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        val directory = Directory(host)
        try {
            with(directory) {
                await("本地频道没有完成布局") { visible("本地频道 1") && host.hasWindowFocus() }
                inst.prepareRemote(host)
                await("默认焦点没有落在推荐栏目") { (host.currentFocus as? TextView)?.text == "推荐" }
                key(KeyEvent.KEYCODE_DPAD_DOWN)
                key(KeyEvent.KEYCODE_DPAD_DOWN)
                await("方向键无法进入频道列表") { focusedId() != null }
                body()
            }
        } finally {
            inst.runOnMainSync { host.finish() }
            directory.departure?.let {
                inst.sendStatus(0, android.os.Bundle().apply { putString("stream", "\nSLTVEXIT ${it.progressSummary()}\n") })
            }
        }
    }

    @Test fun settingsActionsKeepDirectoryFocusWithoutRadioSelection() = withDirectory {
        var origin: Int? = null
        inst.runOnMainSync { origin = focusedId() }
        key(KeyEvent.KEYCODE_MENU)
        await("设置未选中首个操作") { focusedSetting("播放与弹幕") && visible("显示弹幕") }
        inst.runOnMainSync {
            assertFalse(grid.isShown)
            assertFalse(children(checkNotNull(panel)).any { it is android.widget.Checkable })
        }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("右方向键未进入播放偏好") { focusedSetting("显示弹幕") }
        key(KeyEvent.KEYCODE_DPAD_LEFT)
        await("左方向键未回到原分组") { focusedSetting("播放与弹幕") }
        repeat(2) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
        await("无法选择同步与备份") { focusedSetting("同步与备份") && visible("前往同步栏目") }
        repeat(3) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
        await("无法选择旧版迁移") { focusedSetting("从旧版 TV 迁移") && visible("检查旧版数据") }
        key(KeyEvent.KEYCODE_MENU)
        await("关闭设置后未保留卡片焦点") {
            panel == null && activity.dialogs.visibleDialog == null && activity.hasWindowFocus() && origin == focusedId()
        }
    }

    @Test fun accountSyncAndBackupReturnToTheirSettingsRow() = withDirectory {
        val dialogs = activity.dialogs
        var origin: Int? = null
        inst.runOnMainSync { origin = focusedId() }
        key(KeyEvent.KEYCODE_MENU)
        await { focusedSetting("播放与弹幕") }
        moveSetting("账号")
        await("账号未直接内嵌展示 4 个平台") {
            dialogs.visibleDialog == null && visible("哔哩哔哩") && visible("斗鱼") && visible("虎牙") && visible("抖音")
        }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("未进入账号平台列表") {
            dialogs.visibleDialog == null && panel?.findFocus()?.tag == "site_bilibili"
        }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("未进入哔哩哔哩账号详情") {
            visible("哔哩哔哩账号") && visible("扫码登录")
        }
        key(KeyEvent.KEYCODE_BACK)
        await("返回未回到平台列表") { panel?.findFocus()?.tag == "site_bilibili" }
        for ((keyCode, name) in listOf(KeyEvent.KEYCODE_DPAD_RIGHT to "斗鱼", KeyEvent.KEYCODE_DPAD_DOWN to "虎牙")) {
            key(keyCode)
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await("${name}账号未提供原生扫码") {
                visible("${name}账号") && visible("扫码登录")
            }
            key(KeyEvent.KEYCODE_BACK)
            await("账号详情返回后未还原平台列表") { panel?.findFocus()?.tag == "site_bilibili" }
        }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("未进入抖音扫码入口") { visible("抖音账号") && visible("扫码登录") }
        if (InstrumentationRegistry.getArguments().getString("guestNetwork") == "true") {
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await("抖音扫码弹窗未获得焦点") {
                val modal = dialogs.visibleDialog as? DouyinQrModal ?: return@await false
                (modal.currentFocus as? TextView)?.text == "刷新二维码"
            }
            await("未显示抖音扫码区", timeout = 65_000) {
                val root = dialogs.visibleDialog?.window?.decorView ?: return@await false
                val frame = children(root).filterIsInstance<DouyinLoginFrame>().singleOrNull()
                frame?.mode == DouyinLoginFrame.Mode.QR && frame.isShown && frame.height > 0
            }
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            await("无法聚焦展开按钮") { (dialogs.visibleDialog?.currentFocus as? TextView)?.text == "展开完整页面" }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await("未显示完整页面") { dialogs.visibleDialog?.titleView?.text == "请在抖音官方页面完成验证" }
            key(KeyEvent.KEYCODE_BACK)
            await("关闭扫码未回到抖音详情") { dialogs.visibleDialog == null && visible("抖音账号") }
        }
        key(KeyEvent.KEYCODE_BACK)
        await("抖音详情返回后未还原平台列表") { panel?.findFocus()?.tag == "site_bilibili" }
        key(KeyEvent.KEYCODE_BACK)
        await("未回到账号分组") { focusedSetting("账号") }
        key(KeyEvent.KEYCODE_BACK)
        await("关闭设置未回到原频道") {
            dialogs.visibleDialog == null && activity.hasWindowFocus() && origin == focusedId()
        }
    }

    @Test fun helpAndAboutRestoreSettingsRowThenOriginalChannel() = withDirectory {
        val dialogs = activity.dialogs
        var initial: Int? = null
        inst.runOnMainSync { initial = focusedId() }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        await("未移到下一行频道") { focusedId() != null && focusedId() != initial }
        var origin: Int? = null
        inst.runOnMainSync { origin = focusedId() }

        fun verify(row: String, text: String, dismiss: Int, exit: Int) {
            key(KeyEvent.KEYCODE_MENU)
            await("设置未打开") { focusedSetting("播放与弹幕") }
            moveSetting(row)
            fun reading() = children(checkNotNull(panel)).filterIsInstance<TextView>().any {
                text in it.text && it.getGlobalVisibleRect(Rect())
            }
            await("$row 内容未直接显示") { focusedSetting(row) && reading() }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await("未聚焦 $row 详情") {
                dialogs.visibleDialog == null && panel?.findFocus() is ScrollView && reading()
            }
            key(dismiss)
            await("未返回原设置行 $row") { focusedSetting(row) && reading() }
            key(exit)
            await("关闭设置后未恢复原频道") {
                panel == null && dialogs.visibleDialog == null && activity.hasWindowFocus() && focusedId() == origin
            }
        }
        verify("遥控器帮助", "按确认键观看", KeyEvent.KEYCODE_BACK, KeyEvent.KEYCODE_MENU)
        verify("关于 Simple Live", BuildConfig.VERSION_NAME, KeyEvent.KEYCODE_MENU, KeyEvent.KEYCODE_BACK)
        verify("遥控器帮助", "长按确认键切换弹幕", KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_BACK)
        verify("关于 Simple Live", "GPL-3.0-only", KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_MENU)
    }

    @Test fun nestedSettingsBackAndMenuRestoreEachRowThenDirectory() = withDirectory {
        val dialogs = activity.dialogs
        var origin: Int? = null
        inst.runOnMainSync { origin = focusedId() }
        key(KeyEvent.KEYCODE_MENU)
        await { focusedSetting("播放与弹幕") }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await { focusedSetting("显示弹幕") }
        moveSetting("弹幕刷新率")
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await {
            dialogs.visibleDialog?.let {
                it.window?.decorView?.hasWindowFocus() == true && it.choiceLabel(0)?.startsWith("自动") == true
            } == true
        }
        key(KeyEvent.KEYCODE_MENU)
        await("菜单键没回到原刷新率行") { focusedSetting("弹幕刷新率") }
        moveSetting("播放器")
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await { dialogs.visibleDialog?.let { it.window?.decorView?.hasWindowFocus() == true && it.choiceCount == 3 } == true }
        key(KeyEvent.KEYCODE_BACK)
        await("返回键没回到播放器行") { focusedSetting("播放器") }
        key(KeyEvent.KEYCODE_MENU)
        await("播放偏好没有返回设置主页") { focusedSetting("播放与弹幕") }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("再次进入没有恢复偏好行") { focusedSetting("播放器") }
        key(KeyEvent.KEYCODE_BACK)
        await("返回键没回到原分组") { focusedSetting("播放与弹幕") }
        key(KeyEvent.KEYCODE_BACK)
        await { activity.hasWindowFocus() && focusedId() == origin && dialogs.visibleDialog == null }
    }

    @Test fun playbackDefaultsMatchMenusAndRespectSavedChoices() = withDirectory {
        val name = "test-playback-defaults-${System.nanoTime()}"
        val data = context.getSharedPreferences(name, 0)
        val library = Library(":memory:") { throw it }
        val dialogs = activity.dialogs
        try {
            lateinit var prefs: Preferences
            inst.runOnMainSync {
                prefs = Preferences(activity, library, data)
                prefs.menu(dialogs = dialogs)
            }
            assertEquals(Backend.MEDIA_CODEC, prefs.backend)
            assertEquals(DanmakuStyle.FPS_AUTO, prefs.style(emptyList()).fps)
            await { dialogs.focused("显示弹幕") }
            dialogs.moveTo("播放器　MediaCodec")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { dialogs.focused("MediaCodec") }
            key(KeyEvent.KEYCODE_BACK)
            await { dialogs.focused("播放器") }
            dialogs.moveTo("弹幕刷新率　自动")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { dialogs.focused("自动 · 跟随屏幕刷新率") }
            inst.runOnMainSync {
                val modal = checkNotNull(dialogs.visibleDialog)
                val labels = (1 until modal.choiceCount).map { modal.choiceLabel(it).orEmpty() }
                assertEquals(availableOverlayFps(activity.window.decorView.display).map { "$it FPS" }, labels)
                assertTrue(labels.containsAll(listOf("20 FPS", "30 FPS", "60 FPS")))
            }
            assertTrue(data.all.isEmpty())
            dialogs.moveTo("30 FPS")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { dialogs.visibleDialog == null && activity.hasWindowFocus() }
            assertEquals(30, prefs.style(emptyList()).fps)
            data.edit().putBoolean("codec", false).apply()
            assertEquals(Backend.MEDIA3, prefs.backend)
            data.edit().putBoolean("rustFlv", true).putInt("fps", 20).apply()
            assertEquals(Backend.RUST_FLV, prefs.backend)
            assertEquals(20, prefs.style(emptyList()).fps)
        } finally {
            library.close()
            context.clearTestPreferences(name)
        }
    }

    @Test fun savedHighRefreshRateSurvivesDisplayChangesAndCanSwitchBackToAuto() = withDirectory {
        val name = "test-refresh-${System.nanoTime()}"
        val data = context.getSharedPreferences(name, 0)
        val library = Library(":memory:") { throw it }
        val dialogs = activity.dialogs
        fun select(current: String, next: String) {
            inst.runOnMainSync { Preferences(activity, library, data).menu(dialogs = dialogs) }
            await { dialogs.focused("显示弹幕") }
            dialogs.moveTo("弹幕刷新率　$current")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { dialogs.focused(current) }
            dialogs.moveTo(next)
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { dialogs.visibleDialog == null && activity.hasWindowFocus() }
        }
        try {
            data.edit().putInt("fps", 144).putBoolean("adaptiveOverlay", false).apply()
            select("144 FPS", "自动")
            assertEquals(DanmakuStyle.FPS_AUTO, data.getInt("fps", -1))
            select("自动", "60 FPS")
            assertEquals(60, data.getInt("fps", -1))
            inst.runOnMainSync {
                val prefs = Preferences(activity, library, data)
                assertEquals(60, prefs.style(emptyList()).fps)
                assertFalse(prefs.adaptiveOverlay)
            }
        } finally {
            library.close()
            context.clearTestPreferences(name)
        }
    }

    @Test fun adaptiveSettingPersistsSeparatelyFromStyleAndIsHiddenInDemo() = withDirectory {
        val name = "test-power-${System.nanoTime()}"
        val data = context.getSharedPreferences(name, 0)
        val dialogs = activity.dialogs
        val library = Library(activity.cacheDir.resolve("$name.db").path) { throw it }
        try {
            inst.runOnMainSync {
                val prefs = Preferences(activity, library, data)
                assertTrue(prefs.adaptiveOverlay)
                prefs.menu(dialogs = dialogs)
            }
            await { dialogs.focused("显示弹幕") }
            dialogs.moveTo("弹幕自适应节能　开")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { activity.hasWindowFocus() && dialogs.visibleDialog == null }
            inst.runOnMainSync {
                val prefs = Preferences(activity, library, data)
                assertFalse(prefs.adaptiveOverlay)
                assertEquals(mapOf("adaptiveOverlay" to false), data.all)
                prefs.menu(demo = true, dialogs = dialogs)
            }
            await { dialogs.focused("显示弹幕") }
            inst.runOnMainSync {
                val modal = checkNotNull(dialogs.visibleDialog)
                assertFalse((0 until modal.choiceCount).any { modal.choiceLabel(it).orEmpty().contains("自适应") })
            }
            key(KeyEvent.KEYCODE_BACK)
            await { activity.hasWindowFocus() }
        } finally {
            library.close()
            context.clearTestPreferences(name)
        }
    }

    @Test fun cancellingThenSavingAnEmptyWordListKeepsPatternsAndSupportsUndo() = withDirectory {
        val name = "test-keywords-${System.nanoTime()}"
        val data = context.getSharedPreferences(name, 0)
        val dialogs = activity.dialogs
        val library = Library(":memory:") { throw it }
        val original = listOf("离线样例")
        val patterns = setOf("^规则$")
        var changes = 0
        fun stored(undo: Boolean = false): List<String> = library.awaitStorage {
            if (undo) check(it.undo() == 1)
            it.keywords()
        }
        fun clear(positive: Boolean) {
            dialogs.moveTo("编辑屏蔽词")
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await("未读取原词表") {
                val view = dialogs.visibleDialog?.window?.decorView ?: return@await false
                children(view).filterIsInstance<TextView>().any { it.isShown && it.text == original.single() }
            }
            inst.runOnMainSync {
                val modal = checkNotNull(dialogs.visibleDialog)
                checkNotNull(modal.neutralButton).performClick()
                checkNotNull(if (positive) modal.positiveButton else modal.negativeButton).performClick()
            }
        }
        try {
            data.edit().putStringSet("patterns", patterns).apply()
            library.run({ it.saveKeywords(org.json.JSONArray(original).toString().toByteArray()) })
            assertEquals(original, stored())
            inst.runOnMainSync {
                Preferences(activity, library, data).menu(dialogs = dialogs) { changes++ }
            }
            await { dialogs.focused("显示弹幕") }
            clear(positive = false)
            await("取消后未恢复原行") { dialogs.focused("编辑屏蔽词") && changes == 0 }
            assertEquals(original, stored())
            clear(positive = true)
            await("清空普通词后未通知播放页") { dialogs.visibleDialog == null && changes == 1 }
            assertTrue(stored().isEmpty())
            assertEquals(original, stored(undo = true))
            assertEquals(patterns, data.getStringSet("patterns", emptySet()))
        } finally {
            library.close()
            context.clearTestPreferences(name)
        }
    }

    @Test fun returnsToSameCardAndViewportAndPages() = withDirectory {
        repeat(4) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
        await("长列表未完成滚动") {
            (focusedId() ?: 0) > 16 && grid.scrollState == RecyclerView.SCROLL_STATE_IDLE
        }
        var id = 0
        var top = 0
        inst.runOnMainSync {
            id = checkNotNull(focusedId())
            top = checkNotNull(grid.focusedChild).top
        }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("打开本地频道失败") { leaving(visible("会话 1 · 尝试")) }
        key(KeyEvent.KEYCODE_BACK)
        await("返回后卡片或滚动位置改变") { focusedId() == id && grid.focusedChild?.top == top }
        key(KeyEvent.KEYCODE_PAGE_DOWN)
        await("翻页未定位首张卡片") { focusedId() == 33 }
        key(KeyEvent.KEYCODE_PAGE_UP)
        await("上一页未定位首张卡片") { focusedId() == 1 }
        key(KeyEvent.KEYCODE_BACK)
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("刷新按钮不可达") { (activity.currentFocus as? TextView)?.text == "刷新" }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("列表更新后未按频道键恢复焦点") {
            focusedId() == 1 && grid.getChildAdapterPosition(checkNotNull(grid.focusedChild)) == 31
        }
    }

    @Test fun quickReturnRestoresFocusAndNextRoomRendersWithoutRetry() = withDirectory {
        var origin = 0
        inst.runOnMainSync { origin = checkNotNull(focusedId()) }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        lateinit var old: WatchScreen
        await("首个频道未开始准备") {
            if (!visible("会话 1 · 尝试 1")) return@await false
            old = children(activity.window.decorView).filterIsInstance<WatchScreen>().single()
            true
        }
        key(KeyEvent.KEYCODE_BACK)
        await("返回后遥控器焦点未恢复") { focusedId() == origin && !old.hasFocus() }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("无法选择下一张卡片") { focusedId()?.let { it != origin } == true }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("未打开下一个频道") { visible("会话 1 · 尝试") }
        awaitChannel(1L)
        assertEquals(1, checkNotNull(departure).attempt)
        await("旧窗口未释放或仍在接管操作") {
            !old.isAttachedToWindow && activity.currentFocus is WatchScreen && activity.currentFocus !== old
        }
    }

    @Test fun mediaKeysWorkWithFocusedControlsAndStopRestoresChannel() = withDirectory {
        var origin = 0
        inst.runOnMainSync { origin = checkNotNull(focusedId()) }
        fun focused() = (activity.currentFocus as? TextView)?.text?.toString()
        fun playing() = visible("首帧提交") && !visible("回调 —") && !visible("已暂停")
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("本地频道尚未出画") { activity.currentFocus is WatchScreen && playing() }
        val detail = inst.pressWatchCenter(activity) { visible("定时") }
        await("控制栏未获得焦点，$detail") { focused() == "暂停" }
        key(KeyEvent.KEYCODE_MEDIA_PAUSE)
        await("媒体暂停后控制栏未更新") { visible("已暂停") && focused() == "继续" }
        key(KeyEvent.KEYCODE_MEDIA_PLAY)
        await("媒体播放后控制栏未更新") { playing() && focused() == "暂停" }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        await("方向键未移到弹幕开关") { focused()?.contains("弹幕") == true }

        // 等暂停生效后再送重复按下，避免第二次切换被异步状态变更掩盖。
        val start = SystemClock.uptimeMillis()
        fun toggle(action: Int, repeat: Int = 0) = inst.runOnMainSync {
            val event = KeyEvent(start, SystemClock.uptimeMillis(), action, KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE, repeat)
            assertTrue(activity.dispatchKeyEvent(event))
        }
        toggle(KeyEvent.ACTION_DOWN)
        await("切换暂停时丢失当前按钮焦点") { visible("已暂停") && focused()?.contains("弹幕") == true }
        toggle(KeyEvent.ACTION_DOWN, 1)
        toggle(KeyEvent.ACTION_UP)
        key(KeyEvent.KEYCODE_DPAD_LEFT)
        await("重复事件误恢复播放或抢走焦点") { visible("已暂停") && focused() == "继续" }
        key(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)
        await("切换键无法恢复播放") { leaving(playing() && focused() == "暂停") }
        key(KeyEvent.KEYCODE_MEDIA_STOP)
        await("媒体停止后没有返回原频道") { activity.hasWindowFocus() && focusedId() == origin }
    }

    @Test fun longChannelRepeatOpensOnlyFinalSelection() = withDirectory {
        var initial = 0
        inst.runOnMainSync { initial = checkNotNull(focusedId()) }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("未取得首个会话") { visible("会话 1 · 尝试") }
        val downAt = SystemClock.uptimeMillis()
        fun press(action: Int, repeat: Int = 0) {
            inst.sendKeySync(KeyEvent(downAt, SystemClock.uptimeMillis(), action, KeyEvent.KEYCODE_DPAD_DOWN, repeat))
        }
        press(KeyEvent.ACTION_DOWN)
        // 首次连发通常晚于合并窗口，按下时提前启动会错误地创建第二个会话。
        SystemClock.sleep(550)
        press(KeyEvent.ACTION_DOWN, 1)
        SystemClock.sleep(350)
        inst.runOnMainSync {
            assertTrue(visible("即将切换到"))
            assertFalse(visible("会话 2 · 尝试"))
        }
        press(KeyEvent.ACTION_UP)
        await("松键后没有唯一一次切台") { visible("会话 2 · 尝试") && !visible("即将切换到") }
        // 失败时确认键可能触发重试，先验证第二个会话确实出画。
        awaitChannel(2L)
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("没有打开最终选定的频道") { visible("本地频道 ${initial + 2}") }
        awaitChannel(2L)
    }

    @Test fun qualityMemoryIsOptInAndIsolatedBySite() {
        val file = "instrumentation-quality-test"
        context.clearTestPreferences(file)
        val data = context.getSharedPreferences(file, 0)
        val quality = QualityMemory(data)
        try {
            quality.remember("huya", "2000")
            assertNull(quality.read("huya"))
            quality.enabled = true
            quality.remember("huya", "2000")
            quality.remember("douyu", "4")
            quality.remember("huya", "invalid/query?name")
            assertEquals("2000", QualityMemory(data).read("huya"))
            assertEquals("4", quality.read("douyu"))
            assertNull(quality.read("douyin"))
            quality.enabled = false
            quality.enabled = true
            assertNull(quality.read("huya"))
        } finally {
            context.clearTestPreferences(file)
        }
    }

    @Test fun remoteOperatesVideoAndReturnsFocusToControls() {
        val activity = inst.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK).putExtra("demo", "flv")) as MainActivity
        fun visible(value: String) = children(activity.window.decorView)
            .filterIsInstance<TextView>().any { it.isShown && value in it.text }
        try {
            await("首帧或播放窗口尚未就绪") {
                activity.hasWindowFocus() && visible("首帧") && !visible("正在连接") && !visible("正在缓冲")
            }
            inst.prepareRemote(activity)
            await("播放页未接管遥控器焦点") { activity.hasWindowFocus() && activity.currentFocus is WatchScreen }
            val detail = inst.pressWatchCenter(activity) { visible("定时") }
            await("首帧后未选中暂停，$detail") {
                (activity.currentFocus as? TextView)?.text == "暂停"
            }
            inst.runOnMainSync {
                val screen = children(activity.window.decorView).filterIsInstance<WatchScreen>().single()
                val original = activity.currentFocus
                screen.applyOverlayLoad(OverlayLoad.REDUCED)
                assertTrue(visible("已减少弹幕特效与密度"))
                assertSame(original, activity.currentFocus)
                screen.applyOverlayLoad(OverlayLoad.SAVING)
                assertTrue(visible("可手动调低画质"))
                assertFalse(visible("已减少弹幕特效与密度"))
                assertSame(original, activity.currentFocus)
                screen.applyOverlayLoad(OverlayLoad.NORMAL)
                assertFalse(visible("可手动调低画质"))
                assertSame(original, activity.currentFocus)
            }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { visible("已暂停") }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { (activity.currentFocus as? TextView)?.text == "继续" }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { !visible("已暂停") && !visible("正在连接") && visible("首帧") }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { visible("定时") }
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            await { (activity.currentFocus as? TextView)?.text?.contains("弹幕") == true }
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            await("无法选择播放设置") { (activity.currentFocus as? TextView)?.text == "设置" }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            lateinit var drawers: WatchDrawerHost
            await {
                drawers = children(activity.window.decorView).filterIsInstance<WatchScreen>().single().drawers
                drawers.isOpen && drawers.focusedItemLabel()?.startsWith("显示弹幕") == true
            }
            inst.runOnMainSync { drawers.moveFocusTo("弹幕速度") }
            await { drawers.focusedItemLabel()?.startsWith("弹幕速度") == true }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await { drawers.isOpen && drawers.currentTitle == "弹幕速度" && drawers.itemCount == 6 }
            key(KeyEvent.KEYCODE_BACK)
            await("取消速度设置后未回到原设置项") { drawers.focusedItemLabel()?.startsWith("弹幕速度") == true }
            key(KeyEvent.KEYCODE_BACK)
            await("取消设置后应回到原按钮") {
                !drawers.isOpen && activity.hasWindowFocus() && (activity.currentFocus as? TextView)?.text == "设置"
            }
            key(KeyEvent.KEYCODE_BACK)
            await { !visible("定时") }
            assertFalse(activity.isFinishing)
            key(KeyEvent.KEYCODE_MENU)
            await("菜单键未打开右侧设置抽屉") { drawers.isOpen && drawers.side == WatchDrawerHost.Side.RIGHT }
            key(KeyEvent.KEYCODE_MENU)
            await("菜单键未关闭右侧设置抽屉") { !drawers.isOpen && activity.hasWindowFocus() }
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            await("右键未打开右侧设置抽屉") { drawers.isOpen && drawers.side == WatchDrawerHost.Side.RIGHT }
            inst.runOnMainSync {
                children(activity.window.decorView).filterIsInstance<WatchScreen>().single().close()
            }
            await { !drawers.isOpen && activity.hasWindowFocus() }
        } finally {
            inst.runOnMainSync { activity.finish() }
        }
    }
}
