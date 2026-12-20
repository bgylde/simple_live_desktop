package org.simplelive.mobile

import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import android.webkit.WebView
import androidx.activity.ComponentActivity
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.DouyinCredentials
import uniffi.simple_live_ffi.biliSignedIn

/** 仅在专用空白模拟器显式指定 isolatedMobile 时启用。账号页不截屏，不输出控件及网页内容。 */
@RunWith(AndroidJUnit4::class)
class AccountFlowTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val app get() = inst.targetContext.applicationContext as MobileApp
    private val ui = MobileUi()
    private lateinit var host: ComponentActivity
    private val visitorFile get() = app.noBackupFilesDir.resolve("simple_live_douyin_visitor_v1")

    @Before fun setup() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("isolatedMobile") == "true")
        assumeTrue(!app.noBackupFilesDir.resolve("simple_live_bili_v1").exists() && !visitorFile.exists())
    }

    private fun open(compact: Boolean = false) {
        host = ui.show {
            if (compact) {
                Box { Box(Modifier.sizeIn(maxWidth = 320.dp, maxHeight = 428.dp)) { Accounts(app) {} } }
            } else Accounts(app) {}
        }
        ui.waitFor("登录")
        inst.runOnMainSync {
            assertTrue(host.window.attributes.flags and FLAG_SECURE != 0)
            assertFalse(biliSignedIn())
        }
    }

    @After fun finish() = ui.close()

    @Test fun smallWindowShowsRejectionWithoutScrollingPastAllPlatforms() {
        open(compact = true)
        ui.tap("登录")
        ui.tap("Cookie 登录")
        ui.input("synthetic=not-a-session")
        ui.tap("验证并登录")
        val feedback = ui.bounds("无法核验账号，请检查登录信息")
        assertTrue(feedback.bottom <= ui.bounds("登录").top)
        assertFalse(biliSignedIn())
    }

    @Test fun guestStaysSignedOutAfterCancelInvalidInputAndEmptyRestore() {
        open()
        ui.tap("登录")
        ui.waitFor("网页登录")
        ui.waitFor("扫码登录")
        ui.tap("Cookie 登录")
        ui.input("synthetic=not-a-session")
        ui.tap("取消")
        ui.tap("登录")
        ui.tap("Cookie 登录")
        assertFalse(ui.enabled("验证并登录"))
        ui.input("synthetic=not-a-session")
        ui.tap("验证并登录")
        ui.waitFor("无法核验账号，请检查登录信息")
        assertFalse(biliSignedIn())
        ui.tap("恢复登录")
        ui.waitFor("本机未保存登录信息")
        assertFalse(biliSignedIn())
    }

    @Test fun visitorRejectsExtraFieldsAndClearsEncryptedValue() {
        open()
        val fixture = "synthetic%7Cmobile-visitor"
        try {
            ui.scrollTo("抖音")
            ui.tap("抖音")
            ui.input("ttwid=synthetic; unexpected=field")
            ui.tap("加密保存并使用")
            ui.waitFor("请输入单个有效的 ttwid")
            assertFalse(visitorFile.exists())
            ui.scrollTo("抖音")
            ui.tap("抖音")
            ui.input("ttwid=$fixture")
            ui.tap("加密保存并使用")
            ui.waitFor("已自定义 ttwid")
            assertEquals(DouyinCredentials.Status.CUSTOM, DouyinCredentials.status(app))
            assertFalse(visitorFile.readBytes().decodeToString().contains(fixture))
            ui.tap("清除自定义 ttwid")
            ui.tap("取消")
            ui.waitFor("已自定义 ttwid")
            ui.tap("清除自定义 ttwid")
            ui.tap("确定")
            ui.waitFor("使用默认访客")
            assertFalse(visitorFile.exists())
            assertEquals(DouyinCredentials.Status.DEFAULT, DouyinCredentials.status(app))
        } finally {
            if (visitorFile.exists()) DouyinCredentials.clear(app)
        }
    }

    @Test fun webSignInCanBeCancelledWithoutSession() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("guestNetwork") == "true")
        open()
        ui.tap("登录")
        ui.tap("网页登录")
        // 只检查宿主的加载状态，不读网页内容、表单或 Cookie。
        fun findWebView(view: View): WebView? {
            if (view is WebView) return view
            if (view is ViewGroup) for (i in 0 until view.childCount) {
                findWebView(view.getChildAt(i))?.let { return it }
            }
            return null
        }
        val end = SystemClock.elapsedRealtime() + 45_000
        var ready = false
        while (!ready && SystemClock.elapsedRealtime() < end) {
            inst.runOnMainSync {
                val view = findWebView(host.window.decorView)
                ready = view != null && view.isShown && view.progress == 100 &&
                    view.url?.startsWith("https://passport.bilibili.com/") == true
            }
            if (!ready) SystemClock.sleep(200)
        }
        assertTrue("未载入官方登录页", ready)
        ui.waitFor("刷新登录页")
        assertFalse(ui.has("无法载入登录页，请刷新或改用扫码登录"))
        ui.tap("完成登录")
        ui.waitFor("未检测到登录结果，请先在网页中完成验证")
        ui.tap("返回")
        ui.waitFor("登录")
        assertFalse(biliSignedIn())
    }

    @Test fun qrSignInCanBeCancelledBeforeApproval() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("guestNetwork") == "true")
        open()
        ui.tap("登录")
        ui.tap("扫码登录")
        ui.waitFor("哔哩哔哩扫码登录")
        ui.waitFor("请使用哔哩哔哩客户端扫码")
        ui.tap("取消")
        ui.waitFor("登录")
        SystemClock.sleep(3300)
        assertFalse(biliSignedIn())
        assertFalse(ui.has("哔哩哔哩扫码登录"))
    }
}
