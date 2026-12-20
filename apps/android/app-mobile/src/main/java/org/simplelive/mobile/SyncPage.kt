package org.simplelive.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.content.SharedPreferences
import android.os.Build
import android.os.PersistableBundle
import android.view.WindowManager.LayoutParams.FLAG_SECURE
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.qrcode.QRCodeWriter
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import java.text.DateFormat
import java.util.Date

private val MobileApp.davTimes get() = getSharedPreferences("davTimes", Context.MODE_PRIVATE)

/** 只记录服务器已确认的上传和本机实际写入的时间，绝不保存地址、用户名或密码。 */
internal fun MobileApp.recordDavTransfer(upload: Boolean) {
    davTimes.edit().putLong(if (upload) "sent" else "restored", System.currentTimeMillis()).apply()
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
        Text("填写 HTTPS 地址后可上传或选择要恢复的列表。仅保存操作时间，连接信息只用于本次操作。",
            Modifier.padding(horizontal = 16.dp).padding(bottom = 12.dp),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
internal fun SyncPage(app: MobileApp, exchange: Exchange, dav: WebDav, back: () -> Unit) {
    val session = remember(app) { RemoteSync(app.library, app::notice) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val window = LocalActivity.current?.window
    DisposableEffect(session, lifecycle) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_STOP) session.stop()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            session.stop()
            exchange.stop()
            dav.stop()
        }
    }
    if (session.active) {
        DisposableEffect(window) {
            val protect = window != null && window.attributes.flags and FLAG_SECURE == 0
            if (protect) window?.addFlags(FLAG_SECURE)
            onDispose { if (protect) window?.clearFlags(FLAG_SECURE) }
        }
        BackHandler { session.stop() }
        SettingsPage("远程同步", { session.stop() }) { RoomContent(app, session) }
        return
    }
    var entering by remember { mutableStateOf<String?>(null) }
    var address by remember { mutableStateOf("") }
    SettingsPage("数据同步", back) {
        SyncScanner(join = session::join, sendTo = exchange::sendListTo)
        OptionGroup("远程同步") {
            MenuLink(Icons.Outlined.House, "创建房间", "其他设备可通过房间号或二维码加入", action = session::create)
            MenuLink(Icons.Outlined.AddCircle, "加入房间", "加入其他设备创建的房间") { entering = "" }
        }
        Text("远程房间使用 sync1.nsapps.cn 中转，加入后共享应用版本和平台。仅与可信设备同步，离开页面或退到后台会断开连接。",
            Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        DavActions(app, dav)
        OptionGroup("局域网同步") {
            MenuLink(Icons.Outlined.Devices, "接收与发现设备", "显示本机二维码或选择同一网络中的接收设备",
                action = exchange::receive)
            val valid = syncAddresses(address.trim()).size == 1 && ';' !in address
            OutlinedTextField(
                address, { if (it.length <= 32) address = it }, Modifier.fillMaxWidth().padding(12.dp),
                singleLine = true, label = { Text("接收设备地址") }, placeholder = { Text("局域网 IPv4") },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, imeAction = ImeAction.Done,
                    autoCorrectEnabled = false),
                keyboardActions = KeyboardActions(onDone = { if (valid) exchange.sendListTo(address.trim()) }),
                trailingIcon = {
                    TextButton(enabled = valid, onClick = { exchange.sendListTo(address.trim()) }) { Text("连接") }
                },
            )
        }
        OptionGroup("本机文件") {
            MenuLink(Icons.Outlined.FolderZip, "导出列表备份", "将关注、分组、历史和普通屏蔽词保存为 ZIP", action = dav::exportZip)
            MenuLink(Icons.Outlined.FileOpen, "从 ZIP 恢复列表", action = exchange::importZip)
            MenuLink(Icons.Outlined.Description, "从 JSON 导入单个列表", action = exchange::importJson)
            MenuLink(Icons.Outlined.Restore, "撤销最近一次列表更改", action = exchange::confirmUndo)
        }
    }
    entering?.let { input ->
        val focus = remember { FocusRequester() }
        fun join() {
            val code = syncRoomCode(input) ?: return
            entering = null
            session.join(code)
        }
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            onDismissRequest = { entering = null },
            title = { Text("加入房间") },
            text = {
                OutlinedTextField(input, { if (it.trim().length <= 5) entering = it.trim() },
                    modifier = Modifier.focusRequester(focus),
                    keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters,
                        keyboardType = KeyboardType.Ascii, autoCorrectEnabled = false, imeAction = ImeAction.Done),
                    keyboardActions = KeyboardActions(onDone = { join() }),
                    label = { Text("5 位房间号，不区分大小写") }, singleLine = true)
                LaunchedEffect(focus) { focus.requestFocus() }
            },
            dismissButton = { TextButton(onClick = { entering = null }) { Text("取消") } },
            confirmButton = {
                TextButton(enabled = syncRoomCode(input) != null, onClick = ::join) { Text("加入") }
            },
        )
    }
}

