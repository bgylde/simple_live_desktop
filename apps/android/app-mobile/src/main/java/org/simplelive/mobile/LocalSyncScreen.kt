package org.simplelive.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import org.simplelive.android.Exchange
import org.simplelive.android.publicMessage
import org.simplelive.bridge.AccountStore
import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.LanAccountPullInfoFfi
import uniffi.simple_live_ffi.LanApprovalInfoFfi
import uniffi.simple_live_ffi.LanDeviceInfo
import uniffi.simple_live_ffi.LanIncomingV3
import uniffi.simple_live_ffi.LanPeer
import uniffi.simple_live_ffi.LanPendingInfo
import uniffi.simple_live_ffi.LanReceiver
import uniffi.simple_live_ffi.LanStatus
import uniffi.simple_live_ffi.LanSyncModeFfi
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.SyncScopeFfi
import uniffi.simple_live_ffi.startLanReceiverV2

private const val LAN_PREFS = "simple_live_lan_prefs"
private const val KEY_ASK_BEFORE_WRITE = "ask_before_write"

private fun platformIcon(platform: String): ImageVector = when (platform.lowercase()) {
    "android" -> Icons.Outlined.PhoneAndroid
    "ios" -> Icons.Outlined.PhoneIphone
    "tv" -> Icons.Outlined.Tv
    "windows", "macos", "linux" -> Icons.Outlined.Computer
    else -> Icons.Outlined.Devices
}

/** 局域网 V2 双向同步会话：在局域网同步流程内保持监听，离页或退后台立即释放端口。 */
internal class LocalLanController(private val app: MobileApp) {
    private val slot = RequestSlot()
    private val connectSlot = RequestSlot()
    private val main = Handler(Looper.getMainLooper())
    private val prefs = app.getSharedPreferences(LAN_PREFS, Context.MODE_PRIVATE)
    private var receiver: LanReceiver? = null
    private var active = false
    private var reading = false
    private var generation = 0

    var manualPaused by mutableStateOf(false)
        private set
    var askBeforeWrite by mutableStateOf(prefs.getBoolean(KEY_ASK_BEFORE_WRITE, false))
        private set
    var status by mutableStateOf<LanStatus?>(null)
        private set
    var startError by mutableStateOf<String?>(null)
        private set
    var devices by mutableStateOf<List<LanDeviceInfo>>(emptyList())
        private set
    private var deviceHandles: List<LanPeer> = emptyList()
    var pending by mutableStateOf<LanPendingInfo?>(null)
        private set
    var approval by mutableStateOf<LanApprovalInfoFfi?>(null)
        private set
    var accountPull by mutableStateOf<LanAccountPullInfoFfi?>(null)
        private set
    var syncedBanner by mutableStateOf<Pair<String, Boolean>?>(null)
        private set
    var connecting by mutableStateOf(false)
        private set

    private val pollTask = object : Runnable {
        override fun run() {
            if (!active) return
            poll()
            main.postDelayed(this, 450L)
        }
    }

    fun toggleAskBeforeWrite(ask: Boolean) {
        askBeforeWrite = ask
        prefs.edit().putBoolean(KEY_ASK_BEFORE_WRITE, ask).apply()
        runCatching { receiver?.setAskBeforeWrite(ask) }
    }

    fun toggleListening(enabled: Boolean) {
        manualPaused = !enabled
        if (enabled) start() else stop()
    }

    fun respondApproval(allow: Boolean) {
        runCatching { receiver?.respondApproval(allow) }
        approval = null
        app.notice(if (allow) "已允许此次局域网同步" else "已拒绝此次同步")
    }

    fun respondAccountPull(allow: Boolean) {
        val sent = runCatching { receiver?.respondAccountPull(allow) == true }.getOrDefault(false)
        accountPull = null
        app.notice(
            when {
                !allow -> "已拒绝账号同步请求"
                sent -> "已允许并将账号同步给对方"
                else -> "本机未登录该平台账号"
            }
        )
    }

