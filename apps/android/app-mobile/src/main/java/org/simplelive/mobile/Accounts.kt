package org.simplelive.mobile

import android.os.Handler
import android.os.Looper
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.clickable
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ExitToApp
import androidx.compose.material.icons.outlined.*
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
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
import org.simplelive.bridge.BiliCredentials
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.DouyinCredentials
import org.simplelive.bridge.DouyinCredentials.Status
import uniffi.simple_live_ffi.BiliCode
import uniffi.simple_live_ffi.BiliState
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.biliSignOut
import uniffi.simple_live_ffi.biliDisplayName

private enum class Prompt { LOGIN, COOKIE, VISITOR, CLEAR_VISITOR, LOGOUT, FORGET }

/** 二维码、确认句柄只在前台账号页有效，离开后需要用户重新发起。 */
private class LoginPanel(private val app: MobileApp) {
    private val credentials = BiliCredentials(app)
    private val requests = RequestSlot()
    private val main = Handler(Looper.getMainLooper())
    private val poll = Runnable { checkCode() }
    private var resumed = false
    private val active get() = resumed && app.session == null

    var signedIn by mutableStateOf<Boolean?>(null)
        private set
    var busy by mutableStateOf(false)
        private set
    var status by mutableStateOf("")
        private set
    var code by mutableStateOf<BiliCode?>(null)
        private set
    var limited by mutableStateOf(false)
        private set
    var prompt by mutableStateOf<Prompt?>(null)
    var web by mutableStateOf(false)
    var displayName by mutableStateOf<String?>(null)
        private set
    var visitor by mutableStateOf<Status?>(null)
        private set

    fun resume() {
        resumed = true
        signedIn = null
        submit("正在读取登录状态…") {
            requests.run({ biliDisplayName() to DouyinCredentials.status(app) }, ::failed) { (name, state) ->
                visitor = state
                finish("", name != null)
            }
        }
    }

    fun pause() {
        resumed = false
        prompt = null
        finish("")
    }

    private fun submit(message: String, work: () -> Unit) {
        if (!active || busy) return
        status = message
        busy = true
        work()
    }

    private fun finish(message: String, loggedIn: Boolean? = signedIn) {
        main.removeCallbacks(poll)
        requests.cancel()
        code?.clear()
        code = null
        signedIn = loggedIn
        if (loggedIn == true) {
            displayName = biliDisplayName()
            web = false
        } else displayName = null
        busy = false
        status = message
    }

    private fun failed(error: Throwable) {
        if (error is LiveException.RateLimited) limited = true
        finish(when (error) {
            is LiveException.Expired -> "登录已过期，请重新登录"
            is LiveException.Malformed -> "无法核验账号，请检查登录信息"
            is LiveException.Storage -> "无法访问本机的安全存储"
            else -> error.publicMessage()
        })
    }

    fun openWeb() {
        status = ""
        prompt = null
        web = true
    }

    fun verify(input: ByteArray) {
        if (!active || busy || limited) {
            input.fill(0)
            return
        }
        submit("正在核验哔哩哔哩账号…") {
            requests.run({ it.biliVerifyCookie(input) }, ::failed, discard = { it.close() },
                release = { input.fill(0) }) { pending ->
                pending.use {
                    if (active) runCatching { it.accept() }.fold({ finish("本次会话已登录", true) }, ::failed)
                }
            }
        }
    }

    fun configureVisitor(input: ByteArray?) {
        if (!active || busy) {
            input?.fill(0)
            return
        }
        submit("正在更新抖音配置…") {
            requests.run({
                if (input == null) DouyinCredentials.clear(app) else DouyinCredentials.save(app, input)
                DouyinCredentials.status(app)
            }, { error ->
                finish(if (error is LiveException.InvalidInput) "请输入单个有效的 ttwid"
                    else "无法更新本机加密配置，请稍后再试")
            }, release = { input?.fill(0) }) {
                visitor = it
                finish(if (it == Status.CUSTOM) "已加密保存，下次进房时使用" else "已恢复默认访客")
            }
        }
    }

    fun begin() = submit("正在获取二维码…") {
        requests.run({ it.biliBegin() }, ::failed, discard = { it.clear() }) { result ->
            if (!active) return@run result.clear()
            code = result
            status = "请使用哔哩哔哩客户端扫码"
            main.postDelayed(poll, 3_000)
        }
    }

    fun cancel() {
        web = false
        finish("")
    }

    private fun checkCode() {
        val current = code ?: return
        if (!active) return cancel()
        requests.run({ it.biliPoll(current.login) }, ::failed) { result ->
            if (!active || current !== code) return@run
            when (result) {
                BiliState.WAITING, BiliState.SCANNED -> {
                    if (result == BiliState.SCANNED) status = "已扫码，请在手机上确认登录"
                    main.postDelayed(poll, 3_000)
                }
                BiliState.EXPIRED -> finish("二维码已过期，请重新扫码")
                BiliState.CONFIRMED -> runCatching { current.login.accept() }
                    .fold({ finish("本次会话已登录", true) }, ::failed)
            }
        }
    }

