package org.simplelive.mobile

import android.content.ClipData
import android.content.ClipboardManager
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
import uniffi.simple_live_ffi.AccountStateKind
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.LanDeviceInfo
import uniffi.simple_live_ffi.LanIncomingV2
import uniffi.simple_live_ffi.LanPeer
import uniffi.simple_live_ffi.LanPendingInfo
import uniffi.simple_live_ffi.LanReceiver
import uniffi.simple_live_ffi.LanStatus
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.startLanReceiver

private fun platformIcon(platform: String): ImageVector = when (platform.lowercase()) {
    "android" -> Icons.Outlined.PhoneAndroid
    "ios" -> Icons.Outlined.PhoneIphone
    "tv" -> Icons.Outlined.Tv
    "windows", "macos", "linux" -> Icons.Outlined.Computer
    else -> Icons.Outlined.Devices
}

/** 局域网同步会话：进入页面启动监听与发现，离开或退到后台立即释放端口和已发现句柄。 */
private class LocalLanController(private val app: MobileApp) {
    private val slot = RequestSlot()
    private val connectSlot = RequestSlot()
    private val main = Handler(Looper.getMainLooper())
    private var receiver: LanReceiver? = null
    private var active = false
    private var reading = false
    private var generation = 0

    var status by mutableStateOf<LanStatus?>(null)
        private set
    var startError by mutableStateOf<String?>(null)
        private set
    var devices by mutableStateOf<List<LanDeviceInfo>>(emptyList())
        private set
    private var deviceHandles: List<LanPeer> = emptyList()
    var pending by mutableStateOf<LanPendingInfo?>(null)
        private set
    var connecting by mutableStateOf(false)
        private set

    private val pollTask = object : Runnable {
        override fun run() {
            if (!active) return
            poll()
            main.postDelayed(this, 500L)
        }
    }

