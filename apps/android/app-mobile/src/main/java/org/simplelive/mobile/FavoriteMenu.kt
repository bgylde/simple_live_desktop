package org.simplelive.mobile

import android.content.ActivityNotFoundException
import android.content.ClipData
import android.content.ClipboardManager
import android.os.CancellationSignal
import android.os.PersistableBundle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.MoreVert
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.vector.ImageVector
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.simplelive.android.JsonDocument
import org.simplelive.android.publicMessage
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.ImportSummary

// 文本仅适合小列表。系统剪贴板的跨进程传输和文本控件都不接收整份大型备份。
private const val TEXT_LIMIT = 128 * 1024

@Composable
internal fun FavoriteMenu(app: MobileApp, feed: FollowFeed, manage: () -> Unit, onSearch: () -> Unit) {
    var showMenu by remember { mutableStateOf(false) }
    var text by remember { mutableStateOf<String?>(null) }
    var readOnly by remember { mutableStateOf(false) }
    var pending by remember { mutableStateOf<ImportSummary?>(null) }
    var busy by remember { mutableStateOf(false) }
    var document by remember { mutableStateOf<JsonDocument?>(null) }
    val scope = rememberCoroutineScope()
    DisposableEffect(Unit) {
        onDispose {
            document?.cancel()
            pending?.plan?.close()
        }
    }

    fun failed(error: Throwable) {
        busy = false
        app.notice(if (error is JsonDocument.TooLarge) "JSON 列表超过 8 MiB" else error.publicMessage())
    }
    fun preview(bytes: ByteArray) {
        busy = true
        feed.library.run({ it.preview(Kind.FAVORITES, bytes) }, ::failed, { it.plan.close() }) { summary ->
            busy = false
            if (scope.isActive) pending = summary else summary.plan.close()
        }
    }

    val open = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        if (uri.scheme != "content") {
            app.notice("请选择系统文件中的 JSON 列表")
            return@rememberLauncherForActivityResult
        }
        val signal = CancellationSignal()
        val job = JsonDocument(signal::cancel)
        document = job
        busy = true
        scope.launch {
            val result = withContext(Dispatchers.IO) {
                runCatching { job.readFrom(app, uri, signal) }
            }
            document = null
            result.fold(::preview, ::failed)
        }
    }
    val save = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("application/json")) { uri ->
        if (uri == null) return@rememberLauncherForActivityResult
        if (uri.scheme != "content") {
            app.notice("请选择系统文件中的保存位置")
            return@rememberLauncherForActivityResult
        }
        busy = true
        feed.library.run({ it.exportList(Kind.FAVORITES) }, ::failed) { bytes ->
            scope.launch {
                val written = withContext(Dispatchers.IO) {
                    runCatching { checkNotNull(app.contentResolver.openOutputStream(uri, "wt")).use { it.write(bytes) } }
                }
                busy = false
                app.notice(if (written.isSuccess) "已导出关注列表" else "导出失败，请检查存储空间和权限")
            }
        }
    }
    Box {
        IconButton(onClick = { showMenu = true }, enabled = !busy && !feed.saving) {
            Icon(Icons.Default.MoreVert, "关注管理")
        }
        DropdownMenu(showMenu, { showMenu = false }) {
            @Composable fun item(icon: ImageVector, label: String, enabled: Boolean = true, action: () -> Unit) {
                DropdownMenuItem(text = { Text(label) }, leadingIcon = { Icon(icon, null) }, enabled = enabled, onClick = {
                    showMenu = false
                    try {
                        action()
                    } catch (_: ActivityNotFoundException) {
                        app.notice("本机没有文件选择器")
                    }
                })
            }
            item(Icons.Outlined.Save, "导出文件", feed.size > 0) { save.launch("SimpleLive_${System.currentTimeMillis() / 1000}.json") }
            item(Icons.Outlined.FolderOpen, "导入文件") {
                open.launch(arrayOf("application/json", "text/plain", "application/octet-stream"))
            }
            item(Icons.Outlined.TextFields, "导出文本", feed.size > 0) {
                busy = true
                feed.library.run({ it.exportList(Kind.FAVORITES) }, ::failed) { data ->
                    busy = false
                    if (data.size > TEXT_LIMIT) app.notice("内容过长，请导出为文件")
                    else {
                        readOnly = true
                        text = data.decodeToString()
                    }
                }
            }
            item(Icons.Outlined.Description, "导入文本") {
                readOnly = false
                text = ""
            }
            item(Icons.Outlined.Sell, "标签管理", action = manage)
            HorizontalDivider()
            item(Icons.Outlined.Search, "搜索主播", action = onSearch)
        }
    }
    text?.let { content ->
        val clipboard = app.getSystemService(ClipboardManager::class.java)
        AlertDialog(onDismissRequest = { text = null },
            title = { Text(if (readOnly) "导出为文本" else "从文本导入") },
            text = {
                OutlinedTextField(content, {
                    if (it.length <= TEXT_LIMIT) text = it else app.notice("内容过长，请使用文件导入")
                }, minLines = 4, maxLines = 8, readOnly = readOnly, placeholder = { Text("粘贴关注列表 JSON") })
            },
            confirmButton = {
                TextButton(enabled = content.isNotBlank(), onClick = {
                    if (readOnly) {
                        val copied = runCatching {
                            val clip = ClipData.newPlainText("关注列表", content)
                            clip.description.extras = PersistableBundle().apply {
                                putBoolean("android.content.extra.IS_SENSITIVE", true)
                            }
                            clipboard.setPrimaryClip(clip)
                        }
                        app.notice(if (copied.isSuccess) "已复制关注列表" else "复制失败，请使用文件导出")
                    } else preview(content.toByteArray())
                    text = null
                }) { Text(if (readOnly) "复制" else "预览") }
            },
            dismissButton = {
                Row {
                    TextButton(onClick = { text = null }) { Text("关闭") }
                    if (!readOnly) TextButton(onClick = {
                        val input = runCatching { clipboard.primaryClip?.getItemAt(0)?.text }.getOrNull()
                        when {
                            input.isNullOrBlank() -> app.notice("剪贴板没有文本")
                            input.length > TEXT_LIMIT -> app.notice("内容过长，请使用文件导入")
                            else -> text = input.toString()
                        }
                    }) { Text("粘贴") }
                }
            })
    }
    pending?.let { summary ->
        fun discard() {
            pending = null
            summary.plan.close()
        }
        AlertDialog(onDismissRequest = ::discard, title = { Text("关注导入预览") }, text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Text("新增 ${summary.added} 项，更新 ${summary.mergeUpdates} 项，跳过 ${summary.skipped} 项。")
                if (summary.invalid + summary.unsupported > 0)
                    Text("其中 ${summary.invalid} 项损坏，${summary.unsupported} 项不支持。")
                if (summary.reviewRows.isNotEmpty()) Text("待核对的来源序号（前 10 项）：" +
                    summary.reviewRows.take(10).joinToString("、"))
                Text("合并保留已有关注的添加时间及来源未列出的关注。可在数据同步中撤销最近一次列表更改。")
            }
        }, confirmButton = {
            TextButton(enabled = summary.canMerge && summary.hasMergeChanges, onClick = {
                pending = null
                busy = true
                feed.library.run({ db -> summary.plan.use { db.merge(it) } }, ::failed) { count ->
                    busy = false
                    app.notice("已合并 $count 项")
                    feed.load()
                }
            }) { Text("确认合并") }
        }, dismissButton = { TextButton(onClick = ::discard) { Text("取消") } })
    }
}
