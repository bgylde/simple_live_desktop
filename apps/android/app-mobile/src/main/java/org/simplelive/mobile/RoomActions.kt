package org.simplelive.mobile

import android.content.ClipData
import android.content.ClipboardManager
import android.content.ContentResolver
import android.content.ContentValues
import android.content.Intent
import android.graphics.Bitmap
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.view.PixelCopy
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.annotation.RequiresApi
import androidx.compose.runtime.*
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.IOException

internal class RoomActions(private val session: RoomSession) {
    private val app get() = session.app
    val link get() = session.room?.let(::roomUrl)

    fun share() {
        val url = link ?: return
        val intent = Intent(Intent.ACTION_SEND).apply {
            type = "text/plain"
            putExtra(Intent.EXTRA_TEXT, "${session.title}\n$url")
        }
        launch(Intent.createChooser(intent, "分享直播间"))
    }

    fun copyLink() {
        copy("直播间链接", link ?: return)
    }

    fun copyInfo() = copy("播放信息", playbackSummary(session))

    private fun copy(label: String, text: String) {
        try {
            app.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText(label, text))
            app.notice("已复制$label")
        } catch (_: SecurityException) {
            app.notice("系统未允许写入剪贴板")
        }
    }

    fun open() {
        val url = link ?: return
        val room = session.room ?: return
        // 仅带已校验的公开房间号。虎牙及抖音的客户端内部编号不同，交给 Android 应用链接处理。
        val native = when (room.site) {
            "bilibili" -> "bilibili://live/${room.id}"
            "douyu" -> "douyulink://?type=90001&schemeUrl=" + Uri.encode("douyuapp://room?liveType=0&rid=${room.id}")
            else -> null
        }
        if (native != null) {
            try {
                app.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(native)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
                return
            } catch (_: RuntimeException) {
                app.notice("未找到支持的客户端，将打开网页版")
            }
        }
        launch(Intent(Intent.ACTION_VIEW, Uri.parse(url)))
    }

    private fun launch(intent: Intent) {
        try {
            app.startActivity(intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
        } catch (_: RuntimeException) {
            app.notice("找不到可用的应用")
        }
    }
}

/** 只复制公开的技术参数，不拼入底层的诊断文本、错误原文或播放地址。 */
internal fun playbackSummary(session: RoomSession): String = buildString {
    val state = session.playback
    val media = state.media
    appendLine("Simple Live ${BuildConfig.VERSION_NAME}")
    appendLine("播放状态　${session.phase.name}")
    if (session.room != null && session.entry?.ticket == null) {
        append(session.openProblem ?: "尚未取得播放线路")
        return@buildString
    }
    appendLine(media.backend?.let { "实际播放器　${it.name}" } ?: "首选播放器　${session.options.backend.name}")
    appendLine("线路　${session.source + 1}　尝试 ${state.attempt} 次")
    val codec = when (media.videoMime) {
        "video/avc" -> "AVC"
        "video/hevc" -> "HEVC"
        "video/av01" -> "AV1"
        "video/x-vnd.on2.vp9" -> "VP9"
        else -> null
    }
    if (codec != null) appendLine("视频格式　$codec")
    if (media.width != null && media.height != null) appendLine("分辨率　${media.width} × ${media.height}")
    media.hevcDecoder?.let { appendLine("HEVC 解码　${it.name}") }
    media.packetFps?.toInt()?.let { appendLine("视频包速　$it FPS") }
    media.sampleRateHz?.let { appendLine("音频采样率　$it Hz") }
    media.channels?.let { appendLine("声道数　$it") }
    state.frames.firstRenderedMs?.let { appendLine("首帧渲染　$it ms") }
    media.droppedFrames?.let { appendLine("丢帧　$it") }
    appendLine("接收数据　${state.receivedBytes / 1024} KiB")
    val recovery = state.recovery
    append("重试 ${recovery.automaticRetries} 次　换线 ${recovery.sourceFallbacks} 次　降档 ${recovery.qualityFallbacks} 次")
    recovery.lastFailure?.let { failure ->
        append("\n最近故障　${failure.stage.name} / ${failure.reason.name}")
        failure.safeDetail?.let { detail -> append(" / $detail") }
    }
}

