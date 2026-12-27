package org.simplelive.android

import android.annotation.SuppressLint
import android.graphics.Rect
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewConfiguration
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.WebChromeClient
import android.webkit.WebSettings
import android.webkit.WebView
import android.widget.FrameLayout
import uniffi.simple_live_ffi.WebLoginConfig
import kotlin.math.abs

internal fun collectLoginCookies(config: WebLoginConfig): String? {
    val manager = CookieManager.getInstance()
    val map = LinkedHashMap<String, String>()
    for (cookieUrl in config.cookieUrls) {
        val raw = runCatching { manager.getCookie(cookieUrl) }.getOrNull() ?: continue
        for (part in raw.split(';')) {
            val trimmed = part.trim()
            val eq = trimmed.indexOf('=')
            if (eq <= 0) continue
            val name = trimmed.substring(0, eq).trim()
            val value = trimmed.substring(eq + 1).trim()
            if (name.isNotEmpty() && value.isNotEmpty() && !map.containsKey(name)) {
                map[name] = value
            }
        }
    }
    if (map.isEmpty()) return null
    return map.entries.joinToString("; ") { "${it.key}=${it.value}" }
}

@SuppressLint("SetJavaScriptEnabled")
internal fun WebView.configureLogin(config: WebLoginConfig) {
    isSaveEnabled = false
    isSaveFromParentEnabled = false
    if (Build.VERSION.SDK_INT >= 26) {
        importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
    }
    settings.apply {
        config.userAgent?.let {
            userAgentString = it
            useWideViewPort = true
            loadWithOverviewMode = true
            builtInZoomControls = true
            displayZoomControls = false
        }
        // 抖音网页限制缩放，由外层桌面视口统一处理。
        if (config.site == "douyin") setSupportZoom(false)
        javaScriptEnabled = true
        domStorageEnabled = true
        allowFileAccess = false
        allowContentAccess = false
        javaScriptCanOpenWindowsAutomatically = false
        mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
        cacheMode = WebSettings.LOAD_NO_CACHE
        setGeolocationEnabled(false)
    }
    webChromeClient = object : WebChromeClient() {
        override fun onConsoleMessage(message: ConsoleMessage?) = true
    }
}

internal fun isAllowedHost(uri: Uri, allowedHosts: Set<String>): Boolean {
    if (uri.scheme != "https") return false
    if (uri.userInfo != null) return false
    val host = uri.host?.lowercase() ?: return false
    return allowedHosts.any { allowed ->
        val clean = allowed.lowercase()
        host == clean || host.endsWith(".$clean")
    }
}

