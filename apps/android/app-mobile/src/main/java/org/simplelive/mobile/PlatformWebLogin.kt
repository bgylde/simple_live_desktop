package org.simplelive.mobile

import android.annotation.SuppressLint
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewConfiguration
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.FrameLayout
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.CenterFocusStrong
import androidx.compose.material.icons.outlined.QrCode
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material.icons.outlined.ZoomIn
import androidx.compose.material.icons.outlined.ZoomOut
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner
import uniffi.simple_live_ffi.WebLoginConfig
import uniffi.simple_live_ffi.accountValidateCookies
import kotlin.math.abs

private fun isAllowedHost(uri: Uri, allowedHosts: Set<String>): Boolean {
    if (uri.scheme != "https") return false
    if (uri.userInfo != null) return false
    val host = uri.host?.lowercase() ?: return false
    return allowedHosts.any { allowed ->
        val clean = allowed.lowercase()
        host == clean || host.endsWith(".$clean")
    }
}

// 创作者中心的官方页面直接提供扫码和验证码登录，不依赖直播首页的弹窗。
private const val DOUYIN_LOGIN_URL = "https://creator.douyin.com/"

private fun WebSettings.useDouyinDesktopPage() {
    userAgentString = userAgentString
        .replace(Regex("""\([^)]*Android[^)]*\)"""), "(X11; Linux x86_64)")
        .replace("Version/4.0 ", "")
        .replace(" Mobile ", " ")
    useWideViewPort = true
    loadWithOverviewMode = true
    // 网页会限制自身缩放。由外层统一处理，避免 WebView 再次缩放。
    setSupportZoom(false)
}

// 保持创作者中心的桌面布局。外层只变换视图，点击及输入仍由 WebView 处理。
@SuppressLint("ViewConstructor") // 仅由 Compose 传入现有 WebView，不从 XML 创建。
internal class DouyinLoginFrame(private val view: WebView, private val qrMode: Boolean) : FrameLayout(view.context) {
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

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        val desktop = MeasureSpec.makeMeasureSpec((1280 * density).toInt(), MeasureSpec.EXACTLY)
        view.measure(desktop, desktop)
        setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), MeasureSpec.getSize(heightMeasureSpec))
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        if (w == 0 || h == 0) return
        if (oldw != w || oldh == 0) focusLogin()
        else moveTo(view.translationX, view.translationY + (h - oldh) / 2f)
    }

    fun focusLogin() {
        if (width == 0 || height == 0) return
        // 1280 宽的登录区左侧为扫码、右侧为验证码。站点改版后仍可拖动到任意位置。
        val centerX = if (qrMode) 688f else 1000f
        val scale = minOf(width / (360f * density), height / (400f * density), 1.5f)
        view.scaleX = scale
        view.scaleY = scale
        moveTo(width / 2f - centerX * density * scale, height / 2f - 460f * density * scale)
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
        pinch.onTouchEvent(event)
        return super.dispatchTouchEvent(event)
    }

    override fun onInterceptTouchEvent(event: MotionEvent): Boolean {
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
        if (event.actionMasked == MotionEvent.ACTION_MOVE && event.pointerCount == 1) {
            moveTo(view.translationX + event.x - lastX, view.translationY + event.y - lastY)
        }
        val index = if (event.actionMasked == MotionEvent.ACTION_POINTER_UP && event.actionIndex == 0) 1 else 0
        lastX = event.getX(index)
        lastY = event.getY(index)
        return true
    }
}

