package org.simplelive.mobile

import android.Manifest
import android.content.ActivityNotFoundException
import android.content.pm.PackageManager
import androidx.activity.compose.LocalActivity
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.SecureFlagPolicy
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions

/** 仅接收旧客户端实际写入二维码的私网 IPv4 列表。禁止域名解析、端口或其他指令。 */
internal fun syncAddresses(payload: String): List<String> {
    val addresses = payload.split(';')
    for (address in addresses) {
        val parts = address.split('.')
        if (parts.size != 4) return emptyList()
        val numbers = parts.map { part ->
            val number = part.toIntOrNull() ?: return emptyList()
            if (number !in 0..255 || number.toString() != part) return emptyList()
            number
        }
        val (first, second) = numbers
        if (first != 10 && !(first == 172 && second in 16..31) && !(first == 192 && second == 168)) {
            return emptyList()
        }
    }
    return addresses.distinct()
}

@Composable
internal fun SyncScanner(join: (String) -> Unit, sendTo: (String) -> Unit) {
    val host = LocalActivity.current as? MainActivity ?: return
    val app = host.application as MobileApp
    var room by remember { mutableStateOf<String?>(null) }
    var addresses by remember { mutableStateOf(emptyList<String>()) }
    val scanner = rememberLauncherForActivityResult(ScanContract()) { result ->
        val payload = result.contents ?: return@rememberLauncherForActivityResult
        if (result.formatName == ScanOptions.QR_CODE) {
            room = syncRoomCode(payload)
            addresses = if (room == null) syncAddresses(payload) else emptyList()
        }
        if (room == null && addresses.isEmpty()) app.notice("请扫描 Simple Live 的同步二维码")
    }
    fun scan() {
        val flash = host.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_FLASH)
        val prompt = "扫描 Simple Live 同步二维码" + if (flash) "，音量加减键开关手电筒" else ""
        try {
            scanner.launch(ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                .setOrientationLocked(false).setBarcodeImageEnabled(false).setBeepEnabled(false)
                .setPrompt(prompt))
        } catch (_: ActivityNotFoundException) {
            app.notice("无法启动扫码，请手动输入")
        } catch (_: SecurityException) {
            app.notice("相机不可用，请手动输入")
        }
    }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) scan() else app.notice("未获得相机权限，仍可手动输入房间号或设备地址")
    }
    MenuLink(Icons.Outlined.QrCodeScanner, "扫一扫", "识别同步房间号或局域网设备地址") {
        when {
            !host.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) ->
                app.notice("此设备没有相机，请手动输入")
            host.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED -> scan()
            else -> permission.launch(Manifest.permission.CAMERA)
        }
    }

    val code = room
    if (code == null && addresses.isEmpty()) return
    fun close() {
        room = null
        addresses = emptyList()
    }
    var selected by remember(addresses) { mutableStateOf(addresses.singleOrNull()) }
    AlertDialog(
        properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
        onDismissRequest = ::close,
        title = { Text(if (code == null) "连接局域网设备" else "加入同步房间") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                if (code != null) {
                    Text("请先与对方核对房间号 $code。加入后将通过远程服务共享应用版本和平台。")
                } else {
                    Text("请核对接收设备的地址，仅在可信网络中使用。下一步选择要发送的列表。")
                    addresses.forEach { address ->
                        Row(Modifier.fillMaxWidth().selectable(selected == address, role = Role.RadioButton) {
                            selected = address
                        }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
                            RadioButton(selected == address, onClick = null)
                            Text(address, Modifier.padding(start = 12.dp))
                        }
                    }
                }
            }
        },
        confirmButton = {
            TextButton(enabled = code != null || selected != null, onClick = {
                val address = selected
                close()
                if (code != null) join(code) else if (address != null) sendTo(address)
            }) { Text(if (code == null) "确认连接" else "确认加入") }
        },
        dismissButton = { TextButton(onClick = ::close) { Text("取消") } },
    )
}
