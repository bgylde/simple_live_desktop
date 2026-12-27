package org.simplelive.mobile

import android.os.Handler
import android.os.Looper
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import org.simplelive.android.CodeView
import org.simplelive.android.clear
import org.simplelive.android.publicMessage
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.AccountSnapshot
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.QrCodeData
import uniffi.simple_live_ffi.QrPollStatus
import uniffi.simple_live_ffi.WebLoginConfig
import uniffi.simple_live_ffi.accountWebConfig

private enum class PromptKind { LOGIN, COOKIE, LOGOUT }

private data class PromptState(val site: String, val kind: PromptKind)
private data class WebLoginState(val site: String, val config: WebLoginConfig, val qrMode: Boolean)

private fun platformTitle(site: String): String =
    platforms[site]?.first ?: site

private fun snapshotLabel(snapshot: AccountSnapshot): String = when (snapshot.state) {
    AccountStateKind.LOGGED_OUT -> "未登录"
    AccountStateKind.VERIFYING -> snapshot.displayName?.let { "$it · 正在验证…" } ?: "正在验证…"
    AccountStateKind.AUTHENTICATED -> if (snapshot.visitorOnly) {
        snapshot.displayName ?: "自定义访客 ttwid"
    } else {
        "${snapshot.displayName ?: "已登录"} · 已登录"
    }
    AccountStateKind.PENDING_RETRY -> snapshot.displayName?.let { "$it · 暂时无法核验，请重试" } ?: "暂时无法核验，请重试"
    AccountStateKind.EXPIRED -> snapshot.displayName?.let { "$it · 登录已失效，请重新登录" } ?: "登录已失效，请重新登录"
    AccountStateKind.STORAGE_UNAVAILABLE -> "无法访问安全存储"
}

/** 统一四平台账号管理状态机：登录即加密保存、启动/回到前台自动校验、退出一步清空。 */
private class AccountPanel(private val app: MobileApp) {
    private val requests = RequestSlot()
    private val main = Handler(Looper.getMainLooper())
    private var resumed = false
    private var pollOnResume = false
    private val poll = Runnable {
        if (resumed) checkCode() else pollOnResume = true
    }
    private val active get() = resumed && app.session == null

    var snapshots by mutableStateOf(AccountStore.snapshots())
        private set
    var busy by mutableStateOf(false)
        private set
    var status by mutableStateOf("")
        private set
    var qrSite by mutableStateOf<String?>(null)
        private set
    var qrCode by mutableStateOf<QrCodeData?>(null)
        private set
    var limited by mutableStateOf(false)
        private set
    var prompt by mutableStateOf<PromptState?>(null)
    var web by mutableStateOf<WebLoginState?>(null)

    private val listener: (List<AccountSnapshot>) -> Unit = { next ->
        snapshots = next
    }

    fun snapshot(site: String): AccountSnapshot =
        snapshots.firstOrNull { it.site == site } ?: AccountStore.snapshot(site)

    fun resume() {
        resumed = true
        AccountStore.addListener(listener)
        AccountStore.retryPending(app)
        if (pollOnResume) {
            pollOnResume = false
            checkCode()
        }
    }

    fun pause(keepQr: Boolean = false) {
        resumed = false
        AccountStore.removeListener(listener)
        prompt = null
        // 切去扫码时保留会话，取消进行中的轮询会让二维码失效。
        if (!keepQr || qrCode == null) finish("")
    }

    private fun submit(message: String, work: () -> Unit) {
        if (!active || busy) return
        status = message
        busy = true
        work()
    }

    private fun finish(message: String) {
        main.removeCallbacks(poll)
        pollOnResume = false
        requests.cancel()
        qrCode?.clear()
        qrCode = null
        qrSite = null
        busy = false
        status = message
    }

    private fun failed(error: Throwable) {
        if (error is LiveException.RateLimited) limited = true
        finish(
            when (error) {
                is LiveException.Cancelled -> "已取消登录"
                is LiveException.Forbidden -> "平台限制访问或需要额外验证，可尝试网页登录"
                is LiveException.Expired -> "登录已失效，请重新登录"
                is LiveException.InvalidInput -> "Cookie 缺少必需字段或格式有误"
                is LiveException.Malformed -> "无法核验账号，请检查登录信息"
                is LiveException.Storage -> "无法访问本机安全存储"
                is LiveException.Unsupported -> "当前平台暂不支持此登录方式"
                else -> error.publicMessage()
            }
        )
    }

