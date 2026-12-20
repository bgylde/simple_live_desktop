package org.simplelive.mobile

import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.os.Build
import android.os.PersistableBundle
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import org.simplelive.android.publicMessage
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.LinkClipboard
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo

private val roomIdPattern = Regex("[a-zA-Z0-9_-]{1,64}")
internal fun validRoomId(id: String) = roomIdPattern.matches(id) && id.any { it.isLetterOrDigit() }

internal fun roomUrl(room: RoomInfo): String? {
    if (!validRoomId(room.id)) return null
    val host = when (room.site) {
        "bilibili" -> "live.bilibili.com"
        "douyu" -> "www.douyu.com"
        "huya" -> "www.huya.com"
        "douyin" -> "live.douyin.com"
        else -> return null
    }
    return "https://$host/${room.id}"
}

/** 只有手选线路时才写入系统剪贴板，不向 Compose 状态传递带签名的直链。 */
internal fun copyStream(app: MobileApp, entry: RoomEntry, index: Int) {
    val copied = runCatching {
        entry.ticket?.copyLink(index, object : LinkClipboard {
            override fun writeLink(value: String): Boolean = runCatching {
                val clip = ClipData.newPlainText("播放直链", value)
                clip.description.extras = PersistableBundle().apply {
                    putBoolean(if (Build.VERSION.SDK_INT >= 33) ClipDescription.EXTRA_IS_SENSITIVE
                        else "android.content.extra.IS_SENSITIVE", true)
                }
                app.getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
                true
            }.getOrDefault(false)
        }) == true
    }.getOrDefault(false)
    app.notice(if (copied) "播放直链已复制，请勿公开转发" else "线路过期或复制失败，请重新获取")
}

@Composable
internal fun LinkTools(app: MobileApp, initial: String, back: () -> Unit) {
    var input by remember { mutableStateOf(initial) }
    var entry by remember { mutableStateOf<RoomEntry?>(null) }
    var quality by remember { mutableIntStateOf(0) }
    var busy by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }
    val focus = LocalFocusManager.current
    val requests = remember { RequestSlot() }
    fun reset() {
        requests.cancel()
        entry?.ticket?.close()
        entry = null
        failure = null
        busy = false
    }
    LifecycleStartEffect(requests) { onStopOrDispose { reset() } }

    fun failed(error: Throwable) {
        busy = false
        failure = error.publicMessage()
    }
    fun resolve(copy: Boolean) {
        focus.clearFocus()
        reset()
        val source = input.trim()
        busy = true
        requests.run({ it.resolveShare(source) }, ::failed) { room ->
            when {
                room == null -> {
                    failure = "未识别到直播间链接"
                    busy = false
                }
                !copy -> {
                    busy = false
                    if (app.session == null) app.open(room)
                }
                else -> requests.run({ it.openRoom(room.site, room.id) }, ::failed,
                    discard = { it.ticket?.close() }) { result ->
                    busy = false
                    if (result.ticket == null) failure = "暂无可复制的线路，请在原站查看"
                    else {
                        quality = 0
                        entry = result
                    }
                }
            }
        }
    }
    Column(Modifier.fillMaxSize(), horizontalAlignment = Alignment.CenterHorizontally) {
        DetailHeader("链接解析", back)
        Column(Modifier.widthIn(max = 640.dp).fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(horizontal = 16.dp, vertical = 10.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp)) {
            OutlinedTextField(input, {
                if (it.length <= 8192) {
                    reset()
                    input = it
                }
            }, Modifier.fillMaxWidth(), minLines = 3, maxLines = 6, label = { Text("直播间链接或分享文案") },
                placeholder = { Text("粘贴哔哩哔哩、斗鱼、虎牙或抖音的分享内容") })
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                Button(onClick = { resolve(false) }, enabled = !busy && input.isNotBlank(), modifier = Modifier.weight(1f),
                    contentPadding = PaddingValues(6.dp)) {
                    Icon(Icons.Outlined.PlayCircle, null)
                    Spacer(Modifier.width(6.dp))
                    Text("链接跳转")
                }
                FilledTonalButton(onClick = { resolve(true) }, enabled = !busy && input.isNotBlank(),
                    modifier = Modifier.weight(1f), contentPadding = PaddingValues(6.dp)) {
                    Icon(Icons.Outlined.Link, null)
                    Spacer(Modifier.width(6.dp))
                    Text("获取直链")
                }
            }
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            failure?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            val current = entry
            val ticket = current?.ticket
            if (current == null || ticket == null) {
                Text("支持四个平台的直播间地址、斗鱼专题房间、哔哩哔哩和抖音短链接。每次只解析一条链接。",
                    style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            } else {
                Text(current.room.name, style = MaterialTheme.typography.titleLarge)
                Text("选择清晰度", style = MaterialTheme.typography.titleMedium)
                current.qualities.forEachIndexed { index, item ->
                    FilterChip(index == quality, enabled = !busy,
                        onClick = {
                            if (index != quality) {
                                failure = null
                                busy = true
                                requests.run({ it.selectQuality(ticket, item.id) }, ::failed,
                                    discard = { it.ticket?.close() }) {
                                    ticket.close()
                                    entry = it
                                    quality = index
                                    busy = false
                                }
                            }
                        },
                        label = { Text(item.label) }, modifier = Modifier.fillMaxWidth())
                }
                Text("点击线路复制临时播放直链。直链可能含访问参数，请勿公开分享。",
                    color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodyMedium)
                current.sources.forEachIndexed { index, line ->
                    OutlinedButton(onClick = { copyStream(app, current, index) }, enabled = !busy,
                        modifier = Modifier.fillMaxWidth()) {
                        Icon(Icons.Outlined.ContentCopy, null, Modifier.size(18.dp))
                        Spacer(Modifier.width(8.dp))
                        Text(line.label.ifBlank { "线路 ${index + 1}" })
                    }
                }
            }
        }
    }
}
