package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.content.Intent
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import android.text.InputType
import android.text.method.PasswordTransformationMethod
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.RadioButton
import android.widget.RadioGroup
import android.widget.TextView
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.DavTransport
import org.simplelive.android.WebDav
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.DavPlan
import uniffi.simple_live_ffi.DavReview
import uniffi.simple_live_ffi.ImportPlan
import uniffi.simple_live_ffi.ImportSummary
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.SiteRequest
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** 只替换网络。比较、覆盖、撤销使用独立的真实 SQLite 库，永远不向服务发包。 */
private class OfflineDav : DavTransport {
    val reads = AtomicInteger()
    val uploads = AtomicInteger()
    val released = AtomicInteger()
    @Volatile var delayRead: CountDownLatch? = null
    @Volatile var delayUpload: CountDownLatch? = null
    @Volatile var selected: Kind? = null
    @Volatile var buffer: ByteArray? = null
    @Volatile var incoming: ImportPlan? = null
    @Volatile var keywordJson = """["远端合成词"]"""
    @Volatile var favoriteJson: String? = null
    @Volatile var tagJson: String? = null
    @Volatile private var latest: DavPlan? = null

    override fun read(request: SiteRequest, db: LiveLibrary, address: String, user: String,
                      secret: ByteArray, list: Kind): DavReview {
        check(address.startsWith("https://dav.invalid/"))
        val single = address.endsWith(".json")
        val plan = object : DavPlan(NoHandle) {
            override fun close() {
                super.close()
                released.incrementAndGet()
            }
            override fun restore(library: LiveLibrary, collection: Kind): ImportSummary {
                val rows = when (collection) {
                    Kind.KEYWORDS -> keywordJson
                    Kind.FAVORITES -> checkNotNull(favoriteJson)
                    Kind.TAGS -> checkNotNull(tagJson)
                    else -> error("合成样本没有该列表")
                }
                return library.preview(collection, rows.toByteArray()).also { incoming = it.plan }
            }
        }
        latest = plan
        selected = list
        buffer = secret
        reads.incrementAndGet()
        delayRead?.await(12, TimeUnit.SECONDS)
        if (single) return DavReview("屏蔽词　本机 1 项 · 远端 1 项", "替换整个远端列表，将移除 1 项远端记录。",
            listOf(list), true, plan)
        val lists = listOf(Kind.FAVORITES, Kind.HISTORY, Kind.KEYWORDS, Kind.TAGS)
        if (address.endsWith("/writable.zip")) return DavReview(
            "远端　关注 1 · 历史 0 · 屏蔽词 1\n　　　分组 2（空分组 1）· 成员关系 1\n" +
                "本机　关注 0 · 历史 0 · 屏蔽词 1\n　　　分组 0（空分组 0）· 成员关系 0\n" +
                "整包替换包括空分组和成员关系。\n将清空远端的关注、分组及成员关系。",
            "替换整个远端 ZIP，包括分组（含空分组）及成员关系。空列表也会覆盖对应内容。" +
                "旧备份的额外文件（可能含账号和设置）会丢失，请先另存原件。",
            lists, true, plan)
        return DavReview("远端没有强 ETag，只能下载。", null, lists, true, plan)
    }

    override fun upload(request: SiteRequest, plan: DavPlan) {
        check(plan === latest)
        uploads.incrementAndGet()
        delayUpload?.await(12, TimeUnit.SECONDS)
        throw LiveException.Expired()
    }
}