    fun undoLast() {
        app.library.run({ it.undo() }, { app.notice(it.publicMessage()) }) { count ->
            syncedBanner = null
            if (count > 0) LibraryUpdates.revision++
            app.notice(if (count > 0) "已撤销并还原 $count 项" else "没有可撤销的更改")
        }
    }

    fun start() {
        if (active) return
        active = true
        startError = null
        val epoch = ++generation
        val ask = askBeforeWrite
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live Android" }
        app.library.run({ it }, {
            if (epoch == generation) startError = "数据库暂不可用"
        }) { db ->
            if (epoch != generation || !active) return@run
            slot.run(
                work = {
                    if (epoch != generation) throw LiveException.Cancelled()
                    val created = startLanReceiverV2(db, model, "android", BuildConfig.VERSION_NAME, ask)
                    if (epoch != generation) {
                        created.stop()
                        created.close()
                        throw LiveException.Cancelled()
                    }
                    created
                },
                failed = {
                    if (epoch == generation) {
                        startError = "无法启动 HTTP/UDP 服务，请检查网络权限和端口占用"
                    }
                },
                discard = {
                    it.stop()
                    it.close()
                },
            ) { created ->
                if (epoch != generation || !active) {
                    created.stop()
                    created.close()
                    return@run
                }
                receiver = created
                poll()
                main.postDelayed(pollTask, 450L)
            }
        }
    }

    fun stop() {
        active = false
        generation++
        reading = false
        connecting = false
        main.removeCallbacks(pollTask)
        slot.cancel()
        connectSlot.cancel()
        receiver?.stop()
        receiver?.close()
        receiver = null
        deviceHandles.forEach { it.close() }
        deviceHandles = emptyList()
        devices = emptyList()
        pending = null
        approval = null
        accountPull = null
        status = null
    }

    private fun poll() {
        val session = receiver ?: return
        status = runCatching { session.status() }.getOrNull()
        val nextHandles = runCatching { session.devices() }.getOrDefault(emptyList())
        deviceHandles.forEach { it.close() }
        deviceHandles = nextHandles
        devices = nextHandles.map { it.info() }
        pending = runCatching { session.peekPending() }.getOrNull()
        approval = runCatching { session.peekApproval() }.getOrNull()
        accountPull = runCatching { session.peekAccountPull() }.getOrNull()
        val events = runCatching { session.pollSyncedEvents() }.getOrDefault(emptyList())
        events.lastOrNull()?.let { ev ->
            if (ev.report.localChanged) LibraryUpdates.revision++
            syncedBanner = "已与 ${ev.deviceName} 同步：${ev.report.summary}" to ev.report.localChanged
        }
    }

    fun refresh() {
        val session = receiver ?: return
        runCatching { session.refresh() }
        poll()
    }

    fun receiveNext(exchange: Exchange) {
        val session = receiver ?: return
        if (reading) return
        reading = true
        val epoch = generation
        app.library.run(
            work = { db -> session.receiveNextV3(db) },
            failed = {
                if (epoch == generation) {
                    reading = false
                    app.notice("本份数据格式无法预览，已跳过")
                    poll()
                }
            },
            discard = { incoming ->
                when (incoming) {
                    is LanIncomingV3.List -> incoming.summary.plan.close()
                    is LanIncomingV3.Account -> incoming.account.close()
                    is LanIncomingV3.WebDavConfig -> incoming.config.close()
                    null -> Unit
                }
            },
        ) { incoming ->
            if (epoch != generation || !active || receiver !== session) {
                when (incoming) {
                    is LanIncomingV3.List -> incoming.summary.plan.close()
                    is LanIncomingV3.Account -> incoming.account.close()
                    is LanIncomingV3.WebDavConfig -> incoming.config.close()
                    null -> Unit
                }
                return@run
            }
            reading = false
            when (incoming) {
                is LanIncomingV3.List -> exchange.preview(incoming.summary)
                is LanIncomingV3.Account -> exchange.confirmSiteAccount(incoming.account)
                is LanIncomingV3.WebDavConfig -> exchange.confirmWebDavConfig(incoming.config)
                null -> Unit
            }
            poll()
        }
    }

