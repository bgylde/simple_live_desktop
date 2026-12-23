package org.simplelive.mobile

import android.app.Activity
import android.app.Application
import android.os.Bundle
import android.view.WindowManager
import android.widget.TextView
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.Button
import androidx.compose.material3.Text
import androidx.compose.ui.Alignment
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.DavTransport
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.DavPlan
import uniffi.simple_live_ffi.DavReview
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.SiteRequest

/** 空白手机宿主，使用实际列表预览和确认弹窗。无需方向键、局域网监听或真实 WebDAV。 */
@RunWith(AndroidJUnit4::class)
class SyncDialogDeviceTest {
    private val ui = MobileUi()
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val library = Library(":memory:") { throw AssertionError("临时库操作失败", it) }
    private lateinit var exchange: Exchange
    private lateinit var dav: WebDav
    private val changes = AtomicInteger()
    private val confirmed = AtomicInteger()
    private val reads = AtomicInteger()
    private val uploads = AtomicInteger()
    private val releases = AtomicInteger()
    private val fake = object : DavTransport {
        @Volatile private var latest: DavPlan? = null
        override fun read(request: SiteRequest, db: LiveLibrary, address: String, user: String,
                          secret: ByteArray, list: Kind): DavReview {
            check(address == "https://dav.invalid/mobile/" && user.isEmpty() && secret.isEmpty())
            reads.incrementAndGet()
            val plan = object : DavPlan(NoHandle) {
                override fun close() {
                    releases.incrementAndGet()
                    super.close()
                }
            }
            latest = plan
            return DavReview("本机 1 项 · 远端 1 项", "替换整个远端 ZIP。", emptyList(), false, plan)
        }

        override fun upload(request: SiteRequest, plan: DavPlan) {
            check(plan === latest)
            uploads.incrementAndGet()
        }
    }

    private fun <T> db(work: (LiveLibrary) -> T): T {
        val result = CompletableFuture<T>()
        library.run(work, { result.completeExceptionally(it) }) { result.complete(it) }
        return result.get(8, TimeUnit.SECONDS)
    }

    @Before fun open() {
        db { it.saveKeywords("""["原词"]""".toByteArray()) }
        // 文件选择器回调必须在宿主进入 STARTED 前注册。
        val app = inst.targetContext.applicationContext as Application
        val callback = object : Application.ActivityLifecycleCallbacks {
            override fun onActivityCreated(activity: Activity, state: Bundle?) {
                if (activity is ComponentActivity && activity.javaClass == ComponentActivity::class.java) {
                    exchange = Exchange(activity, library, onChanged = { changes.incrementAndGet() })
                    dav = WebDav(activity, library, fake, onUploaded = { confirmed.incrementAndGet() })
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
            ui.show {
                Box(contentAlignment = Alignment.Center) {
                    Button(onClick = { dav.connect() }) { Text("连接并预览") }
                }
            }
            ui.waitFor("连接并预览")
        } finally {
            app.unregisterActivityLifecycleCallbacks(callback)
        }
    }

    @After fun close() {
        try {
            inst.runOnMainSync {
                if (::exchange.isInitialized) exchange.stop()
                if (::dav.isInitialized) dav.stop()
            }
            ui.close()
        } finally {
            library.close()
        }
    }

    @Test fun lanOverlaySuggestionCanBeCancelledThenMergedAndUndone() {
        fun receive() {
            val preview = db { it.preview(Kind.KEYWORDS, """["新词"]""".toByteArray()) }
                .copy(sourceIp = "192.0.2.1", requestedOverlay = true)
            inst.runOnMainSync { exchange.preview(preview) }
            ui.waitFor("确认合并")
            inst.runOnMainSync {
                val dialog = checkNotNull(exchange.visibleDialog)
                val message = dialog.findViewById<TextView>(android.R.id.message)
                assertTrue(message?.text?.contains("对方建议覆盖，未自动写入") == true)
            }
        }
        receive()
        ui.tap("整表覆盖…")
        ui.waitFor("确认覆盖")
        assertEquals(listOf("原词"), db { it.keywords() })
        ui.tap("取消")
        ui.waitFor("连接并预览")
        assertEquals(0, changes.get())
        assertEquals(listOf("原词"), db { it.keywords() })
        receive()
        ui.tap("确认合并")
        ui.waitUntil("合并未提交") { changes.get() == 1 }
        assertEquals(setOf("原词", "新词"), db { it.keywords().toSet() })
        inst.runOnMainSync { exchange.confirmUndo() }
        ui.tap("撤销")
        ui.waitUntil("合并未撤销") { changes.get() == 2 }
        assertEquals(listOf("原词"), db { it.keywords() })
    }

    @Test fun webDavRequiresANewPreviewAndConfirmationAfterCancellation() {
        fun preview() {
            ui.tap("连接并预览")
            ui.waitFor("读取预览")
            ui.input("https://dav.invalid/mobile/")
            ui.tap("读取预览")
            ui.waitFor("上传…")
            inst.runOnMainSync {
                val window = checkNotNull(dav.visibleDialog?.window)
                assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
            }
            ui.tap("上传…")
            ui.waitFor("确认上传")
            assertEquals(0, uploads.get())
        }
        preview()
        ui.tap("取消")
        ui.waitUntil("取消后未释放预览") { releases.get() == 1 }
        assertEquals(0, confirmed.get())
        preview()
        assertEquals(2, reads.get())
        ui.tap("确认上传")
        ui.waitUntil("上传计划未完成") { confirmed.get() == 1 && releases.get() == 2 }
        assertEquals(1, uploads.get())
        assertEquals(listOf("原词"), db { it.keywords() })
    }
}
