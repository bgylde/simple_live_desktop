package org.simplelive.tv

import android.app.AlertDialog
import android.content.Context
import android.content.Intent
import android.content.SharedPreferences
import android.net.Uri
import android.os.SystemClock
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.tv.PhoneConfigStore.Result

/** 仅读写本次测试临时创建的偏好文件，配置来源始终是内存中的合成 JSON。 */
@RunWith(AndroidJUnit4::class)
class PhoneConfigDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val testName = "phone-config-test-${System.nanoTime()}"
    private val data = inst.targetContext.getSharedPreferences(testName, Context.MODE_PRIVATE)
    private val store = PhoneConfigStore(data)
    private val sample = """{"type":"simple_live","version":1,"time":123,"platform":"android",
        "config":{"DanmuEnable":false,"DanmuArea":0.8,"DanmuSize":18.0,"DanmuOpacity":0.7,
            "DanmuSpeed":10,"QualityLevel":2,"Unmapped":{"unused":["opaque-marker"]}},
        "shield":{"example":"example"}}""".trimIndent()

    @After fun clear() {
        inst.targetContext.clearTestPreferences(testName)
    }

    private fun source(text: String = sample) = PhoneConfig.read(text.byteInputStream())

    @Test fun previewConfirmRepeatAndUndoDoNotOverwriteUnrelatedValues() {
        data.edit().putInt("area", 25).putInt("opacity", 30).putInt("speed", 125)
            .putBoolean("doubleBack", true).putBoolean("rememberQuality", true).commit()
        val before = data.all
        val file = source("\uFEFF$sample")
        val plan = store.preview(file)
        assertEquals(before, data.all)
        assertEquals(3, plan.changes.size)
        assertEquals(listOf(PhoneOption.AREA), file.incompatible)
        assertEquals(3, file.skipped)
        for (unknown in listOf("opaque-marker", "Unmapped", "example")) assertFalse(unknown in plan.summary())
        assertEquals(Result.WRITTEN, store.commit(plan, file))
        assertEquals(25, data.getInt("area", -1))
        assertEquals(18, data.getInt("size", -1))
        assertFalse(data.getBoolean("enabled", true))
        assertEquals(70, data.getInt("opacity", -1))
        assertEquals(125, data.getInt("speed", -1))
        assertTrue(data.getBoolean("doubleBack", false))
        assertTrue(data.getBoolean("rememberQuality", false))
        assertFalse(data.all.toString().contains("opaque-marker"))
        val applied = data.all
        val second = store.preview(file)
        assertEquals(Result.NO_CHANGES, store.commit(second, file))
        assertEquals(applied, data.all)
        data.edit().putInt("size", 22).commit()
        val restore = PhoneConfigStore(data).preview(null)
        assertEquals(2, restore.changes.size)
        assertEquals(Result.WRITTEN, store.commit(restore, null))
        assertFalse(data.contains("enabled"))
        assertEquals(22, data.getInt("size", -1))
        assertEquals(30, data.getInt("opacity", -1))
        assertTrue(store.preview(null).changes.isEmpty())
    }

    @Test fun changedSourceOrLocalValuesRequireAnotherPreview() {
        val plan = store.preview(source())
        assertEquals(Result.CHANGED, store.commit(plan, source(sample.replace("opaque-marker", "opaque-new"))))
        assertTrue(data.all.isEmpty())
        data.edit().putInt("area", 100).commit()
        assertEquals(Result.CHANGED, store.commit(plan, source()))
        assertEquals(setOf("area"), data.all.keys)
        val fresh = store.preview(source())
        assertEquals(Result.WRITTEN, store.commit(fresh, source()))
        val restore = store.preview(null)
        data.edit().putInt("size", 26).commit()
        assertEquals(Result.CHANGED, store.commit(restore, null))
        assertEquals(26, data.getInt("size", -1))
        assertTrue(data.contains("enabled"))
    }

    @Test fun failedCommitRollsBackEvenAfterInMemoryPublication() {
        val first = source()
        assertEquals(Result.WRITTEN, store.commit(store.preview(first), first))
        val before = data.all
        var attempts = 0
        val failing = object : SharedPreferences by data {
            override fun edit(): SharedPreferences.Editor {
                val actual = data.edit()
                return object : SharedPreferences.Editor by actual {
                    override fun commit() = actual.commit() && ++attempts != 1
                }
            }
        }
        val next = source(sample.replace("18.0", "22"))
        assertEquals(Result.FAILED, PhoneConfigStore(failing).commit(store.preview(next), next))
        assertEquals(2, attempts)
        assertEquals(before, data.all)
        assertEquals(3, store.preview(null).changes.size)
    }

    @Test fun invalidFilesDoNotWrite() {
        assertEquals(source().values, source(sample.replace("android", "ios")).values)
        val cases = listOf(
            "", "{}", "$sample {}", sample.replace("android", "windows"),
            sample.replace("simple_live", "other"), sample.replace("\"version\":1", "\"version\":2"),
            sample.replace("false", "\"false\""), sample.replace("0.7", "70"), sample.replace("18.0", "null"),
            sample.replace("18.0", "18,\"DanmuSize\":16"), sample.replace("\"time\":123", "\"time\":-1"),
            sample.replace("\"config\":", "\"config\":{},\"config\":"),
            sample.replace("\"shield\"", "\"other\""), sample.replace("{\"example\":\"example\"}", "[]"),
        )
        for (text in cases) assertTrue(runCatching { source(text) }.isFailure)
        val invalidUtf8 = sample.toByteArray().apply { this[sample.indexOf("opaque-marker")] = 0xff.toByte() }
        assertTrue(runCatching { PhoneConfig.read(invalidUtf8.inputStream()) }.isFailure)
        val big = sample.padEnd(PhoneConfig.LIMIT + 1, ' ')
        assertTrue(runCatching { source(big) }.isFailure)
        assertTrue(data.all.isEmpty())
    }

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun waitFor(reason: String, predicate: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 8_000
        while (SystemClock.elapsedRealtime() < end) {
            if (ui(predicate)) return
            SystemClock.sleep(50)
        }
        error(reason)
    }

    @Test fun remotePreviewCancelConfirmRestore() {
        val host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        val opens = AtomicInteger()
        val uri = Uri.parse("content://test.local/synthetic.json")
        val bytes = sample.toByteArray()
        val importer = PhoneConfigImport(host, data) {
            opens.incrementAndGet()
            bytes.inputStream()
        }
        fun open(undo: Boolean = false) {
            ui { importer.preview(if (undo) null else uri) }
            waitFor("未显示确认窗口") {
                importer.dialog?.let {
                    it.positiveButton?.isShown == true && it.negativeButton?.hasFocus() == true
                } == true
            }
            ui {
                val dialog = checkNotNull(importer.dialog)
                assertTrue(checkNotNull(dialog.negativeButton).hasFocus())
                val message = dialog.bodyText
                assertTrue("弹幕字号" in message && "opaque-marker" !in message)
            }
        }
        fun choose(positive: Boolean) {
            ui {
                val d = checkNotNull(importer.dialog)
                checkNotNull(if (positive) d.positiveButton else d.negativeButton).performClick()
            }
            waitFor("预览未结束") { importer.dialog == null }
        }
        try {
            inst.waitForIdleSync()
            open()
            choose(positive = false)
            assertTrue(data.all.isEmpty())
            assertEquals(1, opens.get())
            open()
            choose(positive = true)
            assertEquals(3, opens.get())
            assertEquals(18, data.getInt("size", -1))
            open(undo = true)
            choose(positive = true)
            assertTrue(data.all.isEmpty())
            assertEquals(3, opens.get())
            assertArrayEquals(sample.toByteArray(), bytes)
        } finally {
            ui {
                importer.stop()
                host.finish()
            }
        }
    }
}