    fun start() {
        if (active) return
        active = true
        startError = null
        val epoch = ++generation
        val model = Build.MODEL.orEmpty().ifBlank { "Simple Live Android" }
        slot.run(
            work = {
                if (epoch != generation) throw LiveException.Cancelled()
                val created = startLanReceiver(model, "android", BuildConfig.VERSION_NAME)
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
            main.postDelayed(pollTask, 500L)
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
            work = { db -> session.receiveNextV2(db) },
            failed = {
                if (epoch == generation) {
                    reading = false
                    app.notice("本份数据格式无法预览，已跳过")
                    poll()
                }
            },
            discard = { incoming ->
                when (incoming) {
                    is LanIncomingV2.List -> incoming.summary.plan.close()
                    is LanIncomingV2.Account -> incoming.account.close()
                    null -> Unit
                }
            },
        ) { incoming ->
            if (epoch != generation || !active || receiver !== session) {
                when (incoming) {
                    is LanIncomingV2.List -> incoming.summary.plan.close()
                    is LanIncomingV2.Account -> incoming.account.close()
                    null -> Unit
                }
                return@run
            }
            reading = false
            when (incoming) {
                is LanIncomingV2.List -> exchange.preview(incoming.summary)
                is LanIncomingV2.Account -> exchange.confirmSiteAccount(incoming.account)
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

/** 对齐 dart_simple_live 的 LocalSyncPage。 */
@Composable
internal fun LocalSyncScreen(
    app: MobileApp,
    exchange: Exchange,
    initialAddress: String?,
    onConnected: (LanPeer) -> Unit,
    back: () -> Unit,
) {
    val controller = remember(app) { LocalLanController(app) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var address by remember(initialAddress) { mutableStateOf(initialAddress.orEmpty()) }
    var showInfo by remember { mutableStateOf(false) }
    var autoConnected by remember(initialAddress) { mutableStateOf(false) }
    val scan = rememberLanQrScanner { scanned ->
        address = scanned
        controller.connectAddress(scanned, onConnected)
    }

    DisposableEffect(controller, lifecycle) {
        controller.start()
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                showInfo = false
                controller.stop()
            } else if (event == Lifecycle.Event.ON_START) {
                controller.start()
            }
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            controller.stop()
        }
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
            Text("局域网数据同步", Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            TextButton(onClick = { showInfo = true }) {
                Icon(Icons.Outlined.QrCode, null, Modifier.size(18.dp))
                Spacer(Modifier.width(4.dp))
                Text("信息")
            }
        }
        if (controller.connecting) LinearProgressIndicator(Modifier.fillMaxWidth())
        Column(
            Modifier.fillMaxWidth().weight(1f).verticalScroll(rememberScrollState())
                .padding(start = 12.dp, end = 12.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            controller.pending?.let { item ->
                OptionGroup("收到同步数据") {
                    Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                        Text(
                            "来自 ${item.sourceIp} 的${item.kindLabel}（共 ${item.count} 份待处理）",
                            style = MaterialTheme.typography.titleSmall,
                        )
                        if (item.overlay) {
                            Text(
                                "对方建议覆盖原列表，请在预览中确认合并或覆盖。",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                            Button(onClick = { controller.receiveNext(exchange) }) { Text("查看并确认") }
                            OutlinedButton(onClick = { controller.ignoreNext() }) { Text("忽略") }
                        }
                    }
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
                        placeholder = { Text("请输入地址或扫码自动填写") },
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
                "如果无法扫描到设备，请手动输入地址\n局域网传输使用明文 HTTP，仅在可信网络中使用",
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
                        "请使用其他 Simple Live 客户端扫描上方二维码\n建立连接后可选择需要同步的数据",
                        textAlign = TextAlign.Center,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                } else {
                    Text(
                        startError ?: "HTTP 服务未启动或未检测到局域网 IPv4 地址，请检查网络后重试",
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

private enum class SyncAction(val label: String) {
    FOLLOW("关注列表"),
    HISTORY("观看记录"),
    WORDS("弹幕屏蔽词"),
}

private val ACCOUNT_SYNC_ITEMS = listOf(
    "bilibili" to "哔哩哔哩账号",
    "douyu" to "斗鱼账号",
    "huya" to "虎牙账号",
    "douyin" to "抖音账号",
)

/** 对齐 dart_simple_live 的 SyncDevicePage。 */
@Composable
internal fun SyncDeviceScreen(
    app: MobileApp,
    peer: LanPeer,
    back: () -> Unit,
) {
    val info = remember(peer) { peer.info() }
    val request = remember { RequestSlot() }
    var busy by remember { mutableStateOf(false) }
    var pendingOverlay by remember { mutableStateOf<SyncAction?>(null) }
    var confirmAccount by remember { mutableStateOf<Pair<String, String>?>(null) }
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

    fun sendList(action: SyncAction, overlay: Boolean) {
        pendingOverlay = null
        if (busy) return
        busy = true
        app.library.run({ it }, { error ->
            busy = false
            app.notice(error.publicMessage())
        }) { db ->
            request.run(
                work = { req: SiteRequest ->
                    when (action) {
                        SyncAction.FOLLOW -> req.sendFollowAndTags(peer, db, overlay)
                        SyncAction.HISTORY -> req.sendListWithOverlay(peer, db, Kind.HISTORY, overlay)
                        SyncAction.WORDS -> req.sendListWithOverlay(peer, db, Kind.KEYWORDS, overlay)
                    }
                },
                failed = { error ->
                    busy = false
                    app.notice(
                        when (error) {
                            is LiveException.InvalidInput -> "本机列表为空，未发送"
                            is LiveException.Expired -> "设备已变化，请返回重连"
                            else -> "同步失败，请检查对方接收状态"
                        }
                    )
                },
            ) {
                busy = false
                app.notice("已发送${action.label}，请在对方设备核对结果")
            }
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
                    val ver = if (info.version.isNotEmpty()) "   v${info.version}" else ""
                    Text("${info.platform.uppercase()}   ${info.address}$ver")
                },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            )
        }
        OptionGroup("同步至对方设备") {
            MenuLink(Icons.Outlined.FavoriteBorder, "同步关注列表", enabled = !busy) {
                pendingOverlay = SyncAction.FOLLOW
            }
            HorizontalDivider()
            MenuLink(Icons.Outlined.History, "同步观看记录", enabled = !busy) {
                pendingOverlay = SyncAction.HISTORY
            }
            HorizontalDivider()
            MenuLink(Icons.Outlined.Block, "同步弹幕屏蔽词", enabled = !busy) {
                pendingOverlay = SyncAction.WORDS
            }
            ACCOUNT_SYNC_ITEMS.forEach { (site, label) ->
                HorizontalDivider()
                MenuLink(Icons.Outlined.AccountCircle, "同步$label", enabled = !busy) {
                    if (AccountStore.snapshot(site).state != AccountStateKind.AUTHENTICATED) {
                        app.notice("未登录$label")
                    } else {
                        confirmAccount = site to label
                    }
                }
            }
        }
    }

    pendingOverlay?.let { action ->
        AlertDialog(
            onDismissRequest = { pendingOverlay = null },
            title = { Text("数据覆盖") },
            text = {
                val hint = if (action == SyncAction.FOLLOW && info.platform == "tv") {
                    "是否覆盖远端数据？（电视端不含独立标签）"
                } else {
                    "是否覆盖远端数据？"
                }
                Text(hint)
            },
            dismissButton = {
                Row {
                    TextButton(onClick = { pendingOverlay = null }) { Text("取消") }
                    TextButton(onClick = { sendList(action, overlay = false) }) { Text("不覆盖") }
                }
            },
            confirmButton = {
                TextButton(onClick = { sendList(action, overlay = true) }) { Text("覆盖") }
            },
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
