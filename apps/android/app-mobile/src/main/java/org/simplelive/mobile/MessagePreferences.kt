package org.simplelive.mobile

import android.content.Context
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import org.json.JSONArray
import org.simplelive.android.publicMessage
import org.simplelive.danmaku.validPatterns

@Composable
internal fun MessagePreferences(app: MobileApp, back: () -> Unit) {
    val prefs = remember(app) { app.getSharedPreferences("watch", Context.MODE_PRIVATE) }
    var current by remember { mutableStateOf(MessageSettings.load(prefs)) }
    var enabled by remember { mutableStateOf(prefs.getBoolean("danmaku", true)) }
    var keywords by remember { mutableStateOf(false) }
    SettingsPage("弹幕设置", back) {
        OptionGroup("弹幕屏蔽") {
            MenuLink(Icons.Outlined.Block, "关键词屏蔽", "屏幕弹幕和聊天区共用关键词及正则表达式") { keywords = true }
        }
        OptionGroup("弹幕设置") {
            PreferenceSwitch("默认开启弹幕", enabled) {
                enabled = it
                prefs.edit().putBoolean("danmaku", it).apply()
            }
            HorizontalDivider(Modifier.padding(horizontal = 16.dp))
            Column(Modifier.padding(horizontal = 16.dp, vertical = 12.dp)) {
                MessageControls(current, update = { current = it }, commit = { current.save(prefs) })
            }
        }
    }
    if (keywords) KeywordDialog(app) {
        current = MessageSettings.load(prefs)
        keywords = false
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun KeywordDialog(app: MobileApp, back: () -> Unit) {
    val prefs = remember(app) { app.getSharedPreferences("watch", Context.MODE_PRIVATE) }
    val initialPatterns = remember(prefs) { MessageSettings.load(prefs).patterns }
    var patterns by remember { mutableStateOf(initialPatterns) }
    var original by remember { mutableStateOf<List<String>?>(null) }
    var words by remember { mutableStateOf<List<String>>(emptyList()) }
    var input by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var saving by remember { mutableStateOf(false) }
    LaunchedEffect(app) {
        app.library.run({ it.keywords() }, { error = it.publicMessage() }) {
            original = it
            words = it
        }
    }
    fun add(): Boolean {
        val extra = input.lineSequence().map { it.trim() }.filter { it.isNotEmpty() }.toList()
        // 只解析主动输入的 /表达式/，同步或导入的普通词始终按字面处理。
        val (expressions, literals) = extra.partition { it.length >= 2 && it.first() == '/' && it.last() == '/' }
        val next = (words + literals).distinct()
        val regex = (patterns + expressions.map { it.substring(1, it.lastIndex) }).distinct()
        error = when {
            next.size > 256 || regex.size > 256 -> "普通关键词和正则表达式各最多 256 项"
            regex.any { it.isBlank() } -> "正则表达式不能为空"
            (literals + regex).any { it.length > 64 || it.any(Char::isISOControl) } ->
                "每项最多 64 个字符，不能含控制字符"
            else -> null
        }
        if (error != null) return false
        words = next
        patterns = regex
        input = ""
        return true
    }
    AlertDialog(
        onDismissRequest = { if (!saving) back() },
        title = { Text("关键词屏蔽") },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                if (original == null && error == null) LinearProgressIndicator(Modifier.fillMaxWidth())
                if (original != null) {
                    OutlinedTextField(
                        input, { input = it; error = null }, Modifier.fillMaxWidth(),
                        label = { Text("关键词或 /正则表达式/") }, maxLines = 4, enabled = !saving,
                        keyboardOptions = KeyboardOptions(imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { add() }),
                        trailingIcon = {
                            IconButton(enabled = !saving && input.isNotBlank(), onClick = { add() }) {
                                Icon(Icons.Outlined.Add, "添加")
                            }
                        },
                    )
                    Text("每行一项。用 / 包住正则表达式，如 /[0-9]+/。正则仅保存在本机。",
                        style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(vertical = 10.dp))
                    Text("已添加 ${words.size} 个关键词和 ${patterns.size} 条正则，点击标签移除。",
                        style = MaterialTheme.typography.labelMedium)
                }
                error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
                FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    patterns.forEach { pattern ->
                        InputChip(
                            selected = true, enabled = !saving,
                            onClick = { patterns = patterns - pattern; error = null },
                            label = { Text("/$pattern/") },
                            trailingIcon = { Icon(Icons.Outlined.Close, "移除正则", Modifier.size(16.dp)) },
                        )
                    }
                    words.forEach { word ->
                        InputChip(
                            selected = false, enabled = !saving,
                            onClick = { words = words - word; error = null },
                            label = { Text(word) },
                            trailingIcon = { Icon(Icons.Outlined.Close, "移除", Modifier.size(16.dp)) },
                        )
                    }
                }
            }
        },
        dismissButton = { TextButton(enabled = !saving, onClick = back) { Text("取消") } },
        confirmButton = {
            TextButton(enabled = !saving && original != null, onClick = {
                if (!add()) return@TextButton
                if (original == words && initialPatterns == patterns) return@TextButton back()
                saving = true
                val expected = original
                val next = words
                val regex = patterns
                app.library.run({ db ->
                    when {
                        regex != initialPatterns && !validPatterns(regex) -> "请检查正则表达式格式及复杂度"
                        db.keywords() != expected || MessageSettings.load(prefs).patterns != initialPatterns ->
                            "屏蔽词已更改，请关闭后重新打开"
                        else -> {
                            if (expected != next) db.saveKeywords(JSONArray(next).toString().toByteArray())
                            null
                        }
                    }
                }, { saving = false; error = it.publicMessage() }) { issue ->
                    saving = false
                    if (issue == null) {
                        if (initialPatterns != regex) {
                            val session = app.session
                            if (session != null) session.configureMessages(session.messageSettings.copy(patterns = regex))
                            else prefs.edit().putString("patterns", regex.joinToString("\n")).apply()
                        }
                        if (expected != next) {
                            app.session?.loadKeywords()
                            app.webDavAutoSync.scheduleAfterChange()
                        }
                        app.notice("已保存屏蔽词")
                        back()
                    } else error = issue
                }
            }) { Text("保存") }
        },
    )
}
