package org.simplelive.mobile

import android.annotation.SuppressLint
import android.net.Uri
import android.os.Build
import android.view.View
import android.webkit.ConsoleMessage
import android.webkit.CookieManager
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebChromeClient
import android.webkit.WebResourceError
import android.webkit.WebResourceRequest
import android.webkit.WebSettings
import android.webkit.WebStorage
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.QrCode
import androidx.compose.material.icons.outlined.Refresh
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LifecycleResumeEffect
import androidx.lifecycle.compose.LocalLifecycleOwner

private const val LOGIN = "https://passport.bilibili.com/login"
private const val API = "https://api.bilibili.com/"
private val destinations = setOf("passport.bilibili.com", "account.bilibili.com", "m.bilibili.com",
    "www.bilibili.com", "live.bilibili.com", "bilibili.com")

private fun official(url: Uri): Boolean =
    url.scheme == "https" && url.encodedAuthority in destinations

/**
 * 这是应用中唯一的 WebView，只用于本次由用户发起的登录。没有 JS 桥、表单读取或脚本注入。
 * 只从登录页自己的 Cookie 存储向站点校验器提交必需字段，离开即清理本次网页会话。
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
internal fun BiliWebLogin(
    busy: Boolean, limited: Boolean, status: String, back: () -> Unit,
    verify: (ByteArray) -> Unit, qr: () -> Unit,
) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val currentVerify by rememberUpdatedState(verify)
    val canSubmit by rememberUpdatedState(!busy && !limited)
    var version by remember { mutableIntStateOf(0) }
    var error by remember(version) { mutableStateOf<String?>(null) }
    var loading by remember(version) { mutableStateOf(true) }
    var host by remember(version) { mutableStateOf("passport.bilibili.com") }
    var attempted by remember(version) { mutableStateOf(false) }
    val view = remember(version) { runCatching { WebView(context) }.getOrNull() }
    var attached by remember(version) { mutableStateOf(false) }
    var crashed by remember(version) { mutableStateOf(false) }

    fun submit(manual: Boolean) {
        if (!attached || crashed || !canSubmit || !lifecycle.currentState.isAtLeast(Lifecycle.State.RESUMED)) return
        if (!manual && attempted) return
        val fields = runCatching {
            CookieManager.getInstance().getCookie(API).orEmpty().split(';').map { it.trim() }
                .filter { it.startsWith("SESSDATA=") || it.startsWith("DedeUserID=") }
        }.getOrNull()
        if (fields == null || fields.none { it.startsWith("SESSDATA=") && it.length > 9 }) {
            if (manual) error = "未检测到登录结果，请先在网页中完成验证"
            return
        }
        attempted = true
        error = null
        currentVerify(fields.joinToString("; ").toByteArray())
    }

    LifecycleResumeEffect(view) {
        if (!crashed) view?.onResume()
        onPauseOrDispose { if (!crashed && attached) view?.onPause() }
    }
    Column(Modifier.fillMaxSize()) {
        Row(Modifier.fillMaxWidth().padding(horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
            Column(Modifier.weight(1f)) {
                Text("哔哩哔哩登录", style = MaterialTheme.typography.titleMedium, maxLines = 1)
                Text(host, style = MaterialTheme.typography.labelSmall, maxLines = 1,
                    color = MaterialTheme.colorScheme.onSurfaceVariant, overflow = TextOverflow.Ellipsis)
            }
            IconButton(enabled = !busy && !limited, onClick = { version++ }) { Icon(Icons.Outlined.Refresh, "刷新登录页") }
            IconButton(enabled = !busy && !limited, onClick = qr) { Icon(Icons.Outlined.QrCode, "扫码登录") }
        }
        if (view == null || crashed) {
            Box(Modifier.weight(1f).fillMaxWidth().padding(20.dp), contentAlignment = Alignment.Center) {
                Text("网页组件暂时不可用，请更新系统 WebView，或使用扫码登录。")
            }
        } else key(version) {
            if (loading || busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            AndroidView(
                modifier = Modifier.fillMaxWidth().weight(1f),
                factory = {
                    attached = true
                    view.apply {
                        isSaveEnabled = false
                        isSaveFromParentEnabled = false
                        if (Build.VERSION.SDK_INT >= 26) importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
                        settings.apply {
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
                                if (official(request.url)) return false
                                error = "请在哔哩哔哩官方页面内完成登录"
                                return true
                            }

                            override fun onPageStarted(view: WebView, url: String, icon: android.graphics.Bitmap?) {
                                val uri = Uri.parse(url)
                                if (!official(uri)) {
                                    view.stopLoading()
                                    loading = false
                                    error = "不支持此登录跳转"
                                    return
                                }
                                loading = true
                                host = uri.host.orEmpty()
                                error = null
                            }

                            override fun onPageFinished(view: WebView, url: String) {
                                if (!attached) return
                                loading = false
                                val uri = Uri.parse(url)
                                if (official(uri) && uri.host != "passport.bilibili.com") submit(false)
                            }

                            override fun onReceivedError(view: WebView, request: WebResourceRequest, reason: WebResourceError) {
                                if (request.isForMainFrame) {
                                    loading = false
                                    error = "无法载入登录页，请刷新或改用扫码登录"
                                }
                            }

                            override fun onRenderProcessGone(view: WebView, detail: RenderProcessGoneDetail): Boolean {
                                crashed = true
                                return true
                            }
                        }
                        val manager = CookieManager.getInstance()
                        manager.setAcceptThirdPartyCookies(this, false)
                        manager.removeAllCookies {
                            if (attached && !crashed) loadUrl(LOGIN)
                        }
                    }
                },
                onReset = null,
                onRelease = { old ->
                    attached = false
                    if (!crashed) {
                        old.stopLoading()
                        old.clearHistory()
                        old.clearCache(true)
                        old.webChromeClient = null
                        old.webViewClient = WebViewClient()
                    }
                    old.destroy()
                    WebStorage.getInstance().deleteAllData()
                    CookieManager.getInstance().removeAllCookies(null)
                },
            )
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Text(error ?: status.ifEmpty { "登录后将核验账号，也可手动完成。" },
                Modifier.weight(1f), style = MaterialTheme.typography.bodySmall, maxLines = 3, overflow = TextOverflow.Ellipsis)
            TextButton(enabled = attached && !busy && !limited && !crashed,
                onClick = { submit(true) }) { Text("完成登录") }
        }
    }
}
