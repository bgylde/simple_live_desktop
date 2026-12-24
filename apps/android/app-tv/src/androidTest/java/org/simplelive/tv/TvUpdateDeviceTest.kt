package org.simplelive.tv

import android.content.Intent
import android.os.SystemClock
import android.view.KeyEvent
import androidx.core.content.FileProvider
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.io.File
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import okhttp3.Call
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import okhttp3.ResponseBody
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.UpdatePrompt
import uniffi.simple_live_ffi.TvUpdateApk

@RunWith(AndroidJUnit4::class)
class TvUpdateDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val context = inst.targetContext
    private lateinit var host: MainActivity
    private val version = BuildConfig.VERSION_CODE + 1L
    private val apk = TvUpdateApk("https://github.com/example/test.apk", 3uL, null)
    private val prompt = UpdatePrompt("1.2.3", version, "修复播放", "https://github.com/example", apk)

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun await(check: () -> Boolean) {
        val until = SystemClock.elapsedRealtime() + 15_000
        do {
            if (ui(check)) return
            SystemClock.sleep(40)
        } while (SystemClock.elapsedRealtime() < until)
        fail("未出现预期的更新状态")
    }

    private fun start(body: () -> ResponseBody): Call {
        host = inst.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        val client = OkHttpClient.Builder().addInterceptor { chain ->
            Response.Builder().request(chain.request()).protocol(Protocol.HTTP_1_1)
                .code(200).message("OK").body(body()).build()
        }.build()
        val call = client.newCall(Request.Builder().url(apk.url).build())
        ui {
            host.updateInstaller = TvUpdateInstaller(host) { call }
            host.updateInstaller.show(prompt)
            val dialog = checkNotNull(host.dialogs.visibleDialog)
            assertEquals("打开发布页", dialog.neutralButton?.text)
            assertEquals("下载并安装", dialog.positiveButton?.text)
            dialog.positiveButton?.performClick()
        }
        return call
    }

    @After fun finish() {
        if (::host.isInitialized) ui { host.finish() }
    }

    @Test fun backCancelsDownloadAndIgnoresLateResponse() {
        val started = CountDownLatch(1)
        val release = CountDownLatch(1)
        val call = start {
            started.countDown()
            release.await(15, TimeUnit.SECONDS)
            "abc".toResponseBody()
        }
        try {
            assertTrue(started.await(10, TimeUnit.SECONDS))
            await { host.dialogs.visibleDialog?.negativeButton?.hasWindowFocus() == true }
            inst.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            await { call.isCanceled() && host.dialogs.visibleDialog == null }
        } finally {
            release.countDown()
        }
        await { context.cacheDir.listFiles().orEmpty().none { it.name.startsWith("tv-update-") } }
        assertNull(ui { host.dialogs.visibleDialog })
    }

    @Test fun invalidApkOffersRetryAndNeverPublishesPartialFile() {
        start { "abc".toResponseBody() }
        await { host.dialogs.visibleDialog?.positiveButton?.text == "重新下载" }
        assertTrue(ui { host.dialogs.visibleDialog?.bodyText.orEmpty().contains("校验失败") })
        assertFalse(context.updateFile(version).exists())
        val current = File(context.applicationInfo.sourceDir)
        assertThrows(IllegalArgumentException::class.java) { context.verifyTvApk(current, version) }
        assertThrows(IllegalArgumentException::class.java) { context.verifyTvApk(current, version - 1) }
    }

    @Test fun installerGetsReadOnlyAccessToUpdateDirectory() {
        val intent = context.installIntent(version)
        assertEquals(Intent.ACTION_VIEW, intent.action)
        assertEquals("application/vnd.android.package-archive", intent.type)
        assertEquals("content", intent.data?.scheme)
        assertEquals("${context.packageName}.updates", intent.data?.authority)
        assertEquals(Intent.FLAG_GRANT_READ_URI_PERMISSION, intent.flags)
        assertThrows(IllegalArgumentException::class.java) {
            FileProvider.getUriForFile(context, "${context.packageName}.updates", File(context.cacheDir, "other.apk"))
        }
    }
}