@RunWith(AndroidJUnit4::class)
class WebDavDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val remote = OfflineDav()
    private val changes = mutableListOf<Kind?>()
    private lateinit var host: MainActivity
    private lateinit var file: File
    private lateinit var library: Library
    private lateinit var dav: WebDav
    private val dialog get() = checkNotNull(dav.visibleDialog)
    private val window get() = checkNotNull(dialog.window)
    private val fields get() = views(window.decorView).filterIsInstance<EditText>().toList()
    private val positive get() = dialog.getButton(AlertDialog.BUTTON_POSITIVE)
    private val negative get() = dialog.getButton(AlertDialog.BUTTON_NEGATIVE)
    private val neutral get() = dialog.getButton(AlertDialog.BUTTON_NEUTRAL)
    private val imeVisible get() = ViewCompat.getRootWindowInsets(window.decorView)
        ?.isVisible(WindowInsetsCompat.Type.ime()) == true

    private fun ui(work: () -> Unit) = inst.runOnMainSync(work)
    private fun key(code: Int) = inst.sendKeyDownUpSync(code)
    private fun views(root: View): Sequence<View> = sequence {
        yield(root)
        if (root is ViewGroup) for (i in 0 until root.childCount) yieldAll(views(root.getChildAt(i)))
    }
    private fun visible(text: String) = views(window.decorView).filterIsInstance<TextView>().any {
        it.isShown && it.text.contains(text)
    }

    // isShown 对滚动区域外的文本也为真。核对目标各行与父容器裁剪后的可见范围。
    private fun readable(part: String): Boolean {
        val message = dialog.findViewById<TextView>(android.R.id.message) ?: return false
        val layout = message.layout ?: return false
        val start = message.text.indexOf(part)
        val clip = Rect()
        if (start < 0 || !message.isShown || !message.getLocalVisibleRect(clip)) return false
        val first = layout.getLineForOffset(start)
        val last = layout.getLineForOffset(start + part.lastIndex)
        return layout.getLineTop(first) + message.totalPaddingTop >= clip.top &&
            layout.getLineBottom(last) + message.totalPaddingTop <= clip.bottom &&
            (first..last).all { layout.getEllipsisCount(it) == 0 }
    }

    private fun scrollToMessage(code: Int, part: String) {
        repeat(24) {
            var reached = false
            ui { reached = readable(part) }
            if (reached) return
            key(code)
            inst.waitForIdleSync()
        }
        await("方向键未能滚动到 $part") { readable(part) }
    }

    private fun focusUploadButton() {
        // API 24 与 34 电视的系统对话框按钮顺序不同，按实际布局发送遥控键。
        val directions = listOf(
            View.FOCUS_LEFT to KeyEvent.KEYCODE_DPAD_LEFT,
            View.FOCUS_RIGHT to KeyEvent.KEYCODE_DPAD_RIGHT,
            View.FOCUS_UP to KeyEvent.KEYCODE_DPAD_UP,
            View.FOCUS_DOWN to KeyEvent.KEYCODE_DPAD_DOWN,
        )
        var code: Int? = null
        ui { code = directions.firstOrNull { negative.focusSearch(it.first) === positive }?.second }
        key(checkNotNull(code) { "从取消无法移到上传按钮" })
        await("上传按钮不可见或未获得焦点") {
            val clip = Rect()
            positive.hasFocus() && positive.getLocalVisibleRect(clip) &&
                clip.width() == positive.width && clip.height() == positive.height
        }
    }

    private fun await(message: String, ready: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 8_000
        while (SystemClock.elapsedRealtime() < end) {
            var ok = false
            ui { ok = ready() }
            if (ok) return
            SystemClock.sleep(35)
        }
        fail(message)
    }

    private fun screen(title: String) {
        await("未显示预期对话框或未完成焦点交接") {
            dav.visibleDialog?.isShowing == true && window.decorView.hasWindowFocus() && visible(title)
        }
        ui { assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0) }
    }

    @Before fun open() {
        val ctx = inst.targetContext
        file = File.createTempFile("dav-test", ".db", ctx.cacheDir)
        check(file.delete())
        LiveLibrary(file.path).use { it.saveKeywords("""["本机合成词"]""".toByteArray()) }
        library = Library(file.path) { fail("临时数据库异常") }
        val app = ctx.applicationContext as Application
        val callback = object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, state: Bundle?) {
                if (activity is MainActivity) dav = WebDav(activity, library, remote) { changes.add(it) }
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
            host = inst.startActivitySync(Intent(ctx, MainActivity::class.java).putExtra("demo", "channels")
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)) as MainActivity
        } finally {
            app.unregisterActivityLifecycleCallbacks(callback)
        }
        await("本地目录没有完成启动") { host.hasWindowFocus() }
    }

    @After fun close() {
        remote.delayRead?.countDown()
        remote.delayUpload?.countDown()
        ui {
            if (::dav.isInitialized) dav.stop()
            if (::host.isInitialized && !host.isFinishing) host.finish()
        }
        if (::library.isInitialized) library.close()
        if (::file.isInitialized) file.delete()
    }

    private fun select(index: Int) = ui {
        val list = dialog.listView
        list.performItemClick(list.getChildAt(index - list.firstVisiblePosition), index, list.getItemIdAtPosition(index))
    }

    private fun form() {
        ui { dav.menu() }
        screen("WebDAV 与备份")
        select(0)
        screen("连接 WebDAV")
    }

    private fun read(json: Boolean) {
        form()
        ui {
            fields.first().setText(if (json) "https://dav.invalid/words.json" else "https://dav.invalid/root/")
            if (json) {
                fields[1].setText("合成用户")
                fields[2].setText("合成口令")
                views(window.decorView).filterIsInstance<RadioButton>().last().performClick()
            }
            positive.performClick()
        }
    }

    @Test fun remoteFocusAndHostExitClearPrivateFields() {
        // 真正的宿主只打开菜单、移动焦点和退出，不提交地址。
        dav = host.dav
        form()
        val editors = mutableListOf<EditText>()
        val path = mutableListOf<View>()
        ui {
            editors.addAll(fields)
            assertEquals(3, editors.size)
            assertTrue(editors.none { it.isSaveEnabled })
            assertTrue(editors.none { it.showSoftInputOnFocus })
            assertEquals(InputType.TYPE_TEXT_VARIATION_PASSWORD, editors.last().inputType and InputType.TYPE_MASK_VARIATION)
            assertTrue(editors.last().transformationMethod is PasswordTransformationMethod)
            if (Build.VERSION.SDK_INT >= 26) {
                assertTrue(editors.all { it.imeOptions and EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING != 0 })
                assertEquals(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS,
                    (editors.first().parent as View).importantForAutofill)
            }
            path.addAll(editors)
            val choices = views(window.decorView).filterIsInstance<RadioButton>().toList()
            assertEquals(3, choices.size)
            val group = choices.first().parent as RadioGroup
            path.addAll(if (group.orientation == RadioGroup.VERTICAL) choices else choices.filter { it.isChecked })
            path.add(positive)
        }
        fun focused(index: Int) {
            await("方向键未到达表单位置 $index") { path[index].hasFocus() && window.decorView.hasWindowFocus() }
            ui { assertFalse("遥控导航时不应自动弹出输入法", imeVisible) }
        }
        focused(0)
        for (i in 1..path.lastIndex) {
            key(KeyEvent.KEYCODE_DPAD_DOWN)
            focused(i)
        }
        for (i in path.lastIndex - 1 downTo 0) {
            key(KeyEvent.KEYCODE_DPAD_UP)
            focused(i)
        }
        key(KeyEvent.KEYCODE_BACK)
        await("未编辑时一次返回应关闭表单") { dav.visibleDialog == null && host.hasWindowFocus() }
        form()
        ui {
            editors.clear()
            editors.addAll(fields)
            editors.forEach { it.setText("合成占位") }
            host.finish()
        }
        await("退出后私密字段仍有内容") {
            host.isDestroyed && dav.visibleDialog == null && editors.all { it.text.isEmpty() }
        }
    }

    @Test fun incompleteFormAndBackNeverCallTransport() {
        form()
        val editors = mutableListOf<EditText>()
        ui {
            editors.addAll(fields)
            for (input in listOf("  ", "http://dav.invalid/", "https://user@dav.invalid/", "https://dav.invalid/?v=1")) {
                fields.first().setText(input)
                positive.performClick()
                assertTrue(dialog.isShowing)
                assertNotNull(fields.first().error)
            }
            fields.first().setText("https://dav.invalid/")
            fields[1].setText("合成用户")
            positive.performClick()
            assertNotNull(fields.last().error)
            fields.last().setText("合成口令")
            fields.last().onEditorAction(EditorInfo.IME_ACTION_DONE)
        }
        await("填写后未恢复表单窗口焦点") { !imeVisible && window.decorView.hasWindowFocus() }
        key(KeyEvent.KEYCODE_BACK)
        await("返回后未释放表单") { dav.visibleDialog == null && editors.all { it.text.isEmpty() } }
        assertEquals(0, remote.reads.get())
    }

    @Test fun writableZipRisksAndFullAddressReachableByRemoteBeforeUpload() {
        val tail = "writable.zip"
        val address = "https://dav.invalid/" + "sample/".repeat(160) + tail
        form()
        ui {
            fields.first().setText(address)
            positive.performClick()
        }
        screen("WebDAV 预览")
        await("长地址挤掉了预览中的清空提示或取消未获焦点") {
            negative.hasFocus() && readable("将清空远端的关注、分组及成员关系")
        }
        // 大屏可能同时显示风险和完整地址。地址不能被截断，仅在末尾未显示时滚动。
        ui { assertTrue(visible(address)) }
        scrollToMessage(KeyEvent.KEYCODE_DPAD_DOWN, tail)
        scrollToMessage(KeyEvent.KEYCODE_DPAD_UP, "远端　关注 1")
        focusUploadButton()
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        screen("确认上传预览时的本机数据")
        await("确认前须默认取消，首屏可读整包替换、额外文件丢失及不可撤销警告") {
            negative.hasFocus() && readable("替换整个远端 ZIP") &&
                readable("额外文件（可能含账号和设置）会丢失") && readable("上传无法在本机撤销")
        }
        ui { assertTrue(visible(address)) }
        assertEquals(0, remote.uploads.get())
        scrollToMessage(KeyEvent.KEYCODE_DPAD_DOWN, tail)
        scrollToMessage(KeyEvent.KEYCODE_DPAD_UP, "替换整个远端 ZIP")
        focusUploadButton()
        key(KeyEvent.KEYCODE_BACK)
        await("返回后未释放上传计划") {
            dav.visibleDialog == null && host.hasWindowFocus() && remote.released.get() == 1
        }
        assertEquals(1, remote.reads.get())
        assertEquals(0, remote.uploads.get())
        assertTrue(changes.isEmpty())
    }

    @Test fun singleListConflictNeedsNewInputAndExplicitConfirmation() {
        read(true)
        screen("WebDAV 预览")
        ui {
            assertTrue(negative.hasFocus())
            assertTrue(visible("单列表 JSON"))
            assertFalse(visible("合成用户") || visible("合成口令"))
            assertEquals(Kind.KEYWORDS, remote.selected)
            assertTrue(remote.buffer?.let { bytes -> bytes.isNotEmpty() && bytes.all { it == 0.toByte() } } == true)
            positive.performClick()
        }
        screen("确认上传预览时的本机数据")
        ui {
            assertTrue(negative.hasFocus())
            assertTrue(visible("移除 1 项远端记录"))
            assertEquals(0, remote.uploads.get())
            positive.performClick()
        }
        screen("需要重新预览")
        ui {
            assertTrue(negative.hasFocus())
            assertEquals(1, remote.released.get())
            positive.performClick()
        }
        screen("连接 WebDAV")
        ui { assertTrue(fields.all { it.text.isEmpty() }) }
        assertEquals(1, remote.reads.get())
        assertEquals(1, remote.uploads.get())
    }

    private fun downloadPreview(index: Int = 2, title: String = "恢复屏蔽词") {
        read(false)
        screen("WebDAV 预览")
        ui {
            assertTrue(visible("/root/simple_live_app/backup.zip"))
            assertTrue(visible("只能下载"))
            assertFalse(positive.isShown)
            neutral.performClick()
        }
        screen("选择下载内容")
        ui { assertEquals(5, dialog.listView.count) }
        select(index)
        screen(title)
    }

    @Test fun tagDownloadWarnsBeforeRemovingMembershipWithoutDeletingAGroup() {
        val local = """[{"id":"g","tag":"游戏","userId":["huya_123"]}]"""
        val before = LiveLibrary(file.path).use { db ->
            db.preview(Kind.TAGS, local.toByteArray()).plan.use { db.merge(it) }
            db.exportList(Kind.TAGS)
        }
        remote.tagJson = """[{"id":"g","tag":"游戏","userId":[]}]"""
        downloadPreview(3, "恢复分组")
        fun verify() {
            assertTrue(negative.hasFocus())
            assertTrue(visible("移除 0 个分组") && visible("只统计整组"))
            assertTrue(visible("未列出的成员关系会移除") && visible("不会取消关注"))
        }
        ui {
            verify()
            assertFalse(positive.isShown)
            neutral.performClick()
        }
        screen("确认覆盖本机分组")
        ui { verify() }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("取消分组覆盖后未退出") { dav.visibleDialog == null }
        assertPreviewReleased()
        assertArrayEquals(before, LiveLibrary(file.path).use { it.exportList(Kind.TAGS) })
        assertTrue(changes.isEmpty())
        assertEquals(0, remote.uploads.get())
    }

    @Test fun reviewSheetsRestoreWebDavFocusAndStopClosesBothWindows() {
        remote.favoriteJson = (1..21).joinToString(prefix = "[", postfix = "]") {
            """{"siteId":"other","roomId":"$it"}"""
        }
        downloadPreview(0, "恢复关注")
        ui {
            assertTrue(negative.hasFocus() && !positive.isShown && neutral.text.toString() == "查看待确认")
            neutral.performClick()
        }
        screen("待确认的来源序号")
        ui {
            assertTrue(negative.hasFocus() && visible("第 1 / 2 页"))
            positive.performClick()
        }
        screen("第 2 / 2 页")
        ui {
            assertTrue(visible("\n21") && !positive.isEnabled)
            neutral.performClick()
        }
        screen("第 1 / 2 页")
        key(KeyEvent.KEYCODE_MENU)
        screen("恢复关注")
        ui {
            assertTrue(negative.hasFocus())
            neutral.performClick()
        }
        screen("待确认的来源序号")
        ui { dav.stop() }
        await("退出后仍有明细窗口") { dav.visibleDialog == null && host.hasWindowFocus() }
        assertPreviewReleased()
        assertTrue(changes.isEmpty())
        assertEquals(0, remote.uploads.get())
    }

    @Test fun identicalDownloadOnlyAllowsReturnAndReleasesPlan() {
        remote.keywordJson = """["本机合成词"]"""
        downloadPreview()
        ui {
            assertTrue(visible("与本机相同 1") && visible("没有可写入的更改"))
            assertTrue(negative.hasFocus() && negative.text.toString() == "返回")
            assertFalse(positive.isShown || neutral.isShown)
        }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("返回后仍保留恢复窗口") { dav.visibleDialog == null }
        assertPreviewReleased()
        assertEquals(1, remote.released.get())
        assertEquals(0, remote.uploads.get())
        assertTrue(changes.isEmpty())
        assertEquals(listOf("本机合成词"), committedWords())
    }

    @Test fun overLimitMergeStillAllowsSeparateReplacementConfirmation() {
        // 远端正好 256 个有效词，加上本机已有的另一个词才超限。
        remote.keywordJson = (1..256).joinToString(prefix = "[", postfix = "]") { "\"合成词$it\"" }
        downloadPreview()
        ui {
            assertTrue(visible("新增 256") && visible("超过词表上限"))
            assertTrue(negative.hasFocus() && neutral.isShown)
            assertFalse(positive.isShown)
            neutral.performClick()
        }
        screen("确认覆盖本机屏蔽词")
        ui { assertTrue(negative.hasFocus() && visible("移除 1 项本机记录")) }
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("取消覆盖后仍有恢复窗口") { dav.visibleDialog == null }
        assertPreviewReleased()
        assertTrue(changes.isEmpty())
        assertEquals(listOf("本机合成词"), committedWords())
        assertEquals(0, remote.uploads.get())
    }

    private fun prepareRestore(replace: Boolean = true) {
        downloadPreview()
        ui {
            assertTrue(visible("新增 1"))
            assertTrue(negative.hasFocus())
            if (replace) neutral.performClick()
        }
        if (!replace) return
        screen("确认覆盖本机屏蔽词")
        ui {
            assertTrue(visible("移除 1 项本机记录"))
            assertTrue(negative.hasFocus())
        }
    }

    private fun assertPreviewReleased() {
        val plan = checkNotNull(remote.incoming)
        // 已消费但未 close 的计划会进入 Rust 并报告 Expired，已关闭则由绑定直接拒绝。
        val error = runCatching { plan.prepareReplacement().use {} }.exceptionOrNull()
        assertTrue("导入计划仍由界面或队列持有", error is IllegalStateException)
    }

    private fun blockStorage(whileBlocked: () -> Unit) {
        val started = CountDownLatch(1)
        val resume = CountDownLatch(1)
        val finished = CountDownLatch(1)
        library.run({
            started.countDown()
            resume.await(30, TimeUnit.SECONDS)
            finished.countDown()
        })
        try {
            assertTrue("存储队列没有启动", started.await(8, TimeUnit.SECONDS))
            whileBlocked()
            assertEquals("存储队列提前放行", 1L, finished.count)
        } finally {
            resume.countDown()
        }
    }

    @Test fun stoppedPreviewIgnoresLateConfirmation() {
        prepareRestore(replace = false)
        ui {
            val stale = positive
            dav.stop()
            stale.performClick()
        }
        inst.waitForIdleSync()
        ui { assertNull(dav.visibleDialog) }
        assertEquals(listOf("本机合成词"), committedWords())
        assertPreviewReleased()
        assertTrue(changes.isEmpty())
    }

    // 用同一存储队列上的新连接读取，保证前一个库即使已经 close 也能检查落盘结果。
    private fun committedWords(): List<String> {
        val result = LinkedBlockingQueue<Result<List<String>>>()
        val reader = Library(file.path) { result.add(Result.failure(it)) }
        try {
            reader.run({ it.keywords() }) { result.add(Result.success(it)) }
            return checkNotNull(result.poll(8, TimeUnit.SECONDS)).getOrThrow()
        } finally {
            reader.close()
        }
    }

    @Test fun confirmedMergeSurvivesStopAndLeavesNewWindowAlone() {
        prepareRestore(replace = false)
        blockStorage {
            ui { positive.performClick() }
            screen("正在写入本机列表")
            ui { dav.stop() }
            form()
        }
        assertEquals(setOf("本机合成词", "远端合成词"), committedWords().toSet())
        assertPreviewReleased()
        assertEquals(listOf(Kind.KEYWORDS), changes)
        assertEquals(1, remote.released.get())
        screen("连接 WebDAV")
    }

    @Test fun confirmedReplacementDrainsBeforeLibraryCloses() {
        prepareRestore()
        blockStorage {
            ui { positive.performClick() }
            screen("正在写入本机列表")
            ui {
                dav.stop()
                library.close()
                host.finish()
            }
            await("测试宿主未销毁") { host.isDestroyed }
        }
        assertEquals(listOf("远端合成词"), committedWords())
        assertPreviewReleased()
        assertTrue(changes.isEmpty())
        assertEquals(1, remote.released.get())
    }

    @Test fun staleMergeReleasesPlanWithoutOverwritingNewerData() {
        prepareRestore(replace = false)
        blockStorage {
            library.run({ it.saveKeywords("""["稍后合成词"]""".toByteArray()) })
            ui { positive.performClick() }
            screen("正在写入本机列表")
            ui { dav.stop() }
        }
        assertEquals(listOf("稍后合成词"), committedWords())
        assertPreviewReleased()
        assertTrue(changes.isEmpty())
    }

    @Test fun zipReadOnlyPreviewThenCancelOrReplaceAndUndo() {
        prepareRestore()
        key(KeyEvent.KEYCODE_BACK)
        await("返回后仍保留计划") { dav.visibleDialog == null }
        fun words() = LiveLibrary(file.path).use { it.keywords() }
        assertEquals(listOf("本机合成词"), words())
        assertTrue(changes.isEmpty())
        prepareRestore()
        ui { positive.performClick() }
        await("未完成覆盖") { dav.visibleDialog == null }
        assertEquals(listOf("远端合成词"), words())
        assertEquals(listOf(Kind.KEYWORDS), changes)
        ui { dav.menu() }
        screen("WebDAV 与备份")
        select(2)
        screen("撤销上次本机列表更改？")
        ui {
            assertTrue(negative.hasFocus())
            positive.performClick()
        }
        await("未完成撤销") { dav.visibleDialog == null }
        assertEquals(listOf("本机合成词"), words())
        assertEquals(listOf(Kind.KEYWORDS, null), changes)
        assertEquals(0, remote.uploads.get())
    }

    @Test fun cancelledReadAndUploadDiscardDelayedResults() {
        val readGate = CountDownLatch(1)
        remote.delayRead = readGate
        read(true)
        await("未开始读取") { remote.reads.get() == 1 }
        ui { negative.performClick() }
        await("未取消读取") { dav.visibleDialog == null }
        readGate.countDown()
        await("迟到的预览未关闭") { remote.released.get() == 1 }
        assertTrue(remote.buffer?.all { it == 0.toByte() } == true)
        val uploadGate = CountDownLatch(1)
        remote.delayUpload = uploadGate
        read(true)
        screen("WebDAV 预览")
        ui { positive.performClick() }
        screen("确认上传预览时的本机数据")
        ui { positive.performClick() }
        await("未开始上传") { remote.uploads.get() == 1 }
        screen("正在按预览版本上传")
        key(KeyEvent.KEYCODE_BACK)
        await("未取消上传") { dav.visibleDialog == null }
        form()
        uploadGate.countDown()
        await("已取消的上传计划未关闭") { remote.released.get() == 2 }
        inst.waitForIdleSync()
        screen("连接 WebDAV")
        assertEquals(1, remote.uploads.get())
    }
}
