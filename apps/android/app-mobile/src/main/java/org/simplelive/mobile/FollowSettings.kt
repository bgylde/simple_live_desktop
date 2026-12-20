@file:OptIn(ExperimentalMaterial3Api::class)

package org.simplelive.mobile

import android.content.SharedPreferences
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp

@Composable
internal fun FollowSettings(app: MobileApp, back: () -> Unit, prefs: SharedPreferences = app.followPreferences) {
    var enabled by remember { mutableStateOf(prefs.getBoolean("autoUpdateFollowEnable", true)) }
    var minutes by remember { mutableIntStateOf(prefs.getInt("autoUpdateFollowDuration", 10).coerceIn(1, 1439)) }
    var threads by remember { mutableIntStateOf(prefs.getInt("updateFollowThreadCount", 0).coerceIn(0, MAX_FOLLOW_WORKERS)) }
    var timer by remember { mutableStateOf(false) }
    var configure by remember { mutableStateOf(false) }

    SettingsPage("关注设置", back) {
        OptionGroup("直播状态") {
            PreferenceSwitch("自动更新关注直播状态", enabled) { next ->
                enabled = next
                prefs.edit().putBoolean("autoUpdateFollowEnable", next).apply()
            }
            if (enabled) {
                val label = if (minutes >= 60) "${minutes / 60}小时${minutes % 60}分钟" else "${minutes}分钟"
                OptionRow("自动更新间隔", label) { timer = true }
            }
            Text("仅在关注列表可见时更新", Modifier.padding(horizontal = 16.dp, vertical = 12.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            HorizontalDivider()
            OptionRow("更新并发数", if (threads == 0) "自动（根据 CPU 核心数）" else threads.toString()) {
                configure = true
            }
            Text("自动按设备核心数选择，或手动设置 1 至 $MAX_FOLLOW_WORKERS 个并发请求。", Modifier.padding(16.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
    if (configure) {
        ConcurrencyPicker(threads, { configure = false }) { count ->
            prefs.edit().putInt("updateFollowThreadCount", count).apply()
            threads = count
            configure = false
        }
    }
    if (timer) {
        val time = rememberTimePickerState(minutes / 60, minutes % 60, is24Hour = true)
        val value = time.hour * 60 + time.minute
        AlertDialog(onDismissRequest = { timer = false }, title = { Text("自动更新间隔") },
            text = { TimeInput(time) },
            confirmButton = {
                TextButton(enabled = value > 0, onClick = {
                    minutes = value
                    prefs.edit().putInt("autoUpdateFollowDuration", value).apply()
                    timer = false
                }) { Text("保存") }
            },
            dismissButton = { TextButton(onClick = { timer = false }) { Text("取消") } })
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ConcurrencyPicker(current: Int, cancel: () -> Unit, save: (Int) -> Unit) {
    var input by remember { mutableStateOf(current.toString()) }
    fun selection() = input.toIntOrNull()?.takeIf { it in 0..MAX_FOLLOW_WORKERS }
    val selected = selection()
    AlertDialog(onDismissRequest = cancel, title = { Text("设置更新并发数") }, text = {
        Column(Modifier.verticalScroll(rememberScrollState()), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text("CPU 核心数 ${Runtime.getRuntime().availableProcessors()}，自动推荐 $automaticFollowWorkers",
                style = MaterialTheme.typography.bodyMedium)
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                listOf(0, 4, 8, 12, 16, 20).forEach { count ->
                    FilterChip(selected == count, onClick = { save(count) }, label = {
                        Text(if (count == 0) "自动（$automaticFollowWorkers）" else count.toString())
                    })
                }
            }
            OutlinedTextField(input, { if (it.length <= 2 && it.all(Char::isDigit)) input = it },
                label = { Text("自定义（1 至 $MAX_FOLLOW_WORKERS，0 为自动）") }, singleLine = true,
                isError = selected == null && input.isNotEmpty(),
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Number, imeAction = ImeAction.Done),
                keyboardActions = KeyboardActions(onDone = { selection()?.let(save) }))
        }
    }, confirmButton = {
        TextButton(enabled = selected != null, onClick = { selection()?.let(save) }) { Text("保存") }
    }, dismissButton = { TextButton(onClick = cancel) { Text("取消") } })
}
