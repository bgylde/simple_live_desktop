package org.simplelive.mobile

import android.content.ActivityNotFoundException
import android.content.ContentResolver
import android.content.Context
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts.CreateDocument
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.DeleteOutline
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.FileUpload
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import org.simplelive.player.Backend
import org.simplelive.player.PlaybackState
import java.time.Instant

/**
 * 进程内只有这一条串行队列，清空与读取也排在先前的写入后面。
 * 入队前只取枚举和计数。禁止传入房间、异常、诊断文本或站点返回的字符串。
 */
internal class Diagnostics(private val app: MobileApp) {
    private val preferences = app.getSharedPreferences("diagnostics", Context.MODE_PRIVATE)
    var enabled by mutableStateOf(preferences.getBoolean("enabled", false))
        private set
    @OptIn(kotlinx.coroutines.ExperimentalCoroutinesApi::class)
    private val io = Dispatchers.IO.limitedParallelism(1)
    private val writer = CoroutineScope(io)
    private val active by lazy { app.noBackupFilesDir.resolve("playback.log") }
    private val previous by lazy { app.noBackupFilesDir.resolve("playback.previous.log") }
    private var last: String? = null

    fun enable(value: Boolean) {
        if (enabled == value) return
        enabled = value
        last = null
        preferences.edit().putBoolean("enabled", value).apply()
    }

    fun start(backend: Backend) = append("START backend=${backend.name}")
    fun loadFailed() = append("LOAD_FAILED")
    fun stop() = append("STOP")

    fun update(state: PlaybackState) {
        if (!enabled) return
        val recovery = state.recovery
        append(buildString {
            append(state.phase.name)
            append(" attempt=${state.attempt} retries=${recovery.automaticRetries}")
            append(" switches=${recovery.sourceFallbacks} downgrades=${recovery.qualityFallbacks}")
            if (state.audioOnly) append(" AUDIO_ONLY")
            state.media.backend?.let { append(" backend=${it.name}") }
            state.media.hevcDecoder?.let { append(" hevc=${it.name}") }
            recovery.lastFailure?.let { failure ->
                append(" failure=${failure.stage.name}/${failure.reason.name}")
                failure.safeDetail?.let { detail -> append("/$detail") }
            }
        })
    }

    private fun append(event: String) {
        // 同阶段的进度、码率或帧计数变化无需落盘。
        if (!enabled || event == last) return
        last = event
        val time = System.currentTimeMillis()
        writer.launch {
            val result = runCatching {
                val bytes = "${Instant.ofEpochMilli(time)} v${BuildConfig.VERSION_NAME} $event\n".toByteArray()
                check(bytes.size <= LIMIT)
                if (active.length() + bytes.size > LIMIT) {
                    check(!previous.exists() || previous.delete())
                    check(active.renameTo(previous))
                }
                active.appendBytes(bytes)
            }
            if (result.isFailure) withContext(Dispatchers.Main) {
                if (enabled) {
                    enable(false)
                    app.notice("无法写入日志，已停止记录")
                }
            }
        }
    }

    suspend fun read(): List<String>? = withContext(io) {
        runCatching {
            listOf(previous, active).flatMap { file ->
                check(file.length() <= LIMIT)
                if (file.isFile) file.readLines() else emptyList()
            }
        }.getOrNull()
    }

    suspend fun clear(): Boolean = withContext(io) {
        runCatching {
            for (file in listOf(previous, active)) check(!file.exists() || file.delete())
        }.isSuccess
    }

    companion object {
        private const val LIMIT = 64 * 1024
    }
}

@Composable
internal fun DiagnosticSettings(app: MobileApp) {
    val log = app.playbackLog
    val scope = rememberCoroutineScope()
    var lines by remember { mutableStateOf<List<String>?>(null) }
    var viewing by remember { mutableStateOf(false) }
    var clearing by remember { mutableStateOf(false) }
    var busy by remember { mutableStateOf(true) }
    LaunchedEffect(log) {
        lines = log.read()
        busy = false
    }
    val save = rememberLauncherForActivityResult(CreateDocument("text/plain")) { uri ->
        val snapshot = lines
        if (uri?.scheme == ContentResolver.SCHEME_CONTENT && !snapshot.isNullOrEmpty()) {
            busy = true
            scope.launch {
                val written = withContext(Dispatchers.IO) {
                    runCatching {
                        checkNotNull(app.contentResolver.openOutputStream(uri, "wt")).bufferedWriter().use { out ->
                            snapshot.forEach { out.appendLine(it) }
                        }
                    }.isSuccess
                }
                busy = false
                app.notice(if (written) "已导出播放日志" else "导出失败，请检查写入权限和存储空间")
            }
        }
    }
    OptionGroup("日志记录") {
        PreferenceSwitch("开启日志记录", log.enabled, log::enable)
        Text("仅在本机记录时间、版本、播放状态、重试次数及解码和故障分类，最多保留两份 64 KiB 日志。关闭后保留已有记录。",
            Modifier.padding(horizontal = 16.dp).padding(bottom = 10.dp), style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant)
        if (busy) LinearProgressIndicator(Modifier.fillMaxWidth()) else {
            val snapshot = lines
            when {
                snapshot == null -> Text("无法读取日志", Modifier.padding(16.dp), color = MaterialTheme.colorScheme.error)
                snapshot.isEmpty() -> Text("暂无播放日志", Modifier.padding(16.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
                else -> {
                    MenuLink(Icons.Outlined.Description, "查看日志", "共 ${snapshot.size} 条，时间为 UTC") { viewing = true }
                    MenuLink(Icons.Outlined.FileUpload, "导出日志") {
                        try {
                            save.launch("SimpleLive-${System.currentTimeMillis()}.log")
                        } catch (_: ActivityNotFoundException) {
                            app.notice("未找到系统文件选择器")
                        }
                    }
                }
            }
            if (snapshot == null || snapshot.isNotEmpty()) {
                MenuLink(Icons.Outlined.DeleteOutline, "清空日志") { clearing = true }
            }
        }
    }
    if (viewing) AlertDialog(onDismissRequest = { viewing = false }, title = { Text("播放日志") },
        text = {
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 480.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                items(lines.orEmpty().asReversed()) { row ->
                    Text(row, style = MaterialTheme.typography.bodySmall, fontFamily = FontFamily.Monospace)
                }
            }
        },
        confirmButton = { TextButton(onClick = { viewing = false }) { Text("关闭") } })
    if (clearing) AlertDialog(onDismissRequest = { clearing = false },
        title = { Text("清空日志？") },
        text = { Text("将删除本机保存的全部播放日志，已导出的文件不受影响。") },
        dismissButton = { TextButton(onClick = { clearing = false }) { Text("取消") } },
        confirmButton = {
            TextButton(onClick = {
                clearing = false
                busy = true
                scope.launch {
                    val cleared = log.clear()
                    lines = log.read()
                    busy = false
                    app.notice(if (cleared) "日志已清空" else "未能清空全部日志")
                }
            }) { Text("清空") }
        })
}
