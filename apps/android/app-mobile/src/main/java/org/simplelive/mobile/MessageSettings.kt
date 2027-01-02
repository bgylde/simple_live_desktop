package org.simplelive.mobile

import android.content.SharedPreferences
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Add
import androidx.compose.material.icons.outlined.ArrowDropDown
import androidx.compose.material.icons.outlined.Remove
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.simplelive.danmaku.ChatOptions
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.overlayFpsOptions
import org.simplelive.danmaku.validPatterns
import kotlin.math.roundToInt

internal data class MessageSettings(
    val size: Int = 16,
    val speed: Int = 100,
    val area: Int = 50,
    val opacity: Int = 85,
    val fps: Int = DanmakuStyle.FPS_AUTO,
    val color: Boolean = true,
    val messages: Boolean = true,
    val superChats: Boolean = true,
    val patterns: List<String> = emptyList(),
    val adaptive: Boolean = true,
    val topMargin: Int = 0,
    val bottomMargin: Int = 0,
    val fontWeight: Int = 4,
    val blockEmotes: Boolean = false,
) {
    fun style(enabled: Boolean, words: List<String>) = DanmakuStyle(enabled, size.toFloat(),
        speed / 100f, area / 100f, opacity / 100f, fps, words, patterns, color, fontWeight = fontWeight * 100,
        blockEmotes = blockEmotes)

    fun chat(words: List<String>) = ChatOptions(messages, superChats, words, patterns)

    fun save(store: SharedPreferences) {
        store.edit().putInt("size", size).putInt("speed", speed).putInt("area", area)
            .putInt("opacity", opacity).putInt("fps", fps).putBoolean("color", color)
            .putBoolean("messages", messages).putBoolean("superChats", superChats)
            .putBoolean("adaptiveDanmaku", adaptive).putBoolean("blockEmotes", blockEmotes)
            .putInt("danmuTop", topMargin).putInt("danmuBottom", bottomMargin)
            .putInt("danmuFontWeight", fontWeight)
            .putString("patterns", patterns.joinToString("\n")).apply()
    }

    companion object {
        fun load(store: SharedPreferences) = MessageSettings(
            store.getInt("size", 16), store.getInt("speed", 100), store.getInt("area", 50),
            store.getInt("opacity", 85),
            store.getInt("fps", DanmakuStyle.FPS_AUTO).coerceAtLeast(DanmakuStyle.FPS_AUTO),
            store.getBoolean("color", true),
            store.getBoolean("messages", true), store.getBoolean("superChats", true),
            store.getString("patterns", "").orEmpty().lines().filter { it.isNotBlank() },
            store.getBoolean("adaptiveDanmaku", true),
            store.getInt("danmuTop", 0).coerceIn(0, 48),
            store.getInt("danmuBottom", 0).coerceIn(0, 48),
            store.getInt("danmuFontWeight", 4).coerceIn(1, 9),
            store.getBoolean("blockEmotes", false),
        )
    }
}

@Composable
private fun OverlayFpsPicker(selected: Int, choose: (Int) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Row(Modifier.fillMaxWidth().clickable { open = true }.heightIn(min = 56.dp),
        verticalAlignment = Alignment.CenterVertically) {
        Text("弹幕刷新率", Modifier.weight(1f))
        Text(if (selected == DanmakuStyle.FPS_AUTO) "自动" else "$selected FPS",
            color = MaterialTheme.colorScheme.primary)
        Icon(Icons.Outlined.ArrowDropDown, contentDescription = null)
    }
    if (!open) return

    // 打开时读当前窗口所在屏幕。折叠或外接屏切换时重新计算，保留原先选中的档位。
    val view = LocalView.current
    val rates = remember(view, LocalConfiguration.current, LocalFold.current, selected) {
        overlayFpsOptions(view.display, selected)
    }
    AlertDialog(
        onDismissRequest = { open = false },
        title = { Text("弹幕刷新率") },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState()).selectableGroup()) {
                rates.forEach { option ->
                    val checked = selected == option.fps
                    Row(Modifier.fillMaxWidth().heightIn(min = 48.dp)
                        .selectable(checked, role = Role.RadioButton) {
                            open = false
                            choose(option.fps)
                        }, horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.CenterVertically) {
                        RadioButton(checked, onClick = null)
                        Text(option.label)
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = { open = false }) { Text("取消") } },
    )
}