    fun ignoreNext() {
        val session = receiver ?: return
        if (reading) return
        if (runCatching { session.ignoreNext() }.getOrDefault(false)) {
            app.notice("已忽略收到的数据")
        }
        poll()
    }

    fun connectAddress(raw: String, onConnected: (LanPeer) -> Unit) {
        val address = parseLanAddress(raw) ?: return app.notice("请输入有效的局域网 IPv4 地址")
        if (connecting) return
        connecting = true
        val epoch = generation
        connectSlot.run(
            work = { it.peer(address) },
            failed = {
                if (epoch == generation) {
                    connecting = false
                    app.notice("连接失败，请确认对方已开启局域网同步")
                }
            },
            discard = { it.close() },
        ) { peer ->
            if (epoch == generation && active) {
                connecting = false
                onConnected(peer)
            } else {
                peer.close()
            }
        }
    }

    fun connectDevice(index: Int, onConnected: (LanPeer) -> Unit) {
        val snapshot = deviceHandles.getOrNull(index)?.info() ?: return
        connectAddress(snapshot.address) { peer ->
            val current = peer.info()
            if (current.id != snapshot.id || current.platform != snapshot.platform) {
                peer.close()
                app.notice("设备已变化，请刷新后重选")
            } else {
                onConnected(peer)
            }
        }
    }
}

