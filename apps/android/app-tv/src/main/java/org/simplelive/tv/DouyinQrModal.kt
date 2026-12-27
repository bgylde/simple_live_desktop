package org.simplelive.tv

import android.app.Activity
import android.net.Uri
import android.os.SystemClock
import android.view.Gravity
import android.view.View
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import android.widget.LinearLayout
import org.simplelive.android.DouyinLoginFrame
import org.simplelive.android.collectLoginCookies
import org.simplelive.android.configureLogin
import org.simplelive.android.isAllowedHost
import uniffi.simple_live_ffi.accountValidateCookies
import uniffi.simple_live_ffi.accountWebConfig

/** 仅在打开抖音扫码弹窗时创建 WebView，扫码与后续验证共用同一页面。 */
internal class DouyinQrModal(host: Activity, private val verify: (ByteArray) -> Unit) :
    TvModal(host, secure = true) {
    private val config = accountWebConfig("douyin")
    private val allowed = config.allowedHosts.toSet()
    private val view = WebView(host)
    private val frame = DouyinLoginFrame(view, qrMode = true)
    private val loading = host.label("正在加载官方二维码…", 14, secondary).apply { gravity = Gravity.CENTER }
    private val refresh = host.modalButton("刷新二维码", primary = true) { load() }
    private val expand = host.modalButton("展开完整页面") { frame.expand() }
    private val close = host.modalButton("取消") { cancel() }
    private var closed = false
    private var crashed = false
    private var readySince = 0L
    private val poll = object : Runnable {
        override fun run() {
            if (closed || crashed || !isShowing) return
            if (window?.decorView?.hasWindowFocus() == true && !host.isFinishing) {
                val header = collectLoginCookies(config)
                if (header != null && runCatching { accountValidateCookies("douyin", header) }.getOrDefault(false)) {
                    val now = SystemClock.elapsedRealtime()
                    if (readySince == 0L) readySince = now
                    if (now - readySince >= 800) {
                        verify(header.toByteArray())
                        return
                    }
                } else readySince = 0L
            }
            frame.postDelayed(this, 900)
        }
    }

    init {
        val card = modalCard()
        card.addView(headerBar("请用抖音 App 扫码确认", "抖音创作者中心 · creator.douyin.com", siteIcon = "douyin"))
        card.gap(10)
        val slot = FrameLayout(host).apply {
            addView(frame, FrameLayout.LayoutParams(FILL, FILL, Gravity.CENTER))
            addView(loading, FILL, FILL)
        }
        card.addView(slot, LinearLayout.LayoutParams(FILL, 0, 1f))
        card.gap(10)
        val actions = host.row().apply {
            gravity = Gravity.CENTER
            addView(refresh)
            gap(10)
            addView(expand)
            gap(10)
            addView(close)
        }
        card.addView(actions, FILL, WRAP)
        val dm = host.resources.displayMetrics
        val h = minOf(host.dp(482), (dm.heightPixels * .93f).toInt())
        val w = minOf(host.dp(530), (dm.widthPixels * .94f).toInt())
        card.isClickable = true
        backdrop.addView(card, FrameLayout.LayoutParams(w, h, Gravity.CENTER))
        view.configureLogin(config)
        view.webViewClient = object : WebViewClient() {
            @Suppress("OVERRIDE_DEPRECATION") // Android 6 没有带 WebResourceRequest 的回调。
            override fun shouldOverrideUrlLoading(view: WebView, url: String): Boolean =
                !isAllowedHost(Uri.parse(url), allowed)

            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean =
                if (request.isForMainFrame) !isAllowedHost(request.url, allowed) else request.url.scheme != "https"

            override fun onPageStarted(view: WebView, url: String, icon: android.graphics.Bitmap?) {
                if (!isAllowedHost(Uri.parse(url), allowed)) view.stopLoading()
                readySince = 0L
            }

            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                crashed = true
                dismiss()
                return true
            }
        }
    }

    override fun show() {
        super.show()
        refresh.requestFocus()
        val manager = CookieManager.getInstance()
        manager.setAcceptThirdPartyCookies(view, false)
        refresh.isEnabled = false
        expand.isEnabled = false
        manager.removeAllCookies {
            if (isShowing && !closed && !crashed) {
                refresh.isEnabled = true
                expand.isEnabled = true
                refresh.requestFocus()
                load()
                frame.postDelayed(poll, 1200)
            }
        }
    }

    private fun load() {
        if (closed || crashed) return
        readySince = 0L
        frame.beginQr { mode ->
            val full = mode == DouyinLoginFrame.Mode.PAGE
            loading.visibility = if (mode == DouyinLoginFrame.Mode.LOADING) View.VISIBLE else View.GONE
            expand.visibility = if (full) View.GONE else View.VISIBLE
            view.isFocusable = full
            view.isFocusableInTouchMode = full
            if (full) {
                titleView?.text = "请在抖音官方页面完成验证"
                view.requestFocus()
            } else titleView?.text = "请用抖音 App 扫码确认"
        }
        view.loadUrl(config.qrLoginUrl)
    }

    fun release() {
        if (closed) return
        closed = true
        frame.removeCallbacks(poll)
        frame.stop()
        frame.removeView(view)
        if (!crashed) {
            view.stopLoading()
            view.clearHistory()
            view.clearCache(true)
            view.webChromeClient = null
            view.webViewClient = WebViewClient()
        }
        view.destroy()
        WebStorage.getInstance().deleteAllData()
        CookieManager.getInstance().removeAllCookies(null)
    }
}