/**
 * 统一四平台登录 WebView。无 JS 桥、无表单读取或脚本注入。
 * 严格限定官方 HTTPS 域名白名单，扫描 config.cookieUrls 采集必备 Cookie，
 * 退出或销毁立即清理本次网页会话与 Cookie。
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
internal fun PlatformWebLogin(
    config: WebLoginConfig,
    siteName: String,
    qrMode: Boolean,
    busy: Boolean,
    limited: Boolean,
    status: String,
    back: () -> Unit,
    verify: (ByteArray) -> Unit,
    nativeQr: (() -> Unit)? = null,
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val currentVerify by rememberUpdatedState(verify)
    val canSubmit by rememberUpdatedState(!busy && !limited)
    val allowedHosts = remember(config.allowedHosts) { config.allowedHosts.map { it.lowercase() }.toSet() }
    val douyin = config.site == "douyin"
    val startUrl = when {
        douyin -> DOUYIN_LOGIN_URL
        qrMode -> config.qrLoginUrl
        else -> config.loginUrl
    }
    val hint = when {
        !douyin -> "登录后将自动核验并加密保存，也可手动完成。"
        qrMode -> "请用抖音扫码。可双指缩放、单指拖动，登录后自动核验。"
        else -> "请选择「验证码登录」。可双指缩放、单指拖动，登录后自动核验。"
    }
    var version by remember { mutableIntStateOf(0) }
    var error by remember(version) { mutableStateOf<String?>(null) }
    var loading by remember(version) { mutableStateOf(true) }
    var host by remember(version) { mutableStateOf(Uri.parse(startUrl).host.orEmpty()) }
    var attempted by remember(version) { mutableStateOf(false) }
    var readySince by remember(version) { mutableLongStateOf(0L) }
    val view = remember(version) { runCatching { WebView(context) }.getOrNull() }
    val loginFrame = remember(view) { if (douyin && view != null) DouyinLoginFrame(view, qrMode) else null }
    var attached by remember(version) { mutableStateOf(false) }
    var crashed by remember(version) { mutableStateOf(false) }

    fun collectCookieHeader(): String? {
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

    fun submit(manual: Boolean) {
        if (!attached || crashed || !canSubmit || !lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) return
        if (!manual && attempted) return
        val header = collectCookieHeader()
        if (header == null || !runCatching { accountValidateCookies(config.site, header) }.getOrDefault(false)) {
            readySince = 0L
            if (manual) error = "未检测到登录结果，请先在网页中完成验证"
            return
        }
        // 主登录字段可能先于设备和辅助 Cookie 写入。跨过跳转后至少再采集一次。
        if (!manual && config.site == "douyu") {
            if (loading) return
            val now = SystemClock.elapsedRealtime()
            if (readySince == 0L) readySince = now
            if (now - readySince < 800L) return
        }
        attempted = true
        error = null
        currentVerify(header.toByteArray(Charsets.UTF_8))
    }

    val handler = remember { Handler(Looper.getMainLooper()) }
    DisposableEffect(version, attached, crashed) {
        val poll = object : Runnable {
            override fun run() {
                if (attached && !crashed && !attempted && canSubmit &&
                    lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)
                ) {
                    submit(false)
                }
                if (attached && !crashed && !attempted) {
                    handler.postDelayed(this, 800L)
                }
            }
        }
        handler.postDelayed(poll, 1200L)
        onDispose { handler.removeCallbacks(poll) }
    }

    LifecycleResumeEffect(view) {
        if (!crashed) view?.onResume()
        onPauseOrDispose { if (!crashed && attached) view?.onPause() }
    }

    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
            Column(Modifier.weight(1f)) {
                Text(
                    "${siteName}${if (qrMode) "扫码登录" else "登录"}",
                    style = MaterialTheme.typography.titleMedium,
                    maxLines = 1,
                    overflow = TextOverflow.Ellipsis,
                )
                Text(
                    host,
                    style = MaterialTheme.typography.labelSmall,
                    maxLines = 1,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            if (loginFrame != null && !crashed) {
                IconButton(onClick = { loginFrame.zoomBy(1f / 1.4f) }) {
                    Icon(Icons.Outlined.ZoomOut, "缩小登录页")
                }
                IconButton(onClick = { loginFrame.zoomBy(1.4f) }) {
                    Icon(Icons.Outlined.ZoomIn, "放大登录页")
                }
                IconButton(onClick = loginFrame::focusLogin) {
                    Icon(Icons.Outlined.CenterFocusStrong, "定位登录区域")
                }
            }
            IconButton(enabled = !busy && !limited, onClick = { version++ }) {
                Icon(Icons.Outlined.Refresh, "刷新登录页")
            }
            if (nativeQr != null) {
                IconButton(enabled = !busy && !limited, onClick = nativeQr) {
                    Icon(Icons.Outlined.QrCode, "扫码登录")
                }
            }
        }
        if (view == null || crashed) {
            Box(Modifier.weight(1f).fillMaxWidth().padding(20.dp), contentAlignment = Alignment.Center) {
                Text(
                    if (config.nativeQr) "网页组件暂时不可用，请更新系统 WebView，或使用扫码登录。"
                    else "网页组件暂时不可用，请更新系统 WebView，或使用 Cookie 登录。"
                )
            }
        } else key(version) {
            if (loading || busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            AndroidView(
                modifier = Modifier.fillMaxWidth().weight(1f).clipToBounds(),
                factory = {
                    attached = true
                    view.apply {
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
                            if (douyin) useDouyinDesktopPage()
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
                        webViewClient = object : WebViewClient() {
                            override fun shouldOverrideUrlLoading(view: WebView, request: WebResourceRequest): Boolean {
                                if (!request.isForMainFrame) return request.url.scheme != "https"
                                if (isAllowedHost(request.url, allowedHosts)) return false
                                error = "请在${siteName}官方页面内完成登录"
                                return true
                            }

                            override fun onPageStarted(view: WebView, url: String, icon: android.graphics.Bitmap?) {
                                val uri = Uri.parse(url)
                                if (!isAllowedHost(uri, allowedHosts)) {
                                    view.stopLoading()
                                    loading = false
                                    error = "不支持此登录跳转"
                                    return
                                }
                                loading = true
                                readySince = 0L
                                host = uri.host.orEmpty()
                                error = null
                            }

                            override fun onPageFinished(view: WebView, url: String) {
                                if (!attached) return
                                loading = false
                                val uri = Uri.parse(url)
                                if (isAllowedHost(uri, allowedHosts)) submit(false)
                            }

                            private fun loadFailed(request: WebResourceRequest) {
                                if (!attached || !request.isForMainFrame) return
                                loading = false
                                error = if (config.nativeQr) "无法载入登录页，请刷新或改用扫码登录"
                                else "无法载入登录页，请刷新或改用 Cookie 登录"
                            }

                            override fun onReceivedError(view: WebView, request: WebResourceRequest, reason: WebResourceError) =
                                loadFailed(request)

                            override fun onReceivedHttpError(view: WebView, request: WebResourceRequest, response: WebResourceResponse) =
                                loadFailed(request)

                            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                                crashed = true
                                return true
                            }
                        }
                        val manager = CookieManager.getInstance()
                        manager.setAcceptThirdPartyCookies(this, false)
                        manager.removeAllCookies {
                            if (attached && !crashed) loadUrl(startUrl)
                        }
                    }
                    loginFrame ?: view
                },
                onReset = null,
                onRelease = { container ->
                    attached = false
                    if (container is DouyinLoginFrame) container.removeView(view)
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
                },
            )
        }
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                error ?: status.ifEmpty { hint },
                Modifier.weight(1f),
                style = MaterialTheme.typography.bodySmall,
                maxLines = 3,
                overflow = TextOverflow.Ellipsis,
            )
            TextButton(
                enabled = attached && !busy && !limited && !crashed,
                onClick = { submit(true) },
            ) { Text("完成登录") }
        }
    }
}