    fun restore() = submit("正在核验保存的账号…") {
        requests.run(credentials::restore, ::failed, discard = { it?.close() }) { pending ->
            if (pending == null) return@run finish("本机未保存登录信息")
            pending.use {
                if (active) runCatching { it.accept() }.fold({ finish("已恢复登录", true) }, ::failed)
            }
        }
    }

    fun save() = submit("正在加密保存…") {
        requests.run(credentials::save, ::failed) { finish("已加密保存到本机") }
    }

    fun signOut() = submit("正在退出账号…") {
        requests.run({ biliSignOut() }, ::failed) { finish("已退出账号，已保存的登录信息仍可手动恢复", false) }
    }

    fun forget() = submit("正在删除登录信息…") {
        prompt = null
        requests.run(credentials::forget, ::failed) { finish("已删除本机保存的登录信息", false) }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun Accounts(app: MobileApp, back: () -> Unit) {
    val host = checkNotNull(LocalActivity.current)
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val account = remember(app) { LoginPanel(app) }
    DisposableEffect(host, lifecycle, account) {
        val protect = host.window.attributes.flags and FLAG_SECURE == 0
        if (protect) host.window.addFlags(FLAG_SECURE)
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_RESUME) account.resume()
            if (event == Lifecycle.Event.ON_PAUSE) account.pause()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            account.pause()
            if (protect) host.window.clearFlags(FLAG_SECURE)
        }
    }
    if (account.web) {
        BackHandler { account.cancel() }
        BiliWebLogin(account.busy, account.limited, account.status, account::cancel, account::verify) {
            account.cancel()
            account.begin()
        }
        return
    }
    // 在窄屏和折叠分区中，操作后无需滚到全部站点下方才能看到验证结果。
    SettingsPage("账号管理", back, belowTitle = {
        if (account.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        if (account.status.isNotEmpty()) {
            Text(account.status,
                Modifier.padding(horizontal = 20.dp, vertical = 6.dp)
                    .semantics { liveRegion = LiveRegionMode.Polite },
                style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.primary)
        }
    }) {
        Text("哔哩哔哩的部分高清线路需要登录。可选画质以直播间实际提供的线路为准。",
            Modifier.padding(12.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        OptionGroup("站点账号") {
            platforms.forEach { (id, platform) ->
                val signedIn = account.signedIn == true
                val subtitle = when (id) {
                    "bilibili" -> when (account.signedIn) {
                        true -> account.displayName ?: "已登录"
                        false -> "未登录"
                        null -> if (account.busy) "正在读取" else "点击重试"
                    }
                    "douyin" -> when (account.visitor) {
                        Status.CUSTOM -> "已自定义 ttwid"
                        Status.DEFAULT -> "使用默认访客"
                        Status.UNAVAILABLE -> "配置不可用，点击重新配置或清除"
                        null -> "正在读取"
                    }
                    else -> "无需登录"
                }
                val action: (() -> Unit)? = when (id) {
                    "bilibili" -> ({
                        when (account.signedIn) {
                            null -> account.resume()
                            true -> account.prompt = Prompt.LOGOUT
                            false -> account.prompt = Prompt.LOGIN
                        }
                    })
                    "douyin" -> ({ account.prompt = Prompt.VISITOR })
                    else -> null
                }
                ListItem(
                    headlineContent = { Text(platform.first) }, supportingContent = { Text(subtitle) },
                    leadingContent = { Image(painterResource(platform.second), null, Modifier.size(36.dp)) },
                    modifier = if (action == null) Modifier else Modifier.clickable(enabled = !account.busy, onClick = action),
                    trailingContent = {
                        when {
                            id == "bilibili" && signedIn -> Icon(Icons.AutoMirrored.Outlined.ExitToApp, "退出登录")
                            id == "douyin" && account.visitor in listOf(Status.CUSTOM, Status.UNAVAILABLE) ->
                                IconButton(enabled = !account.busy, onClick = { account.prompt = Prompt.CLEAR_VISITOR }) {
                                    Icon(Icons.Outlined.Delete, "清除自定义 ttwid")
                                }
                            action != null -> Icon(Icons.Outlined.ChevronRight, null)
                        }
                    },
                    colors = ListItemDefaults.colors(containerColor = Color.Transparent),
                )
                if (id == "bilibili" && account.signedIn != null) {
                    FlowRow(Modifier.padding(start = 12.dp, end = 12.dp, bottom = 6.dp),
                        horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                        if (signedIn) {
                            OutlinedButton(enabled = !account.busy, onClick = account::save) { Text("加密保存") }
                        } else {
                            Button(enabled = !account.busy, onClick = { account.prompt = Prompt.LOGIN }) { Text("登录") }
                            OutlinedButton(enabled = !account.busy && !account.limited, onClick = account::restore) { Text("恢复登录") }
                        }
                        TextButton(enabled = !account.busy, onClick = { account.prompt = Prompt.FORGET }) { Text("删除保存") }
                    }
                    HorizontalDivider()
                }
            }
        }
        Text("哔哩哔哩登录默认仅本次会话有效。选择加密保存后，可在本机手动恢复。退出账号会保留保存项。",
            Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    fun dismiss() { account.prompt = null }
    when (val prompt = account.prompt) {
        Prompt.LOGIN -> AlertDialog(
            onDismissRequest = ::dismiss,
            title = { Text("登录哔哩哔哩") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    if (account.limited) Text("请求过于频繁，请稍后重新打开账号管理。")
                    else {
                        MenuLink(Icons.Outlined.Language, "网页登录", "在哔哩哔哩官方页面登录", action = account::openWeb)
                        MenuLink(Icons.Outlined.QrCode, "扫码登录", "使用哔哩哔哩客户端扫描二维码") {
                            dismiss()
                            account.begin()
                        }
                        MenuLink(Icons.Outlined.Key, "Cookie 登录", "手动输入本人账号的 Cookie") {
                            account.prompt = Prompt.COOKIE
                        }
                    }
                }
            }, confirmButton = { TextButton(onClick = ::dismiss) { Text("取消") } },
        )
        Prompt.COOKIE, Prompt.VISITOR -> CredentialInput(prompt == Prompt.VISITOR, ::dismiss) {
            dismiss()
            if (prompt == Prompt.VISITOR) account.configureVisitor(it) else account.verify(it)
        }
        Prompt.LOGOUT, Prompt.FORGET, Prompt.CLEAR_VISITOR -> {
            val (title, message) = when (prompt) {
                Prompt.LOGOUT -> "退出哔哩哔哩账号？" to "退出后使用访客模式，已加密保存的登录信息仍可手动恢复。"
                Prompt.FORGET -> "删除保存的登录信息？" to "将删除本机保存的哔哩哔哩登录信息，并退出当前账号。"
                else -> "清除自定义 ttwid？" to "删除本机的抖音配置，后续进房使用默认访客。"
            }
            AlertDialog(
                onDismissRequest = ::dismiss, title = { Text(title) }, text = { Text(message) },
                dismissButton = { TextButton(onClick = ::dismiss) { Text("取消") } },
                confirmButton = {
                    TextButton(onClick = {
                        dismiss()
                        when (prompt) {
                            Prompt.LOGOUT -> account.signOut()
                            Prompt.FORGET -> account.forget()
                            else -> account.configureVisitor(null)
                        }
                    }) { Text("确定") }
                },
            )
        }
        null -> Unit
    }
    account.code?.let { qr ->
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            onDismissRequest = account::cancel,
            title = { Text("哔哩哔哩扫码登录") },
            text = {
                Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                    horizontalAlignment = Alignment.CenterHorizontally) {
                    AndroidView(
                        factory = { CodeView(host) },
                        modifier = Modifier.widthIn(max = 224.dp).fillMaxWidth().aspectRatio(1f),
                        onReset = null,
                        onRelease = { it.code = null },
                        update = { it.code = qr },
                    )
                    Text(account.status, Modifier.padding(top = 12.dp))
                }
            },
            confirmButton = { TextButton(onClick = account::cancel) { Text("取消") } },
        )
    }
}

@Composable
private fun CredentialInput(visitor: Boolean, close: () -> Unit, submit: (ByteArray) -> Unit) {
    // 不使用 rememberSaveable，返回、切后台及销毁页面时丢弃输入。
    var input by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    val limit = if (visitor) 1030 else 16384
    AlertDialog(
        onDismissRequest = close, properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        title = { Text(if (visitor) "配置抖音 ttwid" else "哔哩哔哩 Cookie 登录") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                Text(if (visitor) "只填写 ttwid 的值，或以 ttwid= 开头的单个字段。加密保存在本机，启动时自动恢复。"
                    else "请输入本人哔哩哔哩账号的 Cookie，需包含 SESSDATA。仅用于向哔哩哔哩核验身份和获取播放线路。")
                OutlinedTextField(
                    input, { value ->
                        if (value.length <= limit && value.none(Char::isISOControl)) {
                            input = value
                            error = null
                        } else {
                            input = ""
                            error = "内容过长或含换行、控制字符"
                        }
                    },
                    Modifier.fillMaxWidth(), label = { Text(if (visitor) "ttwid" else "Cookie") },
                    singleLine = true, isError = error != null,
                    keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Password, autoCorrectEnabled = false),
                    visualTransformation = PasswordVisualTransformation(),
                )
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                Text("不要向他人发送这些信息。账号配置不会随备份或列表同步。", style = MaterialTheme.typography.bodySmall)
            }
        },
        confirmButton = {
            TextButton(enabled = input.isNotBlank(), onClick = {
                val bytes = input.trim().toByteArray()
                input = ""
                submit(bytes)
            }) { Text(if (visitor) "加密保存并使用" else "验证并登录") }
        },
        dismissButton = { TextButton(onClick = close) { Text("取消") } },
    )
}
