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
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.DavAddressInfo
import uniffi.simple_live_ffi.DavSyncModeFfi
import uniffi.simple_live_ffi.DavSyncResultFfi
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.SyncReportFfi

/** 空白手机宿主，使用实际列表预览和统一 WebDAV 配置/同步弹窗。无需局域网监听或真实 WebDAV。 */
@RunWith(AndroidJUnit4::class)
class SyncDialogDeviceTest {
    private val ui = MobileUi()
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val library = Library(":memory:") { throw AssertionError("临时库操作失败", it) }
    private lateinit var exchange: Exchange
    private lateinit var dav: WebDav
    private val changes = AtomicInteger()
    private val confirmed = AtomicInteger()
    private val tests = AtomicInteger()
    private val syncs = AtomicInteger()
    @Volatile private var lastMode: DavSyncModeFfi? = null
    private val fake = object : DavTransport {
        override fun validate(request: SiteRequest, input: String): DavAddressInfo =
            DavAddressInfo(input.trim(), input.trim().startsWith("http://", ignoreCase = true), false)

        override fun test(request: SiteRequest, address: String, user: String, secret: ByteArray): DavAddressInfo {
            check(address == "https://dav.invalid/mobile/" && user.isEmpty() && secret.isEmpty())
            tests.incrementAndGet()
            return DavAddressInfo(address, false, false)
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
            check(address == "https://dav.invalid/mobile/")
            lastMode = mode
            syncs.incrementAndGet()
            return DavSyncResultFfi.Synced(
                SyncReportFfi(
                    localAdded = 0,
                    localUpdated = 0,
                    localRemoved = 0,
                    remoteAdded = 1,
                    remoteUpdated = 0,
                    remoteRemoved = 0,
                    localChanged = false,
                    remoteChanged = true,
                    summary = "已同步：云端新增 1 项",
                )
            )
        }
    }

    private fun <T> db(work: (LiveLibrary) -> T): T {
        val result = CompletableFuture<T>()
        library.run(work, { result.completeExceptionally(it) }) { result.complete(it) }
        return result.get(8, TimeUnit.SECONDS)
    }

    @Before fun open() {
        WebDavStore.clear(inst.targetContext)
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
                    Button(onClick = { dav.connect() }) { Text("连接并同步") }
                }
            }
            ui.waitFor("连接并同步")
        } finally {
            app.unregisterActivityLifecycleCallbacks(callback)
        }
    }

    @After fun close() {
        try {
            WebDavStore.clear(inst.targetContext)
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
        ui.waitFor("连接并同步")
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

    @Test fun webDavConfigureSyncAndOverwriteConfirmationWork() {
        ui.tap("连接并同步")
        ui.waitFor("配置 WebDAV")
        inst.runOnMainSync {
            val window = checkNotNull(dav.visibleDialog?.window)
            assertTrue(window.attributes.flags and WindowManager.LayoutParams.FLAG_SECURE != 0)
        }
        ui.input("https://dav.invalid/mobile/")
        ui.tap("测试并保存")
        ui.waitUntil("未保存 WebDAV 配置") { tests.get() == 1 && confirmed.get() == 1 }
        assertTrue(WebDavStore.load(inst.targetContext).configured)

        ui.tap("连接并同步")
        ui.waitUntil("未完成双向同步") { syncs.get() == 1 && confirmed.get() == 2 }
        assertEquals(DavSyncModeFfi.BIDIRECTIONAL, lastMode)

        inst.runOnMainSync { dav.confirmOverwrite(push = true) }
        ui.waitFor("用本机覆盖云端？")
        ui.tap("取消")
        assertEquals(1, syncs.get())

        inst.runOnMainSync { dav.confirmOverwrite(push = true) }
        ui.waitFor("用本机覆盖云端？")
        ui.tap("确认覆盖")
        ui.waitUntil("未执行覆盖同步") { syncs.get() == 2 }
        assertEquals(DavSyncModeFfi.PUSH_OVERWRITE, lastMode)
    }
}
