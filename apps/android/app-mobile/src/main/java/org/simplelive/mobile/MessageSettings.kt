package org.simplelive.mobile

import android.content.SharedPreferences
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.simplelive.danmaku.ChatOptions
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.validPatterns
import kotlin.math.roundToInt

internal data class MessageSettings(
    val size: Int = 16,
    val speed: Int = 100,
    val area: Int = 50,
    val opacity: Int = 85,
    val fps: Int = 30,
    val color: Boolean = true,
    val messages: Boolean = true,
    val superChats: Boolean = true,
    val patterns: List<String> = emptyList(),
    val adaptive: Boolean = true,
) {
    fun style(enabled: Boolean, words: List<String>) = DanmakuStyle(enabled, size.toFloat(),
        speed / 100f, area / 100f, opacity / 100f, fps, words, patterns, color)

    fun chat(words: List<String>) = ChatOptions(messages, superChats, words, patterns)

    fun save(store: SharedPreferences) {
        store.edit().putInt("size", size).putInt("speed", speed).putInt("area", area)
            .putInt("opacity", opacity).putInt("fps", fps).putBoolean("color", color)
            .putBoolean("messages", messages).putBoolean("superChats", superChats)
            .putBoolean("adaptiveDanmaku", adaptive)
            .putString("patterns", patterns.joinToString("\n")).apply()
    }

    companion object {
        fun load(store: SharedPreferences) = MessageSettings(
            store.getInt("size", 16), store.getInt("speed", 100), store.getInt("area", 50),
            store.getInt("opacity", 85), store.getInt("fps", 30), store.getBoolean("color", true),
            store.getBoolean("messages", true), store.getBoolean("superChats", true),
            store.getString("patterns", "").orEmpty().lines().filter { it.isNotBlank() },
            store.getBoolean("adaptiveDanmaku", true),
        )
    }
}

@Composable
internal fun MessageDialog(initial: MessageSettings, back: () -> Unit, save: (MessageSettings) -> Unit) {
    var value by remember { mutableStateOf(initial) }
    var text by remember { mutableStateOf(initial.patterns.joinToString("\n")) }
    var invalid by remember { mutableStateOf(false) }
    var saving by remember { mutableStateOf(false) }
    val scope = rememberCoroutineScope()

    AlertDialog(onDismissRequest = back, title = { Text("弹幕与聊天") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                @Composable fun setting(label: String, now: Int, choices: List<Int>, unit: String, set: (Int) -> Unit) {
                    Text("$label　$now$unit")
                    Slider(value = choices.indexOf(now).coerceAtLeast(0).toFloat(),
                        valueRange = 0f..choices.lastIndex.toFloat(), steps = choices.size - 2,
                        onValueChange = { set(choices[it.roundToInt()]) })
                }
                @Composable fun toggle(label: String, enabled: Boolean, set: (Boolean) -> Unit) {
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .toggleable(enabled, role = Role.Switch, onValueChange = set),
                        verticalAlignment = Alignment.CenterVertically) {
                        Text(label, Modifier.weight(1f))
                        Switch(checked = enabled, onCheckedChange = null)
                    }
                }
                setting("字号", value.size, listOf(12, 14, 16, 18, 20, 22, 26, 30), " dp") { value = value.copy(size = it) }
                setting("速度", value.speed, listOf(50, 75, 100, 125, 150, 200), "%") { value = value.copy(speed = it) }
                setting("显示区域", value.area, listOf(25, 50, 75, 100), "%") { value = value.copy(area = it) }
                setting("不透明度", value.opacity, listOf(30, 50, 70, 85, 100), "%") { value = value.copy(opacity = it) }
                setting("刷新率", value.fps, listOf(20, 30, 60), " FPS") { value = value.copy(fps = it) }
                toggle("彩色弹幕", value.color) { value = value.copy(color = it) }
                toggle("弹幕自适应节能", value.adaptive) { value = value.copy(adaptive = it) }
                Text("低电量或发热时减少弹幕特效、密度和刷新率，保持视频画质。仅在前台观看直播时生效。",
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                toggle("普通聊天", value.messages) { value = value.copy(messages = it) }
                toggle("置顶付费留言", value.superChats) { value = value.copy(superChats = it) }
                OutlinedTextField(value = text, onValueChange = { text = it; invalid = false },
                    label = { Text("屏蔽正则，每行一条") }, minLines = 2, maxLines = 6, isError = invalid,
                    enabled = !saving)
                if (invalid) Text("请检查表达式的格式、长度和数量", color = MaterialTheme.colorScheme.error)
            }
        },
        dismissButton = { TextButton(onClick = back) { Text("取消") } },
        confirmButton = {
            TextButton(enabled = !saving, onClick = {
                saving = true
                scope.launch {
                    val patterns = text.lines().map { it.trim() }.filter { it.isNotEmpty() }.distinct()
                    val valid = withContext(Dispatchers.Default) { validPatterns(patterns) }
                    saving = false
                    if (valid) save(value.copy(patterns = patterns)) else invalid = true
                }
            }) { Text("保存") }
        })
}
