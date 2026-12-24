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
    val addresses = payload.trim().split(';')
    for (address in addresses) {
        if (!isPrivateIpv4(address)) return emptyList()
    }
    return addresses.distinct()
}

private fun isPrivateIpv4(address: String): Boolean {
    val parts = address.split('.')
    if (parts.size != 4) return false
    val numbers = parts.map { part ->
        val number = part.toIntOrNull() ?: return false
        if (number !in 0..255 || number.toString() != part) return false
        number
    }
    val (first, second) = numbers
    return first == 10 || (first == 172 && second in 16..31) || (first == 192 && second == 168)
}

/** 解析手动输入的局域网地址，兼容纯 IPv4、IPv4:23234 以及 http://IPv4[:23234]/。 */
internal fun parseLanAddress(raw: String): String? {
    var text = raw.trim()
    if (text.isEmpty() || text.length > 64 || text.any { it.isWhitespace() || it.isISOControl() || it in "?#\\@" }) {
        return null
    }
    if (text.startsWith("http://", ignoreCase = true)) {
        text = text.substring(7).trimEnd('/')
    } else if ("://" in text) {
        return null
    } else {
        text = text.trimEnd('/')
    }
    if ('/' in text) return null
    val host = if (':' in text) {
        val parts = text.split(':')
        if (parts.size != 2 || parts[1] != "23234") return null
        parts[0]
    } else {
        text
    }
    return host.takeIf(::isPrivateIpv4)
}

/** 复用局域网二维码扫描与多地址选择器。返回启动扫描的函数。 */
@Composable
internal fun rememberLanQrScanner(onAddress: (String) -> Unit): () -> Unit {
    val host = LocalActivity.current as? MainActivity ?: return {}
    val app = host.application as MobileApp
    var addresses by remember { mutableStateOf(emptyList<String>()) }
    val scanner = rememberLauncherForActivityResult(ScanContract()) { result ->
        val payload = result.contents ?: return@rememberLauncherForActivityResult
        val parsed = if (result.formatName == ScanOptions.QR_CODE) syncAddresses(payload) else emptyList()
        if (parsed.isEmpty()) {
            app.notice("请扫描 Simple Live 局域网同步二维码")
        } else if (parsed.size == 1) {
            onAddress(parsed.first())
        } else {
            addresses = parsed
        }
    }
    fun launchScan() {
        val flash = host.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_FLASH)
        val prompt = "扫描 Simple Live 局域网同步二维码" + if (flash) "，音量加减键开关手电筒" else ""
        try {
            scanner.launch(
                ScanOptions().setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                    .setOrientationLocked(false).setBarcodeImageEnabled(false).setBeepEnabled(false)
                    .setPrompt(prompt)
            )
        } catch (_: ActivityNotFoundException) {
            app.notice("无法启动扫码，请手动输入")
        } catch (_: SecurityException) {
            app.notice("相机不可用，请手动输入")
        }
    }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { allowed ->
        if (allowed) launchScan() else app.notice("未获得相机权限，仍可手动输入设备地址")
    }
    if (addresses.isNotEmpty()) {
        fun close() { addresses = emptyList() }
        var selected by remember(addresses) { mutableStateOf(addresses.singleOrNull()) }
        AlertDialog(
            properties = DialogProperties(securePolicy = SecureFlagPolicy.SecureOn),
            onDismissRequest = ::close,
            title = { Text(if (addresses.size > 1) "请选择地址" else "连接局域网设备") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    Text(
                        if (addresses.size > 1) "扫描到多个地址，请选择一个连接。仅在可信网络中使用。"
                        else "请核对接收设备的地址，仅在可信网络中使用。"
                    )
                    addresses.forEach { address ->
                        Row(
                            Modifier.fillMaxWidth().selectable(selected == address, role = Role.RadioButton) {
                                selected = address
                            }.heightIn(min = 48.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            RadioButton(selected == address, onClick = null)
                            Text(address, Modifier.padding(start = 12.dp))
                        }
                    }
                }
            },
            confirmButton = {
                TextButton(enabled = selected != null, onClick = {
                    val address = selected
                    close()
                    if (address != null) onAddress(address)
                }) { Text("连接") }
            },
            dismissButton = { TextButton(onClick = ::close) { Text("取消") } },
        )
    }
    return {
        when {
            !host.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) ->
                app.notice("此设备没有相机，请手动输入")
            host.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED -> launchScan()
            else -> permission.launch(Manifest.permission.CAMERA)
        }
    }
}
