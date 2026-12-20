package org.simplelive.mobile

import android.content.ActivityNotFoundException
import android.content.ContentResolver
import android.os.CancellationSignal
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.activity.result.contract.ActivityResultContracts.OpenDocument
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.json.JSONArray
import org.simplelive.android.JsonDocument
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary

private class PendingProfile(val profile: Profile, val keywords: ImportSummary?)

@Composable
private fun ImportChoice(label: String, enabled: Boolean, change: (Boolean) -> Unit) {
    Row(Modifier.fillMaxWidth().toggleable(enabled, role = Role.Checkbox, onValueChange = change)
        .heightIn(min = 48.dp), verticalAlignment = Alignment.CenterVertically) {
        Checkbox(enabled, onCheckedChange = null)
        Text(label, Modifier.padding(start = 12.dp))
    }
}

@Composable
internal fun OtherSettings(app: MobileApp, back: () -> Unit) {
    var reset by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(false) }
    var document by remember { mutableStateOf<JsonDocument?>(null) }
    var pending by remember { mutableStateOf<PendingProfile?>(null) }
    val scope = rememberCoroutineScope()
    val resolver = app.contentResolver
    DisposableEffect(app) {
        onDispose {
            document?.cancel()
            pending?.keywords?.plan?.close()
        }
    }
    fun failed(message: String) {
        busy = false
        app.notice(message)
    }
    val export = rememberLauncherForActivityResult(CreateDocument("application/json")) { uri ->
        if (uri != null && uri.scheme == ContentResolver.SCHEME_CONTENT) {
            busy = true
            app.library.run({ it.keywords() }, { failed("无法读取屏蔽词") }) { words ->
                scope.launch {
                    val success = withContext(Dispatchers.IO) {
                        runCatching {
                            checkNotNull(resolver.openOutputStream(uri, "wt")).use { app.writeProfile(it, words) }
                        }.isSuccess
                    }
                    busy = false
                    app.notice(if (success) "已导出配置" else "导出失败，请检查存储空间和写入权限")
                }
            }
        }
    }
    val load = rememberLauncherForActivityResult(OpenDocument()) { uri ->
        if (uri != null && uri.scheme == ContentResolver.SCHEME_CONTENT) {
            busy = true
            val signal = CancellationSignal()
            val job = JsonDocument(signal::cancel)
            document = job
            scope.launch {
                val profile = withContext(Dispatchers.IO) {
                    runCatching { Profile.read(job.readFrom(app, uri, signal, Profile.LIMIT)) }.getOrNull()
                }
                document = null
                if (profile == null) {
                    failed("请选择不超过 256 KiB 的 Simple Live v1 JSON 配置")
                } else {
                    app.library.run({ db ->
                        if (profile.words.isEmpty()) null
                        else db.preview(Kind.KEYWORDS, JSONArray(profile.words).toString().toByteArray())
                    }, { failed("无法预览屏蔽词") }, { it?.plan?.close() }) { summary ->
                        busy = false
                        if (scope.isActive) pending = PendingProfile(profile, summary) else summary?.plan?.close()
                    }
                }
            }
        }
    }
    SettingsPage("其他设置", back) {
        OptionGroup("配置管理") {
            if (busy) LinearProgressIndicator(Modifier.fillMaxWidth()) else {
                MenuLink(Icons.Outlined.FileUpload, "导出配置", "保存为 Simple Live v1 JSON 文件") {
                    try {
                        export.launch("simple_live_config.json")
                    } catch (_: ActivityNotFoundException) {
                        app.notice("未找到系统文件选择器")
                    }
                }
                MenuLink(Icons.Outlined.FileDownload, "导入配置", "支持从旧版手机配置导入兼容项") {
                    try {
                        load.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
                    } catch (_: ActivityNotFoundException) {
                        app.notice("未找到系统文件选择器")
                    }
                }
                MenuLink(Icons.Outlined.RestartAlt, "重置配置") { reset = true }
            }
        }
        Text("配置包含外观、导航、直播、关注及弹幕偏好和普通屏蔽词。账号、连接信息、正则、日志和后台听直播开关不参与导入导出。",
            Modifier.padding(12.dp), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        DiagnosticSettings(app)
        if (BuildConfig.DEBUG) OptionGroup("离线播放测试") {
            for (format in listOf("flv", "hls")) {
                MenuLink(Icons.Outlined.PlayCircle, "本地播放测试 · ${format.uppercase()}") { app.open(null, format) }
            }
        }
    }
    if (reset) AlertDialog(
        onDismissRequest = { reset = false },
        title = { Text("重置配置？") },
        text = { Text("将恢复默认外观、导航、直播、弹幕和关注设置，关闭自动后台听直播和日志记录。保留账号、关注、历史、屏蔽规则及已有日志。") },
        dismissButton = { TextButton(onClick = { reset = false }) { Text("取消") } },
        confirmButton = {
            TextButton(onClick = {
                app.resetProfile()
                app.playbackLog.enable(false)
                reset = false
                app.notice("已恢复默认配置")
            }) { Text("重置") }
        },
    )
    pending?.let { item ->
        val summary = item.keywords
        val profile = item.profile
        val canMerge = summary?.let { it.canMerge && it.hasMergeChanges } == true
        val parts = remember(item) { profile.parts }
        var selected by remember(item) { mutableStateOf(parts.keys.toSet()) }
        var includeWords by remember(item) { mutableStateOf(canMerge) }
        fun cancel() {
            pending = null
            summary?.plan?.close()
        }
        AlertDialog(
            onDismissRequest = ::cancel,
            title = { Text("配置导入预览") },
            text = {
                Column(Modifier.verticalScroll(rememberScrollState())) {
                    if (profile.platform != "android") Text("配置来自 ${profile.platform}，与本机平台不同。")
                    Text("识别 ${profile.count} 项兼容设置，跳过 ${profile.skipped} 项。请选择要导入的内容。")
                    for ((part, count) in parts) {
                        ImportChoice("${part.title}（$count 项）", part in selected) {
                            selected = if (it) selected + part else selected - part
                        }
                    }
                    when {
                        summary == null -> Text("不更改屏蔽词。")
                        !summary.canMerge -> Text("合并后屏蔽词超过上限，本次跳过词表。")
                        !canMerge -> Text("屏蔽词没有新增内容。")
                        else -> ImportChoice("合并普通屏蔽词（新增 ${summary.added} 项）", includeWords) {
                            includeWords = it
                        }
                    }
                    Text("不导入账号、连接信息、后台听直播开关和正则。请仅导入可信来源的配置。",
                        Modifier.padding(top = 8.dp), style = MaterialTheme.typography.bodySmall)
                }
            },
            dismissButton = { TextButton(onClick = ::cancel) { Text("取消") } },
            confirmButton = {
                TextButton(enabled = selected.isNotEmpty() || includeWords, onClick = {
                    if (pending !== item) return@TextButton
                    val chosen = selected
                    val merge = includeWords
                    pending = null
                    busy = true
                    // 确认后计划交给存储队列。过期预览不能先写偏好。
                    app.library.run({ db ->
                        if (merge) checkNotNull(summary).plan.use { db.merge(it) } else summary?.plan?.close()
                        profile.applyTo(app, chosen)
                    }, { failed("导入失败或本机数据已更改，请重新预览") }) {
                        busy = false
                        app.notice("已导入配置")
                    }
                }) { Text("确认导入") }
            },
        )
    }
}
