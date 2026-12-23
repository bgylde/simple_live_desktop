package org.simplelive.tv

import android.app.AlertDialog
import android.content.Intent
import android.os.SystemClock
import android.util.Base64
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.concurrent.FutureTask
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LiveLibrary

@RunWith(AndroidJUnit4::class)
class LegacyTvDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val context = inst.targetContext
    private val input by lazy {
        val json = JSONObject(inst.context.assets.open("legacy-tv.json").bufferedReader().use { it.readText() })
        listOf("tvfollowuser.hive", "tvhostiry.hive", "tvdanmushield.hive").associateWith {
            Base64.decode(json.getString(it), Base64.NO_WRAP)
        }
    }
    private lateinit var host: MainActivity
    private lateinit var flow: LegacyTvMigration
    private lateinit var path: File
    private lateinit var flutter: File
    private var root: File? = null
    private var library: Library? = null
    private val changes = mutableListOf<Kind?>()

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun await(label: String, check: () -> Boolean) {
        val until = SystemClock.elapsedRealtime() + 15_000
        do {
            if (ui(check)) return
            SystemClock.sleep(40)
        } while (SystemClock.elapsedRealtime() < until)
        fail(label)
    }

    private fun start() {
        host = inst.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        await("本地目录未出现") { host.hasWindowFocus() }
    }

    private fun isolated() {
        start()
        val tmp = File.createTempFile("tv-legacy-", ".tmp", context.cacheDir)
        check(tmp.delete() && tmp.mkdir())
        root = tmp
        path = tmp.resolve("lists.db")
        flutter = tmp.resolve("app_flutter")
        val db = Library(path.path) { error("数据库操作失败") }
        library = db
        flow = ui { LegacyTvMigration(host, db, flutter) { changes.add(it) } }
    }

    private fun writeFixture() {
        check(flutter.mkdir())
        input.forEach { (name, bytes) -> flutter.resolve(name).writeBytes(bytes) }
    }

    private fun unchanged() {
        input.forEach { (name, bytes) -> assertArrayEquals(bytes, flutter.resolve(name).readBytes()) }
    }

    private fun View.hasText(value: String): Boolean =
        (this is TextView && text.contains(value)) ||
            (this is ViewGroup && (0 until childCount).any { getChildAt(it).hasText(value) })

    private fun displayed(text: String) = await("未显示 $text") {
        flow.visibleDialog?.let { dialog ->
            dialog.isShowing && dialog.window?.decorView?.hasText(text) == true && dialog.window?.decorView?.hasWindowFocus() == true
        } == true
    }

    private fun close() {
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
        await("未返回目录") { flow.visibleDialog == null && host.hasWindowFocus() }
    }

    private fun preview() {
        ui { flow.preview() }
        displayed("合并 5 项")
        displayed("正则等不支持 1 项")
        assertTrue(ui { flow.visibleDialog!!.getButton(AlertDialog.BUTTON_NEGATIVE).hasFocus() })
    }

    private fun confirm() {
        ui { check(flow.visibleDialog!!.getButton(AlertDialog.BUTTON_POSITIVE).requestFocus()) }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
    }

    private fun verify(expected: Boolean) {
        LiveLibrary(path.path).use { db ->
            val favorites = db.rooms(false, 1).rooms
            val history = db.rooms(true, 1).rooms
            if (expected) {
                assertEquals(2, favorites.size)
                assertTrue(favorites.any { it.site == "huya" && it.id == "519001" && it.anchor == "合成关注甲🌙" })
                assertTrue(favorites.any { it.site == "douyu" && it.id == "519002" && it.anchor == "合成关注乙" })
                assertEquals("519003", history.single().id)
                assertEquals("合成历史", history.single().anchor)
                assertEquals(setOf("测试屏蔽", "🍀"), db.keywords().toSet())
            } else {
                assertTrue(favorites.isEmpty() && history.isEmpty() && db.keywords().isEmpty())
            }
        }
    }

    private fun mergeAndUndo() {
        confirm()
        displayed("已合并 5 项")
        close()
        verify(true)
        ui { flow.preview() }
        displayed("没有可合并的记录")
        assertFalse(ui { flow.visibleDialog!!.getButton(AlertDialog.BUTTON_POSITIVE).isShown })
        close()
        LiveLibrary(path.path).use { db -> assertEquals(5, db.undo()) }
        verify(false)
        unchanged()
    }

    @Test fun dartBoxesPreviewCancelMergeRepeatUndo() {
        isolated()
        writeFixture()
        preview()
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        await("取消未生效") { flow.visibleDialog == null }
        verify(false)
        assertTrue(changes.isEmpty())
        preview()
        mergeAndUndo()
        assertEquals(listOf<Kind?>(null), changes)
    }

    @Test fun missingBrokenOrChangedBoxesNeverWrite() {
        isolated()
        ui { flow.preview() }
        displayed("未找到旧版 TV 列表")
        close()
        assertFalse(flutter.exists())
        writeFixture()
        preview()
        flutter.resolve("tvhostiry.hive").appendBytes(byteArrayOf(0))
        confirm()
        displayed("迁移未完成")
        close()
        ui { flow.preview() }
        displayed("无法读取旧版列表")
        close()
        verify(false)
        assertTrue(changes.isEmpty())
    }

    @Test fun abandonedPreviewCannotReopenOrWrite() {
        isolated()
        writeFixture()
        ui {
            flow.preview()
            flow.stop()
        }
        preview()
        ui { flow.stop() }
        await("弹窗仍在前台") { host.hasWindowFocus() && flow.visibleDialog == null }
        verify(false)
        unchanged()
    }

    /** 仅由隔离升级脚本运行，必须是指定测试版本、完整合成输入，且没有原生数据库。 */
    @Test fun upgradeFromFlutterDebugOnDisposableTv() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("legacyUpgrade") == "true")
        check(BuildConfig.DEBUG && BuildConfig.VERSION_NAME == "1.6.6-migration-test")
        check(context.packageName == "com.xycz.simple_live_tv")
        path = context.filesDir.resolve("library.db")
        check(!path.exists())
        flutter = File(context.applicationInfo.dataDir, "app_flutter")
        check(flutter.list()?.toSet() == input.keys)
        unchanged()
        start()
        flow = host.migration
        inst.prepareRemote(host)
        fun selected(label: String) = host.hasWindowFocus() && host.dialogs.visibleDialog == null &&
            (host.currentFocus as? TextView)?.text == label
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_MENU)
        await("设置页未选中首项") { selected("播放与弹幕") }
        repeat(6) { inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_DOWN) }
        await("遥控器未选中迁移") { selected("从旧版 TV 迁移") && host.window.decorView.hasText("检查旧版数据") }
        inst.sendKeyDownUpSync(KeyEvent.KEYCODE_DPAD_CENTER)
        displayed("合并 5 项")
        close()
        await("关闭预览未返回迁移行") { selected("从旧版 TV 迁移") }
        verify(false)
        preview()
        mergeAndUndo()
        preview()
        confirm()
        displayed("已合并 5 项")
        verify(true)
        unchanged()
    }

    @After fun teardown() {
        if (::host.isInitialized) ui {
            if (::flow.isInitialized) flow.stop()
            library?.close()
            host.finish()
        }
        inst.waitForIdleSync()
        root?.deleteRecursively()
    }
}
