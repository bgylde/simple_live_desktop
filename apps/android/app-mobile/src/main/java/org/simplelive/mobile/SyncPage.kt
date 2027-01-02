package org.simplelive.mobile

import android.content.Context
import android.content.SharedPreferences
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import org.simplelive.bridge.WebDavStore
import uniffi.simple_live_ffi.LanPeer

private val MobileApp.davTimes get() = getSharedPreferences("davTimes", Context.MODE_PRIVATE)

/** 保留旧时间戳记录以兼容历史状态。 */
internal fun MobileApp.recordDavTransfer(upload: Boolean) {
    davTimes.edit().putLong(if (upload) "sent" else "restored", System.currentTimeMillis()).apply()
}

private sealed interface SyncRoute {
    data object Home : SyncRoute
    data class Local(val initialAddress: String? = null) : SyncRoute
    data class Device(val peer: LanPeer) : SyncRoute
}

@Composable
private fun DavActions(app: MobileApp, dav: WebDav, refreshTick: Int, onUpdated: () -> Unit) {
    val cfg = remember(app, refreshTick, app.davRevision) { WebDavStore.load(app) }
    OptionGroup("WebDAV 云同步") {
        if (!cfg.configured) {
            MenuLink(
                Icons.Outlined.CloudSync,
                "配置 WebDAV",
                "支持 HTTPS 或内网 HTTP（如 http://192.168.1.10:5244），凭据加密保存",
                action = dav::configure,
            )
        } else {
            Column(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Text(cfg.url, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                if (cfg.isPlainHttp) {
                    Text("内网 HTTP 明文传输", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.tertiary)
                }
                Text("上次同步：${cfg.formatLastSync()}", style = MaterialTheme.typography.bodySmall)
                Row(
                    Modifier.fillMaxWidth().padding(top = 4.dp),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    Button(onClick = { dav.syncNow() }) {
                        Text("立即双向同步")
                    }
                    OutlinedButton(onClick = { dav.menu() }) {
                        Text("更多")
                    }
                }
            }
            HorizontalDivider()
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("启动时自动同步", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                Switch(
                    checked = cfg.autoOnStart,
                    onCheckedChange = {
                        WebDavStore.setAutoOptions(app, it, cfg.autoOnChange)
                        onUpdated()
                    },
                )
            }
            Row(
                Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text("变更后自动同步", Modifier.weight(1f), style = MaterialTheme.typography.bodyMedium)
                Switch(
                    checked = cfg.autoOnChange,
                    onCheckedChange = {
                        WebDavStore.setAutoOptions(app, cfg.autoOnStart, it)
                        onUpdated()
                    },
                )
            }
        }
    }
}

@Composable
internal fun SyncPage(app: MobileApp, exchange: Exchange, dav: WebDav, back: () -> Unit) {
    var route by remember { mutableStateOf<SyncRoute>(SyncRoute.Home) }
    var davTick by remember { mutableIntStateOf(0) }
    val lanController = remember(app) { LocalLanController(app) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle

    fun navigate(next: SyncRoute) {
        val previous = route
        if (previous is SyncRoute.Device && previous !== next) {
            previous.peer.close()
        }
        route = next
    }

    LaunchedEffect(route) {
        if (route is SyncRoute.Home) {
            lanController.stop()
        } else if (!lanController.manualPaused) {
            lanController.start()
        }
    }

    DisposableEffect(lifecycle, lanController) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                lanController.stop()
                exchange.stop()
                dav.stop()
                if (route is SyncRoute.Device) navigate(SyncRoute.Home)
            } else if (event == Lifecycle.Event.ON_START) {
                if (route !is SyncRoute.Home && !lanController.manualPaused) {
                    lanController.start()
                }
            } else if (event == Lifecycle.Event.ON_RESUME) {
                davTick++
            }
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            (route as? SyncRoute.Device)?.peer?.close()
            lanController.stop()
            exchange.stop()
            dav.stop()
        }
    }

    when (val current = route) {
        is SyncRoute.Device -> SyncDeviceScreen(
            app = app,
            exchange = exchange,
            controller = lanController,
            peer = current.peer,
            back = { navigate(SyncRoute.Local()) },
        )
        is SyncRoute.Local -> LocalSyncScreen(
            app = app,
            exchange = exchange,
            controller = lanController,
            initialAddress = current.initialAddress,
            onConnected = { peer -> navigate(SyncRoute.Device(peer)) },
            back = { navigate(SyncRoute.Home) },
        )
        SyncRoute.Home -> {
            val scan = rememberLanQrScanner { address ->
                navigate(SyncRoute.Local(initialAddress = address))
            }
            SyncHomeContent(app, exchange, dav, davTick, { davTick++ }, back, scan) {
                navigate(SyncRoute.Local())
            }
        }
    }
}

@Composable
private fun SyncHomeContent(
    app: MobileApp,
    exchange: Exchange,
    dav: WebDav,
    davTick: Int,
    onDavUpdated: () -> Unit,
    back: () -> Unit,
    scan: () -> Unit,
    openLocal: () -> Unit,
) {
    SettingsPage("数据同步", back, belowTitle = {
        Row(
            Modifier.fillMaxWidth().padding(horizontal = 12.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.End,
        ) {
            TextButton(onClick = scan) {
                Icon(Icons.Outlined.QrCodeScanner, null, Modifier.size(18.dp))
                Spacer(Modifier.width(4.dp))
                Text("扫一扫")
            }
        }
    }) {
        OptionGroup("局域网同步") {
            MenuLink(
                Icons.Outlined.Devices,
                "局域网同步",
                "一键双向同步关注、分组、历史、屏蔽词、WebDAV 配置与四平台账号",
                action = openLocal,
            )
        }
        Spacer(Modifier.height(8.dp))
        DavActions(app, dav, davTick, onDavUpdated)
        Spacer(Modifier.height(8.dp))
        OptionGroup("本机文件") {
            MenuLink(Icons.Outlined.FolderZip, "导出列表备份", "将关注、分组、历史和普通屏蔽词保存为 ZIP", action = dav::exportZip)
            MenuLink(Icons.Outlined.FileOpen, "导入 ZIP 备份（一键合并）", action = exchange::importZip)
            MenuLink(Icons.Outlined.Description, "从 JSON 导入单个列表", action = exchange::importJson)
            MenuLink(Icons.Outlined.Restore, "撤销上次同步或导入", action = exchange::confirmUndo)
        }
    }
}

@Composable
internal fun SyncQrCode(value: String) {
    val qr = remember(value) { QRCodeWriter().encode(value, BarcodeFormat.QR_CODE, 1, 1) }
    Canvas(Modifier.widthIn(max = 180.dp).fillMaxWidth().aspectRatio(1f).background(Color.White)) {
        val step = (size.minDimension / qr.width).toInt()
        val pad = ((size.minDimension - step * qr.width) / 2).toInt()
        val block = Size(step.toFloat(), step.toFloat())
        for (y in 0 until qr.height) for (x in 0 until qr.width) {
            if (qr[x, y]) drawRect(Color.Black, Offset((pad + x * step).toFloat(), (pad + y * step).toFloat()), block)
        }
    }
}
