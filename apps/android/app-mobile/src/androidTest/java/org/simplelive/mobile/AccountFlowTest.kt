package org.simplelive.mobile

import android.content.Intent
import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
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
import org.simplelive.android.DouyinLoginFrame
import org.simplelive.bridge.AccountStore
import java.util.concurrent.atomic.AtomicBoolean
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.accountValidateCookies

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

    // 部分 WebView 不暴露经过外层缩放的虚拟节点。仅检查固定标签的可见性，
    // 将 CSS 坐标投影到实际裁剪框，测试进程只接收布尔值。
    private fun checkLoginLabel(label: String, visible: AtomicBoolean) {
        require(label == "验证码" || label == "扫码登录")
        inst.runOnMainSync {
            val view = findWebView(host.window.decorView) ?: return@runOnMainSync
            if (!view.isShown || view.url?.startsWith("https://creator.douyin.com/") != true) return@runOnMainSync
            val frame = view.parent as? DouyinLoginFrame ?: return@runOnMainSync
            val script = """
                (() => {
                    const sx = ${view.width * view.scaleX} / innerWidth;
                    const sy = ${view.height * view.scaleY} / innerHeight;
                    return [...document.querySelectorAll('span,p,div,h1,h2,h3,button,a,label')].some(el => {
                        if (el.childElementCount || el.isContentEditable || !el.textContent.includes('$label')) return false;
                        const r = el.getBoundingClientRect();
                        const x = r.left + r.width / 2, y = r.top + r.height / 2;
                        const px = x * sx + ${view.translationX}, py = y * sy + ${view.translationY};
                        return r.width > 0 && r.height > 0 && px > 0 && px < ${frame.width} &&
                            py > 0 && py < ${frame.height} && el.contains(document.elementFromPoint(x, y));
                    });
                })()
            """.trimIndent()
            view.evaluateJavascript(script) { if (it == "true") visible.set(true) }
        }
    }

    @Test fun douyinWebShowsLoginAndCanBeCancelled() = checkDouyin("网页登录", "验证码")

    @Test fun douyinQrKeepsOriginalWebViewOnExpand() = checkDouyin("扫码登录", "扫码登录")

    private fun checkDouyin(mode: String, label: String) {
        assumeTrue(InstrumentationRegistry.getArguments().getString("guestNetwork") == "true")
        open()
        ui.scrollTo("抖音")
        ui.tap("抖音")
        ui.tap(mode)
        ui.waitUntil("抖音登录页未解除防截屏") {
            var unprotected = false
            inst.runOnMainSync { unprotected = host.window.attributes.flags and FLAG_SECURE == 0 }
            unprotected
        }
        if (mode == "扫码登录") {
            ui.waitFor("展开完整页面")
            val end = SystemClock.elapsedRealtime() + 65_000
            var qr: WebView? = null
            while (qr == null && SystemClock.elapsedRealtime() < end) {
                inst.runOnMainSync {
                    val view = findWebView(host.window.decorView) ?: return@runOnMainSync
                    val frame = view.parent as DouyinLoginFrame
                    if (frame.mode == DouyinLoginFrame.Mode.QR) {
                        val box = checkNotNull(view.clipBounds)
                        assertTrue(view.alpha == 1f && view.isShown)
                        assertTrue(box.width() > 0 && box.height() > 0)
                        assertTrue(box.width() * view.scaleX <= frame.width + 1)
                        assertTrue(box.height() * view.scaleY <= frame.height + 1)
                        qr = view
                    }
                }
                if (qr == null) SystemClock.sleep(300)
            }
            assertNotNull("未找到完整扫码区", qr)
            ui.tap("展开完整页面", waitForIdle = false)
            ui.waitFor("定位登录区域")
            inst.runOnMainSync {
                val same = checkNotNull(findWebView(host.window.decorView))
                assertSame(qr, same)
                assertNull(same.clipBounds)
            }
        }
        val end = SystemClock.elapsedRealtime() + 65_000
        val labelVisible = AtomicBoolean(false)
        var visible = false
        while (!visible && SystemClock.elapsedRealtime() < end) {
            val root = inst.uiAutomation.rootInActiveWindow
            visible = root != null && root.packageName == inst.targetContext.packageName &&
                (labelVisible.get() || hasLoginOption(root, label))
            if (!visible) checkLoginLabel(label, labelVisible)
            if (!visible) SystemClock.sleep(400)
        }
        var initialScale = 0f
        inst.runOnMainSync {
            val view = checkNotNull(findWebView(host.window.decorView))
            assertTrue(view.isShown && view.url?.startsWith("https://creator.douyin.com/") == true)
            assertFalse(view.settings.userAgentString.contains("Mobile"))
            assertTrue(view.settings.useWideViewPort)
            assertTrue("抖音$mode 未显示登录选项", visible)
            initialScale = view.scaleX
            val frame = view.parent as View
            if (mode == "网页登录") assertTrue(view.width * initialScale >= 2f * minOf(frame.width, frame.height))
        }
        // 网页的持续动画可能让主队列一直不空闲，直接等待视图缩放生效。
        fun changeZoom(button: String, checkScale: (Float) -> Boolean) {
            ui.tap(button, waitForIdle = false)
            ui.waitUntil("抖音$button 未生效") {
                var applied = false
                inst.runOnMainSync {
                    applied = checkScale(checkNotNull(findWebView(host.window.decorView)).scaleX)
                }
                applied
            }
        }
        changeZoom("放大登录页") { it > initialScale }
        changeZoom("定位登录区域") { it == initialScale }
        changeZoom("缩小登录页") { it < initialScale }
        ui.tap("返回")
        ui.waitFor("登录")
        inst.runOnMainSync {
            assertTrue(host.window.attributes.flags and FLAG_SECURE != 0)
        }
        assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("douyin").state)
        assertFalse(AccountStore.hasSavedFile(app, "douyin"))
    }

    @android.annotation.SuppressLint("SetJavaScriptEnabled")
    @Test fun douyinIdentityCheckExpandsWithoutReloading() {
        lateinit var frame: DouyinLoginFrame
        lateinit var web: WebView
        host = ui.show {
            androidx.compose.ui.viewinterop.AndroidView(factory = { context ->
                web = WebView(context).apply {
                    settings.blockNetworkLoads = true
                    settings.javaScriptEnabled = true
                    settings.useWideViewPort = true
                }
                frame = DouyinLoginFrame(web, true)
                frame.beginQr {}
                // 离线合成页面，无登录请求、二维码数据或表单。
                web.loadDataWithBaseURL("https://creator.douyin.com/", """
                    <meta name="viewport" content="width=device-width,initial-scale=1">
                    <div style="position:absolute;left:510px;top:300px;width:180px;text-align:center">扫码登录</div>
                    <canvas width="180" height="180" style="position:absolute;left:510px;top:360px"></canvas>
                """.trimIndent(), "text/html", "utf-8", "https://creator.douyin.com/")
                frame
            }, modifier = Modifier.sizeIn(maxWidth = 240.dp, maxHeight = 240.dp),
                onReset = null, onRelease = { it.stop(); it.removeView(web); web.destroy() })
        }
        fun awaitMode(expected: DouyinLoginFrame.Mode) {
            ui.waitUntil("未进入预期扫码状态 $expected") {
                var ok = false
                inst.runOnMainSync { ok = frame.mode == expected }
                ok
            }
        }
        awaitMode(DouyinLoginFrame.Mode.QR)
        inst.runOnMainSync {
            assertNotNull(web.clipBounds)
            web.evaluateJavascript("document.body.appendChild(document.createElement('h2')).textContent='身份验证'", null)
        }
        awaitMode(DouyinLoginFrame.Mode.PAGE)
        inst.runOnMainSync {
            assertSame(frame, web.parent)
            assertNull(web.clipBounds)
            assertEquals(1f, web.alpha, 0f)
        }
    }

    @Test fun douyinPinchAndPanWorkEvenWhenPageZoomIsDisabled() {
        inst.runOnMainSync {
            val view = WebView(inst.targetContext)
            view.settings.setSupportZoom(false)
            val frame = DouyinLoginFrame(view, qrMode = true)
            try {
                val density = view.resources.displayMetrics.density
                val width = (320 * density).toInt()
                val height = (480 * density).toInt()
                fun exact(size: Int) = View.MeasureSpec.makeMeasureSpec(size, View.MeasureSpec.EXACTLY)
                frame.measure(exact(width), exact(height))
                frame.layout(0, 0, width, height)
                val initial = view.scaleX
                val start = SystemClock.uptimeMillis()
                var time = start
                fun send(action: Int, vararg xs: Float) {
                    val ids = Array(xs.size) { i -> MotionEvent.PointerProperties().apply {
                        id = i
                        toolType = MotionEvent.TOOL_TYPE_FINGER
                    } }
                    val points = Array(xs.size) { i -> MotionEvent.PointerCoords().apply {
                        x = xs[i] * width
                        y = height / 2f
                        pressure = 1f
                    } }
                    val e = MotionEvent.obtain(start, time, action, xs.size, ids, points, 0, 0,
                        1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
                    try { frame.dispatchTouchEvent(e) } finally { e.recycle() }
                    time += 16
                }
                val second = 1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT
                send(MotionEvent.ACTION_DOWN, .3f)
                send(MotionEvent.ACTION_POINTER_DOWN or second, .3f, .7f)
                send(MotionEvent.ACTION_MOVE, .2f, .8f)
                send(MotionEvent.ACTION_MOVE, .1f, .9f)
                send(MotionEvent.ACTION_POINTER_UP or second, .1f, .9f)
                send(MotionEvent.ACTION_UP, .1f)
                assertTrue(view.scaleX > initial)
                val left = view.translationX
                send(MotionEvent.ACTION_DOWN, .3f)
                send(MotionEvent.ACTION_MOVE, .5f)
                send(MotionEvent.ACTION_MOVE, .7f)
                send(MotionEvent.ACTION_UP, .7f)
                assertTrue(view.translationX > left)
                frame.focusLogin()
                assertEquals(initial, view.scaleX, 0.001f)
            } finally {
                frame.removeView(view)
                view.destroy()
            }
        }
    }

    @Test fun douyuMobileCookiesNeedTheCompleteLoginToken() {
        val mobile = "dy_did=web; m_did=mobile; dy_did=web; m_uid=42; acf_dmjwt_token=d.e.f"
        assertFalse(accountValidateCookies("douyu", mobile))
        assertFalse(accountValidateCookies("douyu", "$mobile; acf_jwt_token=a.b…c.d"))
        assertTrue(accountValidateCookies("douyu", "$mobile; acf_jwt_token=a.b.c"))
        assertTrue(accountValidateCookies("douyu", "acf_uid=42; acf_auth=fixture"))
        assertFalse(AccountStore.hasSavedFile(app, "douyu"))
    }

    @Test fun douyuLoginPageCanBeCancelledWithoutSavingAGuest() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("guestNetwork") == "true")
        open()
        ui.scrollTo("斗鱼")
        ui.tap("斗鱼")
        ui.tap("网页登录")
        ui.waitFor("passport.douyu.com")
        ui.waitUntil("未载入斗鱼官方登录页") {
            var ready = false
            inst.runOnMainSync {
                val view = findWebView(host.window.decorView)
                ready = view?.progress == 100 && view.url?.startsWith("https://passport.douyu.com/") == true
            }
            ready
        }
        ui.tap("完成登录")
        ui.waitFor("未检测到登录结果，请先在网页中完成验证")
        ui.tap("返回")
        ui.waitFor("登录")
        assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot("douyu").state)
        assertFalse(AccountStore.hasSavedFile(app, "douyu"))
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
        for ((site, name) in listOf("bilibili" to "哔哩哔哩", "douyu" to "斗鱼", "huya" to "虎牙")) {
            ui.scrollTo(name)
            ui.tap(name)
            ui.tap("扫码登录")
            ui.waitFor("${name}扫码登录")
            ui.waitFor("请使用${name}客户端扫码")
            inst.runOnMainSync {
                assertNull(findWebView(host.window.decorView))
                assertEquals(0, host.window.attributes.flags and FLAG_SECURE)
            }
            if (site == "bilibili") {
                // 用空白页面模拟切去扫码，跨过一次轮询再返回。
                val monitor = inst.addMonitor(ComponentActivity::class.java.name, null, false)
                inst.runOnMainSync { host.startActivity(Intent(host, ComponentActivity::class.java)) }
                val scanner = checkNotNull(inst.waitForMonitorWithTimeout(monitor, 8_000L))
                try {
                    SystemClock.sleep(3_300)
                } finally {
                    inst.runOnMainSync { scanner.finish() }
                }
                ui.waitFor("${name}扫码登录")
            }
            ui.tap("取消")
            ui.waitGone("${name}扫码登录")
            ui.waitUntil("关闭扫码弹窗未恢复防截屏") {
                var secured = false
                inst.runOnMainSync { secured = host.window.attributes.flags and FLAG_SECURE != 0 }
                secured
            }
            SystemClock.sleep(3300)
            assertEquals(AccountStateKind.LOGGED_OUT, AccountStore.snapshot(site).state)
            assertFalse(AccountStore.hasSavedFile(app, site))
            assertFalse(ui.has("${name}扫码登录"))
        }
    }
}