    fun openWeb(site: String, qrMode: Boolean) {
        val cfg = runCatching { accountWebConfig(site) }.getOrElse {
            status = "暂时无法加载登录配置"
            return
        }
        status = ""
        prompt = null
        web = WebLoginState(site, cfg, qrMode)
    }

    fun loginWithCookie(site: String, input: ByteArray) {
        if (!active || busy || limited) {
            input.fill(0)
            return
        }
        val title = platformTitle(site)
        submit("正在核验${title}账号…") {
            requests.run(
                work = { req -> AccountStore.loginCookie(app, req, site, input) },
                failed = ::failed,
                release = { input.fill(0) },
            ) { snap ->
                web = null
                finish("已登录并自动保存：${snap.displayName.orEmpty()}")
            }
        }
    }

    fun beginQr(site: String) {
        if (!AccountStore.supportsNativeQr(site)) {
            openWeb(site, qrMode = true)
            return
        }
        submit("正在获取二维码…") {
            requests.run(
                work = { req -> AccountStore.beginQr(req, site) },
                failed = ::failed,
                discard = { it.clear() },
            ) { result ->
                if (!active) return@run result.clear()
                qrSite = site
                qrCode = result
                status = "请使用${platformTitle(site)}客户端扫码"
                main.postDelayed(poll, 3_000)
            }
        }
    }

    fun verify(site: String) {
        submit("正在刷新验证${platformTitle(site)}账号…") {
            requests.run(
                work = { req -> AccountStore.verify(app, req, site) },
                failed = ::failed,
            ) { snap ->
                finish(
                    if (snap.state == AccountStateKind.AUTHENTICATED) {
                        "验证通过：${snap.displayName.orEmpty()}"
                    } else {
                        snapshotLabel(snap)
                    }
                )
            }
        }
    }

    fun signOut(site: String) {
        prompt = null
        submit("正在退出${platformTitle(site)}账号…") {
            requests.run(
                work = { AccountStore.signOut(app, site) },
                failed = ::failed,
            ) {
                finish("已退出并清除本机保存的${platformTitle(site)}凭据")
            }
        }
    }

    fun cancel() {
        web = null
        finish("")
    }

    private fun checkCode() {
        val current = qrCode ?: return
        val site = qrSite ?: return
        if (!active) return cancel()
        requests.run(
            work = { req -> AccountStore.pollQr(app, req, current.session, site) },
            failed = ::failed,
        ) { result ->
            if (current !== qrCode) return@run
            when (result) {
                QrPollStatus.WAITING, QrPollStatus.SCANNED -> {
                    if (result == QrPollStatus.SCANNED) status = "已扫码，请在手机上确认登录"
                    main.postDelayed(poll, 3_000)
                }
                QrPollStatus.EXPIRED -> finish("二维码已过期，请重新扫码")
                QrPollStatus.CONFIRMED -> {
                    val snap = AccountStore.snapshot(site)
                    finish("已登录并自动保存：${snap.displayName.orEmpty()}")
                }
            }
        }
    }
}