// 保持创作者中心的桌面布局。外层只变换视图，点击及输入仍由 WebView 处理。
@SuppressLint("ViewConstructor") // 手机与 TV 都传入已有 WebView。
internal class DouyinLoginFrame(private val view: WebView, private val qrMode: Boolean) : FrameLayout(view.context) {
    enum class Mode { LOADING, QR, PAGE }
    var mode = Mode.PAGE
        private set
    private var changed: ((Mode) -> Unit)? = null
    private var generation = 0
    private var deadline = 0L
    private var crop: Rect? = null
    private val script by lazy {
        context.assets.open("douyin_qr.js").bufferedReader().use { it.readText() }
    }
    private val check = Runnable { inspect() }
    private var expanded = false
    private val density = resources.displayMetrics.density
    private val touchSlop = ViewConfiguration.get(context).scaledTouchSlop
    private var lastX = 0f
    private var lastY = 0f
    private val pinch = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScale(detector: ScaleGestureDetector): Boolean {
            zoomBy(detector.scaleFactor, detector.focusX, detector.focusY)
            return true
        }
    }).apply { isQuickScaleEnabled = false }

    init {
        addView(view)
        view.pivotX = 0f
        view.pivotY = 0f
    }

    fun beginQr(onMode: (Mode) -> Unit) {
        require(qrMode)
        stop()
        changed = onMode
        crop = null
        mode = Mode.LOADING
        expanded = false
        view.clipBounds = null
        view.alpha = 0f
        view.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        onMode(mode)
        deadline = SystemClock.elapsedRealtime() + 60_000
        postDelayed(check, 800)
    }

    fun stop() {
        generation++
        removeCallbacks(check)
        changed = null
    }

    fun expand() {
        val notify = changed
        stop()
        mode = Mode.PAGE
        expanded = true
        crop = null
        view.alpha = 1f
        view.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_AUTO
        focusLogin()
        notify?.invoke(mode)
    }

    private fun inspect() {
        if (!isAttachedToWindow || changed == null) return
        if (!hasWindowFocus()) {
            deadline += 1000
            postDelayed(check, 1000)
            return
        }
        if (SystemClock.elapsedRealtime() >= deadline) return expand()
        val token = generation
        postDelayed(check, 1200)
        if (view.url.isNullOrBlank() || view.url == "about:blank") return
        if (view.url?.startsWith("https://creator.douyin.com/") != true) return expand()
        runCatching {
            view.evaluateJavascript(script) { result ->
                if (generation != token || !isAttachedToWindow) return@evaluateJavascript
                if (result == "[0]") return@evaluateJavascript expand()
                val rect = parseRect(result) ?: return@evaluateJavascript
                deadline = SystemClock.elapsedRealtime() + 5000
                if (rect == crop) return@evaluateJavascript
                crop = rect
                mode = Mode.QR
                fitQr(rect)
                view.alpha = 1f
                view.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_AUTO
                changed?.invoke(mode)
            }
        }.onFailure { expand() }
    }

    // 四个值是视口万分比，不传输二维码图片、表单内容或整页 HTML。
    private fun parseRect(value: String?): Rect? {
        if (value == null || value.length > 40 || !value.startsWith('[') || !value.endsWith(']')) return null
        val edges = value.drop(1).dropLast(1).split(',').map {
            it.trim().toIntOrNull()?.takeIf { n -> n in 0..10000 } ?: return null
        }
        if (edges.size != 4) return null
        fun x(i: Int) = view.width * edges[i] / 10000
        fun y(i: Int) = view.height * edges[i] / 10000
        return Rect(x(0), y(1), x(2), y(3)).takeIf {
            it.width() / density in 120f..335f && abs(it.width() - it.height()) < 6 * density
        }
    }

    private fun fitQr(rect: Rect) {
        if (width == 0 || height == 0) return
        val scale = minOf(width.toFloat() / rect.width(), height.toFloat() / rect.height())
        view.scaleX = scale
        view.scaleY = scale
        view.translationX = width / 2f - rect.exactCenterX() * scale
        view.translationY = height / 2f - rect.exactCenterY() * scale
        view.clipBounds = rect
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val desktop = MeasureSpec.makeMeasureSpec((1280 * density).toInt(), MeasureSpec.EXACTLY)
        view.measure(desktop, desktop)
        setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec))
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (w == 0 || h == 0) return
        crop?.let { return fitQr(it) }
        if (oldw != w || oldh == 0 || expanded) focusLogin()
        else moveTo(view.translationX, view.translationY + (h - oldh) / 2f)
    }

    fun focusLogin() {
        view.clipBounds = null
        if (width == 0 || height == 0) return
        // 1280 宽的登录区左侧为扫码、右侧为验证码。站点改版后仍可拖动到任意位置。
        val centerX = if (expanded) 640f else if (qrMode) 688f else 1000f
        val scale = if (expanded) minOf(width / (780f * density), height / (780f * density), 1f)
            else minOf(width / (360f * density), height / (400f * density), 1.5f)
        view.scaleX = scale
        view.scaleY = scale
        moveTo(width / 2f - centerX * density * scale, height / 2f - (if (expanded) 580f else 460f) * density * scale)
    }

    fun zoomBy(factor: Float, x: Float = width / 2f, y: Float = height / 2f) {
        if (width == 0 || height == 0) return
        val fit = minOf(width, height).toFloat() / view.measuredWidth
        val scale = (view.scaleX * factor).coerceIn(fit.coerceAtMost(1f), 2.5f)
        val ratio = scale / view.scaleX
        view.scaleX = scale
        view.scaleY = scale
        moveTo(x + (view.translationX - x) * ratio, y + (view.translationY - y) * ratio)
    }

    private fun moveTo(x: Float, y: Float) {
        fun bound(offset: Float, space: Float) =
            if (space >= 0f) space / 2f else offset.coerceIn(space, 0f)
        view.translationX = bound(x, width - view.measuredWidth * view.scaleX)
        view.translationY = bound(y, height - view.measuredHeight * view.scaleY)
    }

    override fun dispatchTouchEvent(event: MotionEvent): Boolean {
        if (mode == Mode.LOADING) return true
        if (mode == Mode.QR && event.actionMasked == MotionEvent.ACTION_DOWN) {
            // clipBounds 只影响绘制，空白边缘的点击不能传给被裁掉的页面。
            val x = (event.x - view.translationX) / view.scaleX
            val y = (event.y - view.translationY) / view.scaleY
            if (crop?.contains(x.toInt(), y.toInt()) != true) return true
        }
        if (mode == Mode.PAGE) pinch.onTouchEvent(event)
        return super.dispatchTouchEvent(event)
    }

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
        if (mode != Mode.PAGE) return false
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                lastX = event.x
                lastY = event.y
            }
            MotionEvent.ACTION_POINTER_DOWN -> return true
            MotionEvent.ACTION_MOVE ->
                return (abs(event.x - lastX) > touchSlop && view.width * view.scaleX > width) ||
                    (abs(event.y - lastY) > touchSlop && view.height * view.scaleY > height)
        }
        return false
    }

    @SuppressLint("ClickableViewAccessibility") // 单击由子 WebView 接收。
    override fun onTouchEvent(event: MotionEvent): Boolean {
        if (mode != Mode.PAGE) return true
        if (event.actionMasked == MotionEvent.ACTION_MOVE && event.pointerCount == 1) {
            moveTo(view.translationX + event.x - lastX, view.translationY + event.y - lastY)
        }
        val index = if (event.actionMasked == MotionEvent.ACTION_POINTER_UP && event.actionIndex == 0) 1 else 0
        lastX = event.getX(index)
        lastY = event.getY(index)
        return true
    }
}
