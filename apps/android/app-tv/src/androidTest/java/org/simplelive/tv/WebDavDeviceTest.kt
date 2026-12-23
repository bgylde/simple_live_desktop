package org.simplelive.tv

import android.app.Activity
import android.app.AlertDialog
import android.app.Application
import android.content.Intent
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
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.DavAddressInfo
import uniffi.simple_live_ffi.DavSyncModeFfi
import uniffi.simple_live_ffi.DavSyncResultFfi
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.SyncReportFfi
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** 只替换网络。配置、双向同步、覆盖、撤销使用独立的真实 SQLite 库，永远不向服务发包。 */
private class OfflineDav : DavTransport {
    val tests = AtomicInteger()
    val syncs = AtomicInteger()
    val uploads = AtomicInteger()
    @Volatile var delayTest: CountDownLatch? = null
    @Volatile var delaySync: CountDownLatch? = null
    @Volatile var lastBuffer: ByteArray? = null
    @Volatile var lastMode: DavSyncModeFfi? = null
    @Volatile var lastAllowLegacy: Boolean = false
    @Volatile var returnLegacyConfirm: Boolean = false
    @Volatile var syncWord: String? = "远端合成词"

    override fun validate(request: SiteRequest, input: String): DavAddressInfo {
        val trimmed = input.trim()
        val ok = (trimmed.startsWith("https://") || trimmed.startsWith("http://192.168.")) &&
            !trimmed.contains('@') && !trimmed.contains('?') && !trimmed.contains('#')
        if (!ok) throw LiveException.InvalidInput()
        return DavAddressInfo(
            normalizedUrl = trimmed,
            isPlainHttp = trimmed.startsWith("http://"),
            isArchive = trimmed.endsWith(".zip"),
        )
    }

    override fun test(request: SiteRequest, address: String, user: String, secret: ByteArray): DavAddressInfo {
        lastBuffer = secret
        tests.incrementAndGet()
        delayTest?.await(12, TimeUnit.SECONDS)
        return DavAddressInfo(
            normalizedUrl = address,
            isPlainHttp = address.startsWith("http://"),
            isArchive = address.endsWith(".zip"),
        )
    }

    override fun sync(
        request: SiteRequest,
        db: LiveLibrary,
        address: String,
        user: String,
        secret: ByteArray,
        mode: DavSyncModeFfi,
        allowLegacyExtras: Boolean,
    ): DavSyncResultFfi {
        lastBuffer = secret
        lastMode = mode
        lastAllowLegacy = allowLegacyExtras
        syncs.incrementAndGet()
        delaySync?.await(12, TimeUnit.SECONDS)
        if (returnLegacyConfirm && !allowLegacyExtras) {
            return DavSyncResultFfi.NeedsLegacyExtraConfirm("远端旧版备份包含额外文件（可能含账号和设置）。")
        }
        var localChanged = false
        val word = syncWord
        if (word != null && mode != DavSyncModeFfi.PUSH_OVERWRITE) {
            val summary = db.preview(Kind.KEYWORDS, """["$word"]""".toByteArray())
            if (summary.canMerge && summary.hasMergeChanges) {
                summary.plan.use { db.merge(it) }
                localChanged = true
            } else {
                summary.plan.close()
            }
        }
        if (mode == DavSyncModeFfi.PUSH_OVERWRITE) uploads.incrementAndGet()
        return DavSyncResultFfi.Synced(
            SyncReportFfi(
                localAdded = if (localChanged) 1 else 0,
                localUpdated = 0,
                localRemoved = 0,
                remoteAdded = 1,
                remoteUpdated = 0,
                remoteRemoved = 0,
                localChanged = localChanged,
                remoteChanged = true,
                summary = if (localChanged) "已同步：本机新增 1 项，云端新增 1 项" else "已同步：云端更新 1 项",
            )
        )
    }
}