@Composable
internal fun SyncQrCode(value: String) {
    val qr = remember(value) { QRCodeWriter().encode(value, BarcodeFormat.QR_CODE, 1, 1) }
    Canvas(Modifier.widthIn(max = 168.dp).fillMaxWidth().aspectRatio(1f).background(Color.White)) {
        val step = (size.minDimension / qr.width).toInt()
        val pad = ((size.minDimension - step * qr.width) / 2).toInt()
        val block = Size(step.toFloat(), step.toFloat())
        for (y in 0 until qr.height) for (x in 0 until qr.width) {
            if (qr[x, y]) drawRect(Color.Black, Offset((pad + x * step).toFloat(), (pad + y * step).toFloat()), block)
        }
    }
}

@Composable
private fun RoomContent(app: MobileApp, session: RemoteSync) {
    if (session.room.isEmpty()) {
        LinearProgressIndicator(Modifier.fillMaxWidth())
        Text("正在连接房间…", Modifier.padding(12.dp))
        TextButton(onClick = { session.stop() }) { Text("取消连接") }
        return
    }
    var showCode by remember { mutableStateOf(false) }
    LaunchedEffect(session.incoming) {
        if (session.incoming != null) showCode = false
    }
    OptionGroup("房间号 · 已连接") {
        Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(session.room, Modifier.weight(1f), style = MaterialTheme.typography.titleLarge)
            IconButton(onClick = {
                val copied = runCatching {
                    val clip = ClipData.newPlainText("Simple Live", session.room)
                    clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
                    app.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
                }.isSuccess
                if (!copied) app.notice("无法复制房间号")
                else if (Build.VERSION.SDK_INT < 33) app.notice("已复制房间号")
            }) { Icon(Icons.Outlined.ContentCopy, "复制房间号") }
            IconButton(onClick = { showCode = true }) { Icon(Icons.Outlined.QrCode, "显示房间二维码") }
        }
        Text("剩余 ${session.remaining / 60} 分 ${session.remaining % 60} 秒，离开后断开连接",
            Modifier.padding(horizontal = 16.dp).padding(bottom = 12.dp),
            style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
    if (showCode && session.incoming == null) AlertDialog(
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        onDismissRequest = { showCode = false },
        title = { Text("房间 ${session.room}") },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()), horizontalAlignment = Alignment.CenterHorizontally) {
                SyncQrCode(session.room)
                Text("使用另一台设备的 Simple Live 扫码加入", Modifier.padding(top = 12.dp))
            }
        },
        confirmButton = { TextButton(onClick = { showCode = false }) { Text("关闭") } },
    )
    OptionGroup("已连接设备（${session.members.size}）") {
        session.members.forEach { member ->
            val icon = when (member.platform.lowercase()) {
                "android", "ios" -> Icons.Outlined.Smartphone
                "tv", "xbox" -> Icons.Outlined.Tv
                else -> Icons.Outlined.Computer
            }
            ListItem(
                leadingContent = { Icon(icon, null) },
                headlineContent = {
                    val role = if (member.creator) " · 创建者" else ""
                    Text("${member.platform}  ${member.shortId}$role")
                },
                supportingContent = { Text("${member.app}  ${member.version}") },
                trailingContent = { if (member.localCreator) Text("本机") },
                colors = ListItemDefaults.colors(containerColor = Color.Transparent),
            )
        }
    }
    OptionGroup("发送到房间内的其他设备") {
        if (session.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
        for (item in SyncList.entries) {
            val (icon, title) = when (item) {
                SyncList.FAVORITES -> Icons.Outlined.FavoriteBorder to "发送关注列表"
                SyncList.HISTORY -> Icons.Outlined.History to "发送观看记录"
                SyncList.WORDS -> Icons.Outlined.Block to "发送弹幕屏蔽词"
            }
            MenuLink(icon, title, enabled = session.members.size > 1 && !session.busy) { session.prepare(item) }
        }
    }
    TextButton(onClick = { session.stop() }, modifier = Modifier.fillMaxWidth()) { Text("离开房间") }
    session.outgoing?.let { item ->
        AlertDialog(
            onDismissRequest = session::dismiss,
            title = { Text("确认发送${item.type.label}列表？") },
            text = { Text("将通过中转服务器发送 ${item.count} 项至房间内所有其他设备。旧版设备可能自动写入，请核对成员列表。") },
            dismissButton = { TextButton(onClick = session::dismiss) { Text("取消") } },
            confirmButton = { TextButton(onClick = { session.send(item) }) { Text("确认发送") } },
        )
    }
    session.incoming?.let { item ->
        val summary = item.summary
        AlertDialog(
            onDismissRequest = session::dismiss,
            title = { Text("收到${item.type.label}列表") },
            text = {
                Text(buildString {
                    appendLine("新增 ${summary.added} 项，更新 ${summary.mergeUpdates} 项，跳过 ${summary.skipped} 项。")
                    if (!summary.canMerge) appendLine("合并后会超过词表上限，请先整理。")
                    else if (!summary.hasMergeChanges) appendLine("无可合并的更改。")
                    else appendLine("合并会保留本机已有列表和较新的观看记录。")
                    append("请核对房间成员，仅在确认来源可信时合并。")
                }, Modifier.verticalScroll(rememberScrollState()))
            },
            dismissButton = { TextButton(onClick = session::dismiss) { Text("取消") } },
            confirmButton = {
                if (summary.canMerge && summary.hasMergeChanges) {
                    TextButton(onClick = { session.merge(item) }) { Text("确认合并") }
                }
            },
        )
    }
}