@Composable
internal fun LocalSyncScreen(
    app: MobileApp,
    exchange: Exchange,
    controller: LocalLanController,
    initialAddress: String?,
    onConnected: (LanPeer) -> Unit,
    back: () -> Unit,
) {
    var address by remember(initialAddress) { mutableStateOf(initialAddress.orEmpty()) }
    var showInfo by remember { mutableStateOf(false) }
    var autoConnected by remember(initialAddress) { mutableStateOf(false) }
    val scan = rememberLanQrScanner { scanned ->
        address = scanned
        controller.connectAddress(scanned, onConnected)
    }

    LaunchedEffect(initialAddress, controller.status) {
        if (!autoConnected && !initialAddress.isNullOrBlank() && controller.status != null) {
            autoConnected = true
            controller.connectAddress(initialAddress, onConnected)
        }
    }

    BackHandler(onBack = back)
    Column(Modifier.fillMaxSize()) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
            Text("局域网双向同步", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            TextButton(onClick = { showInfo = true }) {
                Icon(Icons.Outlined.QrCode, null, Modifier.size(18.dp))
                Spacer(Modifier.width(4.dp))
                Text("二维码")
            }
        }
        if (controller.connecting) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(
            Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState())
                .padding(start = 12.dp, end = 12.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            controller.syncedBanner?.let { (text, canUndo) ->
                OptionGroup("同步结果") {
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                        if (canUndo) {
                            TextButton(onClick = { controller.undoLast() }) { Text("撤销") }
                        }
                    }
                }
            }

            OptionGroup("本机局域网服务") {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        val running = controller.status?.receiving == true
                        val addr = controller.status?.addresses?.firstOrNull()
                        Text(
                            when {
                                controller.manualPaused -> "服务已暂停"
                                running -> "服务已开启"
                                controller.startError != null -> "服务启动失败"
                                else -> "正在启动服务…"
                            },
                            style = MaterialTheme.typography.titleSmall,
                        )
                        Text(
                            when {
                                controller.manualPaused -> "开启后可被其他设备发现与连接"
                                running && addr != null -> "$addr:23234（仅在本页面期间监听）"
                                controller.startError != null -> controller.startError!!
                                else -> "正在绑定局域网端口 23234…"
                            },
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(
                        checked = !controller.manualPaused,
                        onCheckedChange = controller::toggleListening,
                    )
                }
            }

            controller.accountPull?.let { req ->
                val label = ACCOUNT_SYNC_ITEMS.firstOrNull { it.first == req.site }?.second ?: "${req.site} 账号"
                OptionGroup("账号同步请求") {
                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("${req.deviceName}（${req.sourceIp}）请求同步你的$label，是否允许？", style = MaterialTheme.typography.titleSmall)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = { controller.respondAccountPull(true) }) { Text("允许回传") }
                            OutlinedButton(onClick = { controller.respondAccountPull(false) }) { Text("拒绝") }
                        }
                    }
                }
            }

            controller.approval?.let { req ->
                val desc = if (req.mode == LanSyncModeFfi.PUSH_OVERLAY) {
                    "请求用其数据覆盖本机对应列表"
                } else {
                    "请求与本机双向同步"
                }
                OptionGroup("同步请求") {
                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text("来自 ${req.deviceName}（${req.sourceIp}）$desc", style = MaterialTheme.typography.titleSmall)
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = { controller.respondApproval(true) }) { Text("允许并同步") }
                            OutlinedButton(onClick = { controller.respondApproval(false) }) { Text("拒绝") }
                        }
                    }
                }
            }

            controller.pending?.let { item ->
                OptionGroup("待确认数据") {
                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            "来自 ${item.sourceIp} 的${item.kindLabel}（共 ${item.count} 份待处理）",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = { controller.receiveNext(exchange) }) { Text("查看并确认") }
                            OutlinedButton(onClick = { controller.ignoreNext() }) { Text("忽略") }
                        }
                    }
                }
            }

            OptionGroup("接收设置") {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(Modifier.weight(1f)) {
                        Text("写入前先询问", style = MaterialTheme.typography.bodyMedium)
                        Text(
                            "关闭时，双向无损同步将自动生效并支持撤销",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Switch(
                        checked = controller.askBeforeWrite,
                        onCheckedChange = controller::toggleAskBeforeWrite,
                    )
                }
            }

            OptionGroup("连接设备") {
                Column(Modifier.fillMaxWidth().padding(12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                    OutlinedTextField(
                        value = address,
                        onValueChange = { if (it.length <= 64) address = it },
                        modifier = Modifier.fillMaxWidth(),
                        singleLine = true,
                        label = { Text("客户端地址") },
                        placeholder = { Text("请输入 IP 或扫码自动连接") },
                        keyboardOptions = KeyboardOptions(
                            keyboardType = KeyboardType.Uri,
                            imeAction = ImeAction.Done,
                            autoCorrectEnabled = false,
                        ),
                        keyboardActions = KeyboardActions(
                            onDone = { controller.connectAddress(address, onConnected) }
                        ),
                        trailingIcon = {
                            TextButton(onClick = scan) {
                                Icon(Icons.Outlined.QrCodeScanner, null, Modifier.size(18.dp))
                                Spacer(Modifier.width(4.dp))
                                Text("扫一扫")
                            }
                        },
                    )
                    Button(
                        enabled = !controller.connecting && parseLanAddress(address) != null,
                        onClick = { controller.connectAddress(address, onConnected) },
                        modifier = Modifier.fillMaxWidth(),
                    ) { Text("连接") }
                }
            }

            Row(
                Modifier.fillMaxWidth().padding(horizontal = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(
                    "已发现设备(${controller.devices.size})",
                    Modifier.weight(1f),
                    style = MaterialTheme.typography.titleSmall,
                )
                IconButton(onClick = controller::refresh) {
                    Icon(Icons.Outlined.Refresh, "刷新设备")
                }
            }

            OptionGroup("局域网设备") {
                if (controller.devices.isEmpty()) {
                    val hint = when {
                        controller.startError != null -> controller.startError!!
                        controller.status?.discovering == false -> "自动发现端口不可用，请手动输入地址"
                        else -> "暂未发现设备，请确认对方已开启局域网同步"
                    }
                    Text(
                        hint,
                        Modifier.fillMaxWidth().padding(16.dp),
                        style = MaterialTheme.typography.bodyMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    controller.devices.forEachIndexed { index, device ->
                        MenuLink(
                            icon = platformIcon(device.platform),
                            title = device.name,
                            summary = "${device.platform.uppercase()} · ${device.address}",
                            enabled = !controller.connecting,
                        ) {
                            controller.connectDevice(index, onConnected)
                        }
                        if (index < controller.devices.lastIndex) HorizontalDivider()
                    }
                }
            }

            Text(
                "离开此页面自动停止监听。覆盖、账号与 WebDAV 配置仍需确认。",
                Modifier.fillMaxWidth().padding(top = 4.dp),
                textAlign = TextAlign.Center,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
    }

    if (showInfo) {
        LocalInfoDialog(app, controller.status, controller.startError) { showInfo = false }
    }
}

@Composable
private fun LocalInfoDialog(
    app: MobileApp,
    status: LanStatus?,
    startError: String?,
    close: () -> Unit,
) {
    val addresses = status?.addresses.orEmpty()
    val receiving = status?.receiving == true && addresses.isNotEmpty()
    AlertDialog(
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        onDismissRequest = close,
        title = { Text("本机信息") },
        text = {
            Column(
                Modifier.fillMaxWidth().verticalScroll(rememberScrollState()),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                if (receiving) {
                    SyncQrCode(addresses.joinToString(";"))
                    Text(
                        "服务已启动：${addresses.joinToString("；") { "$it:23234" }}",
                        textAlign = TextAlign.Center,
                    )
                    Text(
                        "其他设备扫码后可一键双向同步",
                        textAlign = TextAlign.Center,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    Text(
                        startError ?: "HTTP 服务未启动或未检测到局域网 IPv4 地址",
                        textAlign = TextAlign.Center,
                    )
                }
            }
        },
        dismissButton = if (receiving) {
            {
                TextButton(onClick = {
                    val clip = ClipData.newPlainText("Simple Live", addresses.first())
                    app.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
                    if (Build.VERSION.SDK_INT < 33) app.notice("已复制本机地址")
                }) { Text("复制地址") }
            }
        } else null,
        confirmButton = { TextButton(onClick = close) { Text("关闭") } },
    )
}

private val ACCOUNT_SYNC_ITEMS = listOf(
    "bilibili" to "哔哩哔哩账号",
    "douyu" to "斗鱼账号",
    "huya" to "虎牙账号",
    "douyin" to "抖音账号",
)

@Composable
internal fun SyncDeviceScreen(
    app: MobileApp,
    exchange: Exchange,
    controller: LocalLanController,
    peer: LanPeer,
    back: () -> Unit,
) {
    val info = remember(peer) { peer.info() }
    val supportsV2 = remember(peer) { peer.supportsV2() }
    val davCfg = remember(app) { WebDavStore.load(app) }
    val request = remember { RequestSlot() }
    var busy by remember { mutableStateOf(false) }
    var syncFav by remember { mutableStateOf(true) }
    var syncHist by remember { mutableStateOf(true) }
    var syncKw by remember { mutableStateOf(true) }
    var showMore by remember { mutableStateOf(false) }
    var confirmOverlay by remember { mutableStateOf(false) }
    var confirmDavPush by remember { mutableStateOf(false) }
    var confirmAccount by remember { mutableStateOf<Pair<String, String>?>(null) }
    var lastResult by remember { mutableStateOf<Pair<String, Boolean>?>(null) }
    val host = LocalActivity.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle

    DisposableEffect(lifecycle, peer) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                request.cancel()
                busy = false
            }
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            request.cancel()
        }
    }

    fun runSync(mode: LanSyncModeFfi) {
        confirmOverlay = false
        if (!syncFav && !syncHist && !syncKw) {
            app.notice("请至少选择一项数据")
            return
        }
        if (busy) return
        busy = true
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live Android" }
        val scope = SyncScopeFfi(syncFav, syncHist, syncKw)
        app.library.run({ it }, { error ->
            busy = false
            app.notice(error.publicMessage())
        }) { db ->
            request.run(
                work = { req ->
                    req.lanSyncV2(peer, db, scope, mode, model, "android", BuildConfig.VERSION_NAME)
                },
                failed = { error ->
                    busy = false
                    app.notice(
                        when (error) {
                            is LiveException.InvalidInput -> "没有可同步的数据"
                            is LiveException.Expired -> "设备已变化，请返回重连"
                            else -> "同步失败，请检查对方接收状态"
                        }
                    )
                },
            ) { report ->
                busy = false
                if (report.localChanged) LibraryUpdates.revision++
                lastResult = report.summary to report.localChanged
                app.notice(report.summary)
            }
        }
    }

    fun pushDavConfig() {
        confirmDavPush = false
        if (busy) return
        busy = true
        request.run(
            work = { req ->
                val secret = WebDavStore.loadPassword(app) ?: throw LiveException.Storage()
                try {
                    req.sendWebdavConfig(peer, davCfg.url, davCfg.username, secret)
                } finally {
                    secret.fill(0)
                }
            },
            failed = {
                busy = false
                app.notice("推送 WebDAV 配置失败")
            },
        ) {
            busy = false
            app.notice("已推送 WebDAV 配置，请在对方设备确认保存")
        }
    }

    fun pullAccount(site: String, label: String) {
        if (busy) return
        busy = true
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live Android" }
        request.run(
            work = { req -> req.pullSiteAccount(peer, site, model) },
            failed = { error ->
                busy = false
                app.notice(
                    when (error) {
                        is LiveException.Timeout -> "等待对方确认超时"
                        is LiveException.Expired -> "设备已变化，请返回重连"
                        else -> "对方未登录或拒绝了$label"
                    }
                )
            },
            discard = { it.close() },
        ) { account ->
            busy = false
            exchange.confirmSiteAccount(account)
        }
    }

    fun sendAccount(site: String, label: String) {
        confirmAccount = null
        if (busy) return
        busy = true
        request.run(
            work = { req -> req.sendSiteAccount(peer, site) },
            failed = { error ->
                busy = false
                app.notice(
                    when (error) {
                        is LiveException.NotFound -> "未登录$label"
                        is LiveException.Expired -> "设备已变化，请返回重连"
                        else -> "同步失败，请检查对方接收状态"
                    }
                )
            },
        ) {
            busy = false
            app.notice("已发送$label，请在对方设备确认")
        }
    }

    BackHandler(onBack = back)
    SettingsPage("同步", back, belowTitle = {
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
    }) {
        OptionGroup("已连接设备") {
            ListItem(
                leadingContent = { Icon(platformIcon(info.platform), null) },
                headlineContent = { Text(info.name) },
                supportingContent = {
                    val ver = if (info.version.isNotEmpty()) "  v${info.version}" else ""
                    val modeTag = if (supportsV2) " · 支持双向同步" else " · 旧版兼容"
                    Text("${info.platform.uppercase()}  ${info.address}$ver$modeTag")
                },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            )
        }

        lastResult?.let { (text, canUndo) ->
            OptionGroup("同步结果") {
                Row(
                    Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(text, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                    if (canUndo) {
                        TextButton(onClick = {
                            app.library.run({ it.undo() }, { app.notice(it.publicMessage()) }) { count ->
                                lastResult = null
                                if (count > 0) LibraryUpdates.revision++
                                app.notice(if (count > 0) "已还原 $count 项" else "没有可撤销的更改")
                            }
                        }) { Text("撤销") }
                    }
                }
            }
        }

        OptionGroup("同步内容") {
            Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = syncFav, onCheckedChange = { syncFav = it })
                    Text("关注与分组", Modifier.weight(1f))
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = syncHist, onCheckedChange = { syncHist = it })
                    Text("观看历史", Modifier.weight(1f))
                }
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Checkbox(checked = syncKw, onCheckedChange = { syncKw = it })
                    Text("弹幕屏蔽词", Modifier.weight(1f))
                }
                Button(
                    onClick = { runSync(LanSyncModeFfi.BIDIRECTIONAL) },
                    enabled = !busy && (syncFav || syncHist || syncKw),
                    modifier = Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 6.dp),
                ) {
                    Text(if (supportsV2) "一键双向同步" else "同步至旧版设备")
                }
                TextButton(
                    onClick = { showMore = !showMore },
                    modifier = Modifier.align(Alignment.CenterHorizontally),
                ) {
                    Text(if (showMore) "收起更多操作" else "更多操作（覆盖 / 配置 / 账号）")
                }
            }
        }

        if (showMore) {
            OptionGroup("高级操作") {
                MenuLink(Icons.Outlined.Upload, "用本机覆盖对方", enabled = !busy) {
                    confirmOverlay = true
                }
                if (davCfg.configured) {
                    HorizontalDivider()
                    MenuLink(Icons.Outlined.CloudUpload, "推送本机 WebDAV 配置", davCfg.url, enabled = !busy) {
                        confirmDavPush = true
                    }
                }
                ACCOUNT_SYNC_ITEMS.forEach { (site, label) ->
                    HorizontalDivider()
                    Row(
                        Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 6.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Text(label, Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                        TextButton(enabled = !busy, onClick = { pullAccount(site, label) }) {
                            Text("从对方拉取")
                        }
                        TextButton(enabled = !busy, onClick = {
                            if (AccountStore.snapshot(site).state != AccountStateKind.AUTHENTICATED) {
                                app.notice("未登录$label")
                            } else {
                                confirmAccount = site to label
                            }
                        }) { Text("推送") }
                    }
                }
            }
        }
    }

    controller.accountPull?.let { req ->
        val label = ACCOUNT_SYNC_ITEMS.firstOrNull { it.first == req.site }?.second ?: "${req.site} 账号"
        AlertDialog(
            onDismissRequest = { controller.respondAccountPull(false) },
            title = { Text("账号同步请求") },
            text = { Text("${req.deviceName}（${req.sourceIp}）请求同步你的$label，是否允许？") },
            dismissButton = { TextButton(onClick = { controller.respondAccountPull(false) }) { Text("拒绝") } },
            confirmButton = { TextButton(onClick = { controller.respondAccountPull(true) }) { Text("允许") } },
        )
    }

    if (confirmOverlay) {
        AlertDialog(
            onDismissRequest = { confirmOverlay = false },
            title = { Text("用本机覆盖对方？") },
            text = { Text("将用本机勾选的数据覆盖 ${info.name} 上的对应列表。") },
            dismissButton = { TextButton(onClick = { confirmOverlay = false }) { Text("取消") } },
            confirmButton = {
                TextButton(onClick = { runSync(LanSyncModeFfi.PUSH_OVERLAY) }) { Text("确认覆盖") }
            },
        )
    }

    if (confirmDavPush) {
        DisposableEffect(host) {
            val protect = host != null && host.window.attributes.flags and FLAG_SECURE == 0
            if (protect) host?.window?.addFlags(FLAG_SECURE)
            onDispose { if (protect) host?.window?.clearFlags(FLAG_SECURE) }
        }
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            onDismissRequest = { confirmDavPush = false },
            title = { Text("推送 WebDAV 配置？") },
            text = { Text("将以明文 HTTP 把本机 WebDAV 地址与凭据发送至 ${info.address}，对方确认后将加密保存。") },
            dismissButton = { TextButton(onClick = { confirmDavPush = false }) { Text("取消") } },
            confirmButton = { TextButton(onClick = { pushDavConfig() }) { Text("确认推送") } },
        )
    }

    confirmAccount?.let { (site, label) ->
        DisposableEffect(host) {
            val protect = host != null && host.window.attributes.flags and FLAG_SECURE == 0
            if (protect) host?.window?.addFlags(FLAG_SECURE)
            onDispose { if (protect) host?.window?.clearFlags(FLAG_SECURE) }
        }
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            onDismissRequest = { confirmAccount = null },
            title = { Text("同步$label") },
            text = { Text("将以明文 HTTP 发送当前登录账号至 ${info.address}。仅在可信局域网中使用，是否继续？") },
            dismissButton = { TextButton(onClick = { confirmAccount = null }) { Text("取消") } },
            confirmButton = { TextButton(onClick = { sendAccount(site, label) }) { Text("确认发送") } },
        )
    }
}
