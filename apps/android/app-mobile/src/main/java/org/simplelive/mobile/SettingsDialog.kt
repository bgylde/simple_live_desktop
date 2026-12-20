package org.simplelive.mobile

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.material3.OutlinedTextField
import org.json.JSONArray
import org.simplelive.android.publicMessage

@Composable
internal fun SettingsDialog(app: MobileApp, close: () -> Unit, account: () -> Unit, exchange: () -> Unit, dav: () -> Unit) {
    var editing by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    if (editing != null) {
        AlertDialog(onDismissRequest = { editing = null }, title = { Text("屏蔽词") },
            text = { OutlinedTextField(value = editing.orEmpty(), onValueChange = { editing = it },
                label = { Text("每行一个词") }, minLines = 5, maxLines = 12) },
            dismissButton = { TextButton(onClick = { editing = null }) { Text("取消") } },
            confirmButton = {
                TextButton(enabled = !saving, onClick = {
                    val input = editing.orEmpty()
                    saving = true
                    app.library.run({ db ->
                        val words = input.lines().map { it.trim() }.filter { it.isNotEmpty() }.distinct()
                        db.saveKeywords(JSONArray(words).toString().toByteArray())
                    }, {
                        saving = false
                        app.notice(it.publicMessage())
                    }) {
                        saving = false
                        editing = null
                        app.session?.loadKeywords()
                        app.notice("已保存屏蔽词")
                    }
                }) { Text("保存") }
            })
        return
    }
    AlertDialog(onDismissRequest = close, title = { Text("设置") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                @Composable fun choice(label: String, select: () -> Unit) {
                    TextButton(onClick = { close(); select() }, modifier = Modifier.fillMaxWidth()) {
                        Text(label, modifier = Modifier.fillMaxWidth())
                    }
                }
                choice("哔哩哔哩账号", account)
                choice("局域网同步与导入", exchange)
                choice("WebDAV 备份", dav)
                TextButton(onClick = { app.library.run({ it.keywords() }) { editing = it.joinToString("\n") } },
                    modifier = Modifier.fillMaxWidth()) { Text("管理屏蔽词", modifier = Modifier.fillMaxWidth()) }
                if (BuildConfig.DEBUG) {
                    choice("本地播放测试 · FLV") { app.open(null, "flv") }
                    choice("本地播放测试 · HLS") { app.open(null, "hls") }
                }
                Text("Simple Live  ${BuildConfig.VERSION_NAME}   ·   GPL-3.0-only",
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("完成") } })
}