/** 设置页在松开滑块时写入，房间弹窗在用户点保存前只调整副本。 */
@Composable
internal fun MessageControls(
    value: MessageSettings,
    update: (MessageSettings) -> Unit,
    commit: () -> Unit = {},
) {
    @Composable fun setting(
        label: String, now: Int, choices: List<Int>, unit: String,
        display: String = "$now$unit", set: (Int) -> MessageSettings,
    ) {
        val index = choices.indexOf(now).coerceAtLeast(0)
        fun step(to: Int) {
            update(set(choices[to]))
            commit()
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Text(label, Modifier.weight(1f))
            Text(display, color = MaterialTheme.colorScheme.primary)
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            IconButton(enabled = index > 0, onClick = { step(index - 1) }) {
                Icon(Icons.Outlined.Remove, "减小$label")
            }
            Slider(
                value = index.toFloat(),
                valueRange = 0f..choices.lastIndex.toFloat(),
                steps = if (choices.size > 16) 0 else choices.size - 2,
                onValueChange = { update(set(choices[it.roundToInt()])) },
                onValueChangeFinished = commit,
                modifier = Modifier.weight(1f).semantics {
                    contentDescription = label
                    stateDescription = display
                },
            )
            IconButton(enabled = index < choices.lastIndex, onClick = { step(index + 1) }) {
                Icon(Icons.Outlined.Add, "增大$label")
            }
        }
    }
    @Composable fun toggle(label: String, enabled: Boolean, set: (Boolean) -> MessageSettings) {
        Row(Modifier.fillMaxWidth().toggleable(enabled, role = Role.Switch) {
            update(set(it))
            commit()
        }.heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(label, Modifier.weight(1f))
            Switch(checked = enabled, onCheckedChange = null)
        }
    }
    val sizes = remember { (10..40).toList() }
    val percent = remember { (10..100).toList() }
    val margins = remember { (0..48).toList() }
    val weights = remember { listOf("极细", "很细", "细", "正常", "稍粗", "偏粗", "粗", "很粗", "极粗") }
    OverlayFpsPicker(value.fps) {
        update(value.copy(fps = it))
        commit()
    }
    setting("显示区域", value.area, percent, "%") { value.copy(area = it) }
    setting("不透明度", value.opacity, percent, "%") { value.copy(opacity = it) }
    setting("字体大小", value.size, sizes, " dp") { value.copy(size = it) }
    setting("字体粗细", value.fontWeight, (1..9).toList(), "", weights[value.fontWeight - 1]) {
        value.copy(fontWeight = it)
    }
    setting("滚动速度", value.speed, listOf(50, 75, 100, 125, 150, 200), "%") { value.copy(speed = it) }
    setting("顶部边距", value.topMargin, margins, " dp") { value.copy(topMargin = it) }
    setting("底部边距", value.bottomMargin, margins, " dp") { value.copy(bottomMargin = it) }
    toggle("屏蔽图片表情", value.blockEmotes) { value.copy(blockEmotes = it) }
    toggle("彩色弹幕", value.color) { value.copy(color = it) }
    toggle("弹幕自适应节能", value.adaptive) { value.copy(adaptive = it) }
    Text("低电量或发热时减少弹幕特效、密度和刷新率，保持视频画质。仅在前台观看直播时生效。",
        style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    toggle("普通聊天", value.messages) { value.copy(messages = it) }
    toggle("置顶付费留言", value.superChats) { value.copy(superChats = it) }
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
                MessageControls(value, update = { value = it })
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
