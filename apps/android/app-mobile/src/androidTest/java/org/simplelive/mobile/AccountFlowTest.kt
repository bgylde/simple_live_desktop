package org.simplelive.mobile

import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import android.view.accessibility.AccessibilityNodeInfo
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
import org.simplelive.bridge.AccountStore
import uniffi.simple_live_ffi.AccountStateKind

/** 仅在专用空白模拟器显式指定 isolatedMobile 时启用。账号页不截屏，不输出控件及网页内容。 */
@RunWith(AndroidJUnit4::class)
class AccountFlowTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val app get() = inst.targetContext.applicationContext as MobileApp
    private val ui = MobileUi()
    private lateinit var host: ComponentActivity

    @Before fun setup() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("isolatedMobile") == "true")
        assumeTrue(AccountStore.SITES.none { AccountStore.hasSavedFile(app, it) })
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
            assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("bilibili").state)
        }
    }

    @After fun finish() = ui.close()

    @Test fun smallWindowShowsRejectionWithoutScrollingPastAllPlatforms() {
        open(compact = true)
        ui.tap("登录")
        ui.tap("Cookie 登录")
        ui.input("synthetic=not-a-session")
        ui.tap("验证并登录")
        val feedback = ui.bounds("Cookie 缺少必需字段或格式有误")
        assertTrue(feedback.bottom <= ui.bounds("登录").top)
        assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("bilibili").state)
    }

    @Test fun guestStaysSignedOutAfterCancelAndInvalidInput() {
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
        ui.waitFor("Cookie 缺少必需字段或格式有误")
        assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("bilibili").state)
    }

    @Test fun douyinVisitorSavesEncryptedAndSignsOutInOneStep() {
        open()
        val fixture = "synthetic%7Cmobile-visitor"
        val file = app.noBackupFilesDir.resolve("simple_live_acct_v2_douyin")
        try {
            ui.scrollTo("抖音")
            ui.tap("抖音")
            ui.tap("Cookie 登录")
            ui.input("ttwid=synthetic; unexpected=field")
            ui.tap("验证并登录")
            ui.waitFor("Cookie 缺少必需字段或格式有误")
            assertFalse(file.exists())

            ui.scrollTo("抖音")
            ui.tap("抖音")
            ui.tap("Cookie 登录")
            ui.input("ttwid=$fixture")
            ui.tap("验证并登录")
            ui.waitFor("自定义访客 ttwid")
            assertEquals(AccountStateKind.AUTHENTICATED, AccountStore.snapshot("douyin").state)
            assertTrue(file.isFile)
            assertFalse(file.readBytes().decodeToString().contains(fixture))

            ui.scrollTo("退出登录")
            ui.tap("退出登录")
            ui.tap("取消")
            ui.waitFor("自定义访客 ttwid")
            ui.tap("退出登录")
            ui.waitFor("退出抖音账号？")
            ui.tap("退出登录")
            ui.waitGone("退出抖音账号？")
            ui.waitUntil("抖音访客未退出") {
                AccountStore.snapshot("douyin").state == AccountStateKind.LOGGED_OUT
            }
            ui.waitGone("自定义访客 ttwid")
            assertFalse(file.exists())
        } finally {
            if (file.exists()) AccountStore.clearForTest(app, "douyin")
        }
    }

    private fun findWebView(view: View): WebView? {
        if (view is WebView) return view
        if (view is ViewGroup) for (i in 0 until view.childCount) {
            findWebView(view.getChildAt(i))?.let { return it }
        }
        return null
    }

    // WebView 的虚拟节点可能标记为可见，实际却被裁成零宽度。只匹配登录选项，不读取表单。
    private fun hasLoginOption(node: AccessibilityNodeInfo, label: String, inPage: Boolean = false): Boolean {
        val web = inPage || node.className == "android.webkit.WebView"
        if (web && node.isVisibleToUser && !node.isEditable &&
            (node.text?.contains(label) == true || node.contentDescription?.contains(label) == true)
        ) {
            val bounds = android.graphics.Rect()
            node.getBoundsInScreen(bounds)
            if (!bounds.isEmpty) return true
        }
        repeat(node.childCount) { i ->
            val child = node.getChild(i) ?: return@repeat
            if (hasLoginOption(child, label, web)) return true
        }
        return false
    }

    @Test fun douyinWebAndQrShowLoginAndCanBeCancelled() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("guestNetwork") == "true")
        open()
        for ((mode, label) in listOf("网页登录" to "验证码", "扫码登录" to "扫码登录")) {
            ui.scrollTo("抖音")
            ui.tap("抖音")
            ui.tap(mode)
            val end = SystemClock.elapsedRealtime() + 45_000
            var visible = false
            while (!visible && SystemClock.elapsedRealtime() < end) {
                val root = inst.uiAutomation.rootInActiveWindow
                visible = root != null && root.packageName == inst.targetContext.packageName &&
                    hasLoginOption(root, label)
                if (!visible) SystemClock.sleep(400)
            }
            inst.runOnMainSync {
                val view = checkNotNull(findWebView(host.window.decorView))
                assertTrue(view.isShown && view.url?.startsWith("https://creator.douyin.com/") == true)
                assertTrue("抖音$mode 未显示登录选项", visible)
            }
            ui.tap("返回")
            ui.waitFor("登录")
            assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("douyin").state)
        }
    }

    @Test fun webSignInCanBeCancelledWithoutSession() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("guestNetwork") == "true")
        open()
        ui.tap("登录")
        ui.tap("网页登录")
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
        assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("bilibili").state)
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
        assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("bilibili").state)
        assertFalse(ui.has("哔哩哔哩扫码登录"))
    }
}
