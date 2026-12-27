package org.simplelive.mobile

import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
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
import org.simplelive.android.DouyinLoginFrame
import org.simplelive.android.collectLoginCookies
import org.simplelive.android.configureLogin
import org.simplelive.android.isAllowedHost
import uniffi.simple_live_ffi.WebLoginConfig
import uniffi.simple_live_ffi.accountValidateCookies

/**
 * 统一四平台登录 WebView。无 JS 桥，不读取表单。抖音扫码只查询可见区域坐标。
 * 严格限定官方 HTTPS 域名白名单，扫描 config.cookieUrls 采集必备 Cookie，
 * 退出或销毁立即清理本次网页会话与 Cookie。
 */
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
    val startUrl = if (qrMode) config.qrLoginUrl else config.loginUrl
    var version by remember { mutableIntStateOf(0) }
    var mode by remember(version) {
        mutableStateOf(if (douyin && qrMode) DouyinLoginFrame.Mode.LOADING else DouyinLoginFrame.Mode.PAGE)
    }
    val compact = mode != DouyinLoginFrame.Mode.PAGE
    val hint = when {
        compact -> "请用抖音 App 扫码，或截屏后在抖音相册识别二维码登录。"
        !douyin -> "登录后将自动核验并加密保存，也可手动完成。"
        qrMode -> "请在抖音官方页面完成扫码或身份验证。可截屏后在抖音相册扫码，也可双指缩放。"
        else -> "请选择「验证码登录」。可双指缩放、单指拖动，登录后自动核验。"
    }
    var error by remember(version) { mutableStateOf<String?>(null) }
    var loading by remember(version) { mutableStateOf(true) }
    var host by remember(version) { mutableStateOf(Uri.parse(startUrl).host.orEmpty()) }
    var attempted by remember(version) { mutableStateOf(false) }
    var readySince by remember(version) { mutableLongStateOf(0L) }
    val view = remember(version) { runCatching { WebView(context) }.getOrNull() }
    val loginFrame = remember(view) { if (douyin && view != null) DouyinLoginFrame(view, qrMode) else null }
    var attached by remember(version) { mutableStateOf(false) }
    var crashed by remember(version) { mutableStateOf(false) }

    fun submit(manual: Boolean) {
        if (!attached || crashed || !canSubmit || !lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) return
        if (!manual && attempted) return
        val header = collectLoginCookies(config)
        if (header == null || !runCatching { accountValidateCookies(config.site, header) }.getOrDefault(false)) {
            readySince = 0L
            if (manual) error = "未检测到登录结果，请先在网页中完成验证"
            return
        }
        // 主登录字段可能先于设备和辅助 Cookie 写入。跨过跳转后至少再采集一次。
        if (!manual && (config.site == "douyu" || douyin)) {
            if (loading && !douyin) return
            val now = SystemClock.elapsedRealtime()
            if (readySince == 0L) readySince = now
            if (now - readySince < 800L) return
        }
        attempted = true
        error = null
        currentVerify(header.toByteArray(Charsets.UTF_8))
    }

    val handler = remember { Handler(Looper.getMainLooper()) }
    DisposableEffect(version, attached, crashed, attempted) {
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
            if (loginFrame != null && !crashed && !compact) {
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
            if (!compact || crashed || view == null) {
                IconButton(enabled = !busy && !limited, onClick = { version++ }) {
                    Icon(Icons.Outlined.Refresh, "刷新登录页")
                }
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
            Box(Modifier.fillMaxWidth().weight(1f), contentAlignment = Alignment.Center) {
                val bounds = if (compact) Modifier.padding(12.dp).size(264.dp) else Modifier.fillMaxSize()
                AndroidView(
                    modifier = bounds.clipToBounds(),
                    factory = {
                        attached = true
                        view.apply {
                            configureLogin(config)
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
                                    loginFrame?.stop()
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
                        if (qrMode) loginFrame?.beginQr { mode = it }
                        loginFrame ?: view
                    },
                    onReset = null,
                    onRelease = { container ->
                        attached = false
                        if (container is DouyinLoginFrame) {
                            container.stop()
                            container.removeView(view)
                        }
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
                if (mode == DouyinLoginFrame.Mode.LOADING && error == null) {
                    Column(horizontalAlignment = Alignment.CenterHorizontally) {
                        CircularProgressIndicator()
                        Spacer(Modifier.height(14.dp))
                        Text("正在加载抖音官方二维码…", style = MaterialTheme.typography.bodyMedium)
                    }
                }
            }
            if (compact && loginFrame != null) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center) {
                    OutlinedButton(enabled = !busy && !limited, onClick = {
                        attempted = false
                        readySince = 0L
                        error = null
                        loginFrame.beginQr { mode = it }
                        view.reload()
                    }) { Text("刷新二维码") }
                    Spacer(Modifier.width(12.dp))
                    TextButton(enabled = !busy, onClick = loginFrame::expand) { Text("展开完整页面") }
                }
            }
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
            if (compact && !attempted) {
                TextButton(onClick = back) { Text("取消") }
            } else TextButton(
                enabled = attached && !busy && !limited && !crashed,
                onClick = { submit(true) },
            ) { Text("完成登录") }
        }
    }
}