@RunWith(AndroidJUnit4::class)
class WebDavDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val remote = OfflineDav()
    private val changes = mutableListOf<Kind?>()
    private val uploaded = AtomicInteger()
    private lateinit var host: MainActivity
    private lateinit var file: File
    private lateinit var library: Library
    private lateinit var dav: WebDav
    private val dialog get() = checkNotNull(dav.visibleDialog)
    private val window get() = checkNotNull(dialog.window)
    private val fields get() = views(window.decorView).filterIsInstance<EditText>().toList()
    private val positive get() = dialog.getButton(AlertDialog.BUTTON_POSITIVE)
    private val negative get() = dialog.getButton(AlertDialog.BUTTON_NEGATIVE)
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
        await("未显示预期对话框或未完成焦点交接: $title") {
            dav.visibleDialog?.isShowing == true && window.decorView.hasWindowFocus() && visible(title)
        }
        ui { assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0) }
    }

    @Before fun open() {
        val ctx = inst.targetContext
        WebDavStore.clear(ctx)
        file = File.createTempFile("dav-test", ".db", ctx.cacheDir)
        check(file.delete())
        LiveLibrary(file.path).use { it.saveKeywords("""["本机合成词"]""".toByteArray()) }
        library = Library(file.path) { fail("临时数据库异常") }
        val app = ctx.applicationContext as Application
        val callback = object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, state: Bundle?) {
                if (activity is MainActivity) {
                    dav = WebDav(
                        activity,
                        library,
                        remote,
                        onUploaded = { uploaded.incrementAndGet() },
                        onChanged = { changes.add(it) },
                    )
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
            host = inst.startActivitySync(Intent(ctx, MainActivity::class.java).putExtra("demo", "channels")
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)) as MainActivity
        } finally {
            app.unregisterActivityLifecycleCallbacks(callback)
        }
        await("本地目录没有完成启动") { host.hasWindowFocus() }
    }

    @After fun close() {
        remote.delayTest?.countDown()
        remote.delaySync?.countDown()
        WebDavStore.clear(inst.targetContext)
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
        screen("配置 WebDAV")
    }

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

    @Test fun remoteFocusAndHostExitClearPrivateFields() {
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
            fields.first().setText("  ")
            positive.performClick()
            assertTrue(dialog.isShowing)
            assertNotNull(fields.first().error)

            fields.first().setText("https://dav.invalid/")
            fields[1].setText("合成用户")
            positive.performClick()
            assertNotNull(fields.last().error)

            fields[1].setText("")
            fields.last().setText("合成口令")
            positive.performClick()
            assertNotNull(fields[1].error)
        }
        key(KeyEvent.KEYCODE_BACK)
        await("返回后未释放表单") { dav.visibleDialog == null && editors.all { it.text.isEmpty() } }
        assertEquals(0, remote.tests.get())
    }

    @Test fun configureSaveZeroesSecretThenBidirectionalSyncUndoAndClear() {
        form()
        ui {
            fields.first().setText("http://192.168.1.10:5244/dav/")
            fields[1].setText("合成用户")
            fields[2].setText("合成口令")
            positive.performClick()
        }
        await("未完成配置验证与保存") { remote.tests.get() == 1 && uploaded.get() == 1 && dav.visibleDialog == null }
        val cfg = WebDavStore.load(inst.targetContext)
        assertTrue(cfg.configured)
        assertTrue(cfg.isPlainHttp)
        assertTrue(remote.lastBuffer?.let { b -> b.isNotEmpty() && b.all { it == 0.toByte() } } == true)

        ui { dav.syncNow() }
        await("未完成双向同步") { remote.syncs.get() == 1 && dav.visibleDialog == null }
        assertEquals(DavSyncModeFfi.BIDIRECTIONAL, remote.lastMode)
        assertEquals(setOf("本机合成词", "远端合成词"), committedWords().toSet())
        assertEquals(listOf<Kind?>(null), changes)

        ui { dav.menu() }
        screen("WebDAV 与备份")
        select(9)
        screen("撤销上次同步或导入？")
        ui { positive.performClick() }
        await("未完成撤销") { dav.visibleDialog == null }
        assertEquals(listOf("本机合成词"), committedWords())

        ui { dav.confirmClear() }
        screen("清除 WebDAV 配置？")
        ui { positive.performClick() }
        await("未清除配置") { dav.visibleDialog == null }
        assertFalse(WebDavStore.load(inst.targetContext).configured)
    }

    @Test fun legacyExtrasAndOverwriteConfirmOnce() {
        WebDavStore.save(inst.targetContext, "https://dav.invalid/root/", "", byteArrayOf())
        remote.returnLegacyConfirm = true
        ui { dav.syncNow() }
        screen("旧版备份含额外文件")
        ui { positive.performClick() }
        await("确认升级后未重发") { remote.syncs.get() == 2 && remote.lastAllowLegacy && dav.visibleDialog == null }

        ui { dav.confirmOverwrite(push = true) }
        screen("用本机覆盖云端？")
        ui { positive.performClick() }
        await("未完成覆盖推送") { remote.uploads.get() == 1 && dav.visibleDialog == null }
        assertEquals(DavSyncModeFfi.PUSH_OVERWRITE, remote.lastMode)
    }

    @Test fun cancelledTestAndSyncDiscardDelayedResults() {
        val testGate = CountDownLatch(1)
        remote.delayTest = testGate
        form()
        ui {
            fields.first().setText("https://dav.invalid/root/")
            positive.performClick()
        }
        await("未开始验证连接") { remote.tests.get() == 1 }
        ui { negative.performClick() }
        await("未取消验证") { dav.visibleDialog == null }
        testGate.countDown()
        inst.waitForIdleSync()
        assertFalse(WebDavStore.load(inst.targetContext).configured)

        WebDavStore.save(inst.targetContext, "https://dav.invalid/root/", "", byteArrayOf())
        val syncGate = CountDownLatch(1)
        remote.delaySync = syncGate
        ui { dav.syncNow() }
        await("未开始同步") { remote.syncs.get() == 1 }
        key(KeyEvent.KEYCODE_BACK)
        await("未取消同步") { dav.visibleDialog == null }
        syncGate.countDown()
        inst.waitForIdleSync()
        assertEquals(0, uploaded.get())
    }
}
