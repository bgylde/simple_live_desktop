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
import uniffi.simple_live_ffi.LanPeer
import java.text.DateFormat
import java.util.Date

private val MobileApp.davTimes get() = getSharedPreferences("davTimes", Context.MODE_PRIVATE)

/** 只记录服务器已确认的上传和本机实际写入的时间，绝不保存地址、用户名或密码。 */
internal fun MobileApp.recordDavTransfer(upload: Boolean) {
    davTimes.edit().putLong(if (upload) "sent" else "restored", System.currentTimeMillis()).apply()
}

private sealed interface SyncRoute {
    data object Home : SyncRoute
    data class Local(val initialAddress: String? = null) : SyncRoute
    data class Device(val peer: LanPeer) : SyncRoute
}

@Composable
private fun DavActions(app: MobileApp, dav: WebDav) {
    val store = remember(app) { app.davTimes }
    fun last(key: String): String {
        val at = store.getLong(key, 0)
        return if (at > 0) DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT).format(Date(at)) else "暂无"
    }
    fun info() = "上次上传　${last("sent")}\n上次恢复　${last("restored")}"
    var detail by remember { mutableStateOf(info()) }
    DisposableEffect(store) {
        val change = SharedPreferences.OnSharedPreferenceChangeListener { _, _ -> detail = info() }
        store.registerOnSharedPreferenceChangeListener(change)
        onDispose { store.unregisterOnSharedPreferenceChangeListener(change) }
    }
    OptionGroup("WebDAV") {
        MenuLink(Icons.Outlined.CloudSync, "连接并预览", detail, action = dav::connect)
        Text(
            "填写 HTTPS 地址后可上传或选择要恢复的列表。仅保存操作时间，连接信息只用于本次操作。",
            Modifier.padding(horizontal = 16.dp).padding(bottom = 12.dp),
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}

/** 对齐 dart_simple_live 的数据同步入口：移除远程房间同步，保留局域网同步、WebDAV 与本机文件。 */
@Composable
internal fun SyncPage(app: MobileApp, exchange: Exchange, dav: WebDav, back: () -> Unit) {
    var route by remember { mutableStateOf<SyncRoute>(SyncRoute.Home) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle

    fun navigate(next: SyncRoute) {
        val previous = route
        if (previous is SyncRoute.Device && previous !== next) {
            previous.peer.close()
        }
        route = next
    }

    DisposableEffect(lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) {
                exchange.stop()
                dav.stop()
                if (route is SyncRoute.Device) navigate(SyncRoute.Home)
            }
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            (route as? SyncRoute.Device)?.peer?.close()
            exchange.stop()
            dav.stop()
        }
    }

    when (val current = route) {
        is SyncRoute.Device -> SyncDeviceScreen(
            app = app,
            peer = current.peer,
            back = { navigate(SyncRoute.Local()) },
        )
        is SyncRoute.Local -> LocalSyncScreen(
            app = app,
            exchange = exchange,
            initialAddress = current.initialAddress,
            onConnected = { peer -> navigate(SyncRoute.Device(peer)) },
            back = { navigate(SyncRoute.Home) },
        )
        SyncRoute.Home -> {
            val scan = rememberLanQrScanner { address ->
                navigate(SyncRoute.Local(initialAddress = address))
            }
            // 上方使用单独的标题行与扫一扫动作，避免嵌套滚动容器
            SyncHomeContent(app, exchange, dav, back, scan) {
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
                "在局域网内同步关注、历史、屏蔽词与哔哩哔哩账号",
                action = openLocal,
            )
        }
        Spacer(Modifier.height(8.dp))
        DavActions(app, dav)
        Spacer(Modifier.height(8.dp))
        OptionGroup("本机文件") {
            MenuLink(Icons.Outlined.FolderZip, "导出列表备份", "将关注、分组、历史和普通屏蔽词保存为 ZIP", action = dav::exportZip)
            MenuLink(Icons.Outlined.FileOpen, "从 ZIP 恢复列表", action = exchange::importZip)
            MenuLink(Icons.Outlined.Description, "从 JSON 导入单个列表", action = exchange::importJson)
            MenuLink(Icons.Outlined.Restore, "撤销最近一次列表更改", action = exchange::confirmUndo)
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