internal fun shouldProtectAccountWindow(
    webSite: String?,
    webQrMode: Boolean,
    showingNativeQr: Boolean,
): Boolean {
    if (showingNativeQr) return false
    if (webSite != null && (webQrMode || webSite == "douyin")) return false
    return true
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun Accounts(app: MobileApp, back: () -> Unit) {
    val host = checkNotNull(LocalActivity.current)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val account = remember(app) { AccountPanel(app) }
    val initiallySecure = remember(host) { host.window.attributes.flags and FLAG_SECURE != 0 }
    val protectWindow = shouldProtectAccountWindow(
        webSite = account.web?.site,
        webQrMode = account.web?.qrMode == true,
        showingNativeQr = account.qrCode != null,
    )
    DisposableEffect(lifecycle, account) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) account.resume()
            if (event == Lifecycle.Event.ON_PAUSE) account.pause(keepQr = true)
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            account.pause()
        }
    }
    DisposableEffect(host, initiallySecure, protectWindow) {
        if (!initiallySecure) {
            if (protectWindow) host.window.addFlags(FLAG_SECURE)
            else host.window.clearFlags(FLAG_SECURE)
        }
        onDispose {
            if (!initiallySecure) host.window.clearFlags(FLAG_SECURE)
        }
    }
    account.web?.let { state ->
        BackHandler { account.cancel() }
        PlatformWebLogin(
            config = state.config,
            siteName = platformTitle(state.site),
            qrMode = state.qrMode,
            busy = account.busy,
            limited = account.limited,
            status = account.status,
            back = account::cancel,
            verify = { bytes -> account.loginWithCookie(state.site, bytes) },
            nativeQr = if (state.config.nativeQr) {
                {
                    account.cancel()
                    account.beginQr(state.site)
                }
            } else null,
        )
        return
    }
    SettingsPage("账号管理", back, belowTitle = {
        if (account.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (account.status.isNotEmpty()) {
            Text(
                account.status,
                Modifier.padding(horizontal = 20.dp, vertical = 6.dp)
                    .semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.primary,
            )
        }
    }) {
        Text(
            "全部平台支持网页登录、扫码登录与 Cookie 登录。登录后自动加密保存，每次启动自动完成验证。",
            Modifier.padding(12.dp),
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        OptionGroup("站点账号") {
            platforms.entries.forEachIndexed { index, (id, platform) ->
                val snap = account.snapshot(id)
                val loggedIn = snap.state == AccountStateKind.AUTHENTICATED
                val verifying = snap.state == AccountStateKind.VERIFYING
                val needsRetry = snap.state == AccountStateKind.PENDING_RETRY ||
                    snap.state == AccountStateKind.STORAGE_UNAVAILABLE
                ListItem(
                    headlineContent = { Text(platform.first) },
                    supportingContent = { Text(snapshotLabel(snap)) },
                    leadingContent = { Image(painterResource(platform.second), null, Modifier.size(36.dp)) },
                    modifier = Modifier.clickable(enabled = !account.busy && !verifying) {
                        account.prompt = PromptState(
                            id,
                            if (loggedIn) PromptKind.LOGOUT else PromptKind.LOGIN,
                        )
                    },
                    trailingContent = { Icon(Icons.Outlined.ChevronRight, null) },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                )
                FlowRow(
                    Modifier.padding(start = 12.dp, end = 12.dp, bottom = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    if (loggedIn) {
                        OutlinedButton(
                            enabled = !account.busy,
                            onClick = { account.verify(id) },
                        ) { Text("刷新验证") }
                        TextButton(
                            enabled = !account.busy,
                            onClick = { account.prompt = PromptState(id, PromptKind.LOGOUT) },
                        ) { Text("退出登录") }
                    } else if (needsRetry) {
                        Button(
                            enabled = !account.busy,
                            onClick = { account.verify(id) },
                        ) { Text("重新验证") }
                        OutlinedButton(
                            enabled = !account.busy,
                            onClick = { account.prompt = PromptState(id, PromptKind.LOGIN) },
                        ) { Text("重新登录") }
                        TextButton(
                            enabled = !account.busy,
                            onClick = { account.prompt = PromptState(id, PromptKind.LOGOUT) },
                        ) { Text("退出登录") }
                    } else if (!verifying) {
                        Button(
                            enabled = !account.busy,
                            onClick = { account.prompt = PromptState(id, PromptKind.LOGIN) },
                        ) { Text("登录") }
                    }
                }
                if (index < platforms.size - 1) HorizontalDivider()
            }
        }
        Text(
            "凭据通过 AndroidKeyStore AES-256-GCM 加密保存在本机应用私有目录，不随系统备份或列表导出。",
            Modifier.padding(12.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }

    fun dismiss() { account.prompt = null }
    when (val current = account.prompt) {
        null -> Unit
        else -> {
            val title = platformTitle(current.site)
            when (current.kind) {
                PromptKind.LOGIN -> AlertDialog(
                    onDismissRequest = ::dismiss,
                    title = { Text("登录$title") },
                    text = {
                        Column(Modifier.verticalScroll(rememberScrollState())) {
                            if (account.limited) {
                                Text("请求过于频繁，请稍后重新打开账号管理。")
                            } else {
                                MenuLink(
                                    Icons.Outlined.Language,
                                    "网页登录",
                                    "在${title}官方页面登录",
                                ) { account.openWeb(current.site, qrMode = false) }
                                MenuLink(
                                    Icons.Outlined.QrCode,
                                    "扫码登录",
                                    "使用${title}客户端扫描二维码",
                                ) {
                                    dismiss()
                                    account.beginQr(current.site)
                                }
                                MenuLink(
                                    Icons.Outlined.Key,
                                    "Cookie 登录",
                                    if (current.site == "douyin") "输入完整 Cookie 或单个访客 ttwid"
                                    else "手动输入本人账号的 Cookie",
                                ) {
                                    account.prompt = PromptState(current.site, PromptKind.COOKIE)
                                }
                            }
                        }
                    },
                    confirmButton = { TextButton(onClick = ::dismiss) { Text("取消") } },
                )
                PromptKind.COOKIE -> CredentialInput(current.site, title, ::dismiss) { bytes ->
                    dismiss()
                    account.loginWithCookie(current.site, bytes)
                }
                PromptKind.LOGOUT -> AlertDialog(
                    onDismissRequest = ::dismiss,
                    title = { Text("退出${title}账号？") },
                    text = { Text("将退出当前账号并清除本机加密保存的${title}凭据。") },
                    dismissButton = { TextButton(onClick = ::dismiss) { Text("取消") } },
                    confirmButton = {
                        TextButton(onClick = { account.signOut(current.site) }) { Text("退出登录") }
                    },
                )
            }
        }
    }

    account.qrCode?.let { qr ->
        val title = account.qrSite?.let(::platformTitle).orEmpty()
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOff),
            onDismissRequest = account::cancel,
            title = { Text("${title}扫码登录") },
            text = {
                Column(
                    Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    AndroidView(
                        factory = { CodeView(host) },
                        modifier = Modifier.widthIn(max = 224.dp).fillMaxWidth().aspectRatio(1f),
                        onReset = null,
                        onRelease = { it.qrData = null },
                        update = { it.qrData = qr },
                    )
                    Text(account.status, Modifier.padding(top = 12.dp))
                }
            },
            confirmButton = { TextButton(onClick = account::cancel) { Text("取消") } },
        )
    }
}

@Composable
private fun CredentialInput(
    site: String,
    title: String,
    close: () -> Unit,
    submit: (ByteArray) -> Unit,
) {
    var input by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    val limit = 16384
    val description = when (site) {
        "bilibili" -> "请输入本人哔哩哔哩账号的 Cookie（需包含 SESSDATA）。验证后自动加密保存。"
        "douyu" -> "请输入本人斗鱼账号的完整 Cookie。支持移动网页（m_uid 和 acf_jwt_token）及电脑网页（acf_uid 和 acf_auth）。验证后自动加密保存。"
        "huya" -> "请输入本人虎牙账号的 Cookie（需包含 yyuid 与 udb_passdata 或 udb_biztoken）。验证后自动加密保存。"
        "douyin" -> "请输入本人抖音账号的完整 Cookie（需包含 sessionid），或单个访客 ttwid。验证后自动加密保存。"
        else -> "请输入 Cookie。"
    }
    AlertDialog(
        onDismissRequest = close,
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        title = { Text("$title Cookie 登录") },
        text = {
            Column(
                Modifier.verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Text(description)
                OutlinedTextField(
                    input,
                    { value ->
                        if (value.length <= limit && value.none(Char::isISOControl)) {
                            input = value
                            error = null
                        } else {
                            input = ""
                            error = "内容过长或含换行、控制字符"
                        }
                    },
                    Modifier.fillMaxWidth(),
                    label = { Text("Cookie") },
                    singleLine = true,
                    isError = error != null,
                    keyboardOptions = KeyboardOptions(
                        keyboardType = KeyboardType.Password,
                        autoCorrectEnabled = false,
                    ),
                    visualTransformation = PasswordVisualTransformation(),
                )
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                Text(
                    "不要向他人发送这些信息。账号凭据不会随备份或列表导出。",
                    style = MaterialTheme.typography.bodySmall,
                )
            }
        },
        confirmButton = {
            TextButton(enabled = input.isNotBlank(), onClick = {
                val bytes = input.trim().toByteArray(Charsets.UTF_8)
                input = ""
                submit(bytes)
            }) { Text("验证并登录") }
        },
        dismissButton = { TextButton(onClick = close) { Text("取消") } },
    )
}