/** Android 10 起只写入本次新建的图片，不申请历史照片或整个存储的访问权限。 */
@RequiresApi(29)
private fun savePicture(resolver: ContentResolver, image: Bitmap, filename: String): Boolean {
    val values = ContentValues().apply {
        put(MediaStore.Images.Media.DISPLAY_NAME, filename)
        put(MediaStore.Images.Media.MIME_TYPE, "image/png")
        put(MediaStore.Images.Media.RELATIVE_PATH, "${Environment.DIRECTORY_PICTURES}/Simple Live")
        put(MediaStore.Images.Media.IS_PENDING, 1)
    }
    val uri = resolver.insert(MediaStore.Images.Media.EXTERNAL_CONTENT_URI, values) ?: return false
    var published = false
    try {
        if (resolver.openOutputStream(uri)?.use { image.compress(Bitmap.CompressFormat.PNG, 100, it) } != true) {
            return false
        }
        values.clear()
        values.put(MediaStore.Images.Media.IS_PENDING, 0)
        published = resolver.update(uri, values, null, null) > 0
        return published
    } finally {
        if (!published) resolver.delete(uri, null, null)
    }
}

/** 仅复制视频表面，不截取聊天、账号和系统界面。旧系统及相册不可用时走文件选择器。 */
@Composable
internal fun rememberFrameCapture(session: RoomSession): () -> Unit {
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    var pending by remember { mutableStateOf<Bitmap?>(null) }
    val destination = rememberLauncherForActivityResult(ActivityResultContracts.CreateDocument("image/png")) { uri ->
        val image = pending ?: return@rememberLauncherForActivityResult
        pending = null
        if (uri == null || uri.scheme != ContentResolver.SCHEME_CONTENT) {
            image.recycle()
        } else {
            scope.launch {
                val saved = withContext(Dispatchers.IO) {
                    try {
                        context.contentResolver.openOutputStream(uri, "wt")?.use {
                            image.compress(Bitmap.CompressFormat.PNG, 100, it)
                        } == true
                    } catch (_: IOException) {
                        false
                    } catch (_: RuntimeException) {
                        false
                    } finally {
                        image.recycle()
                    }
                }
                session.app.notice(if (saved) "截图已保存" else "无法保存截图")
            }
        }
    }
    DisposableEffect(session) {
        onDispose { pending = null }
    }

    return capture@{
        if (pending != null) return@capture
        val surface = session.videoSurface() ?: return@capture session.app.notice("暂无可用画面")
        val media = session.playback.media
        val width = media.width?.takeIf { it > 0 } ?: surface.width
        val height = media.height?.takeIf { it > 0 } ?: surface.height
        val size = maxOf(width, height).coerceAtLeast(1)
        val factor = minOf(1f, 1920f / size)
        val bitmap = Bitmap.createBitmap((width * factor).toInt().coerceAtLeast(1),
            (height * factor).toInt().coerceAtLeast(1), Bitmap.Config.ARGB_8888)
        pending = bitmap
        fun failed() {
            pending = null
            bitmap.recycle()
            session.app.notice("暂时无法截图")
        }
        try {
            PixelCopy.request(surface, bitmap, { result ->
                if (pending !== bitmap) bitmap.recycle()
                else if (result != PixelCopy.SUCCESS || session.videoSurface() !== surface) failed()
                else scope.launch {
                    val filename = "SimpleLive-${System.currentTimeMillis()}.png"
                    val saved = Build.VERSION.SDK_INT >= 29 && withContext(Dispatchers.IO) {
                        runCatching { savePicture(context.contentResolver, bitmap, filename) }.getOrDefault(false)
                    }
                    if (saved) {
                        pending = null
                        bitmap.recycle()
                        session.app.notice("已保存截图至相册")
                    } else try {
                        destination.launch(filename)
                    } catch (_: RuntimeException) {
                        failed()
                    }
                }
            }, Handler(Looper.getMainLooper()))
        } catch (_: IllegalArgumentException) {
            failed()
        }
    }
}
