package org.simplelive.mobile

import android.app.Activity
import android.media.AudioManager
import android.os.SystemClock
import android.provider.Settings
import androidx.activity.compose.BackHandler
import androidx.activity.compose.LocalActivity
import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.gestures.detectVerticalDragGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Settings
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay
import org.simplelive.player.Phase
import kotlin.math.roundToInt

private enum class Menu { MORE, QUALITY, SOURCE, TIMER, MESSAGES }

@Composable
internal fun PlayerScreen(
    session: RoomSession, pip: Boolean, supportsPip: Boolean,
    enterPip: () -> Unit, close: () -> Unit
) {
    val host = checkNotNull(LocalActivity.current)
    var controls by remember { mutableStateOf(true) }
    var locked by remember { mutableStateOf(false) }
    var fullscreen by remember { mutableStateOf(false) }
    var chat by remember { mutableStateOf(true) }
    var menu by remember { mutableStateOf<Menu?>(null) }
    var gesture by remember { mutableStateOf("") }
    var lastAction by remember { mutableLongStateOf(0L) }
    val touch = { lastAction = SystemClock.elapsedRealtime() }
    val back = {
        when {
            locked -> { locked = false; controls = true; touch() }
            fullscreen -> { fullscreen = false; controls = true; touch() }
            else -> close()
        }
    }
    BackHandler(!pip) { back() }
    LaunchedEffect(controls, lastAction, menu, session.playing) {
        if (controls && menu == null && session.playing) {
            delay(4500)
            controls = false
        }
    }
    LaunchedEffect(gesture) {
        if (gesture.isNotBlank()) { delay(900); gesture = "" }
    }
    LaunchedEffect(pip) { if (pip) { menu = null; controls = false } }
    DisposableEffect(host) {
        val original = host.window.attributes.screenBrightness
        onDispose {
            host.window.attributes = host.window.attributes.apply { screenBrightness = original }
        }
    }

    BoxWithConstraints(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.background)) {
        val split = maxWidth >= 780.dp && maxHeight >= 480.dp && maxWidth > maxHeight
        val immersive = !pip && (fullscreen || maxWidth > maxHeight && !split)
        val panel = !pip && !immersive
        val beside = panel && split
        val portraitHeight = minOf(maxWidth * 9 / 16, maxHeight * 0.48f)
        val safe = if (immersive || pip) Modifier else Modifier.windowInsetsPadding(WindowInsets.safeDrawing)
        LaunchedEffect(pip, panel, chat) { session.interactive(chat && panel, pip) }
        DisposableEffect(immersive, pip, host) {
            val bars = WindowCompat.getInsetsController(host.window, host.window.decorView)
            if (immersive && !pip) {
                bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
                bars.hide(WindowInsetsCompat.Type.systemBars())
            }
            onDispose { if (immersive) bars.show(WindowInsetsCompat.Type.systemBars()) }
        }
        Row(Modifier.fillMaxSize().then(safe)) {
            Column(Modifier.fillMaxHeight().weight(if (beside) 1.7f else 1f)) {
                val video = if (panel && !beside) Modifier.fillMaxWidth().height(portraitHeight)
                    else Modifier.fillMaxWidth().weight(1f)
                Box(video.background(Color.Black)) {
                    // AndroidView 始终处于同一组合位置，分屏、全屏和画中画仅改变约束。
                    AndroidView(factory = { VideoPlane(it).also(session::attach) }, modifier = Modifier.fillMaxSize(),
                        onReset = null, onRelease = session::detach, update = {})
                    if (!pip) {
                        Box(Modifier.fillMaxSize()
                            .pointerInput(locked) {
                                detectTapGestures(onTap = { controls = !controls; touch() },
                                    onDoubleTap = { if (!locked) { session.togglePlayback(); controls = true; touch() } })
                            }
                            .playerDrag(host, !locked) { gesture = it; touch() })
                        if (session.diagnostics && session.metrics.isNotEmpty()) {
                            Text(session.metrics, Modifier.align(Alignment.TopStart)
                                .padding(start = 10.dp, top = if (controls) 48.dp else 10.dp)
                                .background(Color.Black.copy(alpha = .68f), RoundedCornerShape(6.dp))
                                .padding(horizontal = 8.dp, vertical = 4.dp),
                                fontSize = 10.sp, lineHeight = 13.sp, color = Color.White)
                        }
                        val center = gesture.ifBlank { session.status }
                        if (center.isNotBlank()) {
                            Surface(Modifier.align(Alignment.Center), shape = RoundedCornerShape(12.dp),
                                color = Color(0xDB111D29)) {
                                if (session.phase == Phase.FAILED) {
                                    TextButton(onClick = session::togglePlayback) { Text("$center　重试") }
                                } else Text(center, Modifier.padding(12.dp), fontSize = 14.sp)
                            }
                        }
                        androidx.compose.animation.AnimatedVisibility(controls || session.phase == Phase.FAILED, Modifier.matchParentSize()) {
                            if (locked) {
                                Box(Modifier.fillMaxSize()) {
                                    FilledTonalButton(onClick = { locked = false; touch() },
                                        modifier = Modifier.align(Alignment.CenterStart).padding(16.dp)) { Text("解锁") }
                                }
                            } else {
                                Column(Modifier.fillMaxSize().background(Brush.verticalGradient(
                                    0f to Color.Black.copy(alpha = .65f), .36f to Color.Transparent,
                                    .65f to Color.Transparent, 1f to Color.Black.copy(alpha = .77f)))) {
                                    Row(verticalAlignment = Alignment.CenterVertically) {
                                        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回", tint = Color.White) }
                                        Text(session.title, Modifier.weight(1f), color = Color.White,
                                            fontSize = 15.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                                        TextButton(onClick = { locked = true; controls = false }) { Text("锁定", color = Color.White) }
                                        IconButton(onClick = { menu = Menu.MORE }) {
                                            Icon(Icons.Default.Settings, "播放设置", tint = Color.White)
                                        }
                                    }
                                    Spacer(Modifier.weight(1f))
                                    Row(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(horizontal = 4.dp),
                                        verticalAlignment = Alignment.CenterVertically) {
                                        TextButton(onClick = { session.togglePlayback(); touch() }) {
                                            Text(when (session.phase) {
                                                Phase.PAUSED -> "继续"
                                                Phase.FAILED -> "重试"
                                                else -> "暂停"
                                            }, color = Color.White)
                                        }
                                        TextButton(onClick = { session.toggleDanmaku(); touch() }) {
                                            Text(if (session.enabled) "弹幕开" else "弹幕关",
                                                color = if (session.enabled) MaterialTheme.colorScheme.primary else Color.White)
                                        }
                                        if (session.entry?.ticket != null) {
                                            TextButton(onClick = { menu = Menu.QUALITY }) { Text("画质", color = Color.White) }
                                            TextButton(onClick = { menu = Menu.SOURCE }) { Text("线路", color = Color.White) }
                                        }
                                        if (supportsPip && session.playing) TextButton(onClick = enterPip) {
                                            Text("画中画", color = Color.White)
                                        }
                                        if (panel || fullscreen) TextButton(onClick = { fullscreen = !fullscreen; touch() }) {
                                            Text(if (fullscreen) "退出全屏" else "全屏", color = Color.White)
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                if (panel) {
                    RoomHeader(session, chat, { chat = !chat }) { menu = Menu.MORE }
                    if (!beside) Conversation(session, chat, Modifier.weight(1f))
                }
            }
            if (beside) Conversation(session, chat, Modifier.weight(1f).fillMaxHeight())
        }
    }

    if (!pip) menu?.let { choice ->
        PlaybackMenu(choice, session, { menu = it }, { menu = null; touch() })
    }
}

@Composable
private fun RoomHeader(session: RoomSession, chat: Boolean, toggleChat: () -> Unit, options: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(start = 16.dp, end = 10.dp, top = 14.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(session.room?.name ?: "Simple Live", fontSize = 19.sp, fontWeight = FontWeight.SemiBold,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(session.title, fontSize = 13.sp, color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
            if (session.room != null) {
                FilledTonalButton(onClick = session::toggleFollow) {
                    Text(if (session.followed) "已关注" else "关注")
                }
            }
        }
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(7.dp).clip(CircleShape).background(if (session.playing) Color(0xFF44DBAC) else Color.Gray))
            Text(if (session.listening) "  已开启后台播放" else if (session.playing) "  直播中" else "  直播间",
                style = MaterialTheme.typography.labelMedium)
            Spacer(Modifier.weight(1f))
            TextButton(onClick = toggleChat) { Text(if (chat) "收起聊天" else "显示聊天") }
            TextButton(onClick = options) { Text("更多") }
        }
    }
    HorizontalDivider(color = Color(0xFF1B2A3E))
}

@Composable
private fun Conversation(session: RoomSession, chat: Boolean, modifier: Modifier) {
    Column(modifier) {
        if (chat && (session.messageSettings.messages || session.messageSettings.superChats)) {
            session.chatStatus?.let {
                Text(it, Modifier.padding(12.dp), color = MaterialTheme.colorScheme.secondary, fontSize = 13.sp)
            }
            ChatPane(session.lines, Modifier.fillMaxSize())
        } else {
            Text(if (chat) "已关闭聊天与付费留言" else "聊天已收起",
                Modifier.padding(20.dp), color = MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }
}

@Composable
private fun PlaybackMenu(type: Menu, session: RoomSession, go: (Menu) -> Unit, close: () -> Unit) {
    val title = when (type) {
        Menu.MORE -> "播放设置"
        Menu.QUALITY -> "画质"
        Menu.SOURCE -> "线路"
        Menu.TIMER -> "定时关闭"
        Menu.MESSAGES -> {
            MessageDialog(session.messageSettings, { go(Menu.MORE) }) { session.configureMessages(it); close() }
            return
        }
    }
    AlertDialog(onDismissRequest = close, title = { Text(title) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                @Composable fun option(text: String, selected: Boolean = false, click: () -> Unit) {
                    TextButton(onClick = click, modifier = Modifier.fillMaxWidth()) {
                        Text(text, Modifier.weight(1f), color = MaterialTheme.colorScheme.onSurface)
                        if (selected) Text("已选")
                    }
                }
                when (type) {
                    Menu.MORE -> {
                        option(if (session.listening) "关闭后台听直播" else "开启后台听直播") {
                            session.enableListening(!session.listening)
                            close()
                        }
                        Text("切到后台只解码音频，直播流仍可能包含视频流量。",
                            color = MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 12.sp)
                        option("弹幕与聊天") { go(Menu.MESSAGES) }
                        if (session.entry?.ticket != null) {
                            option("选择画质") { go(Menu.QUALITY) }
                            option("切换线路") { go(Menu.SOURCE) }
                        }
                        option("定时关闭") { go(Menu.TIMER) }
                        option(if (session.diagnostics) "关闭播放诊断" else "查看播放诊断") {
                            session.showDiagnostics()
                            close()
                        }
                    }
                    Menu.QUALITY -> session.entry?.let { entry ->
                        entry.qualities.forEachIndexed { i, item ->
                            val active = i == session.quality
                            val text = if (active && session.playback.recovery.qualityFallbacks > 0)
                                "${item.label}（自动降档）" else item.label
                            option(text, active) { session.selectQuality(entry, i); close() }
                        }
                    }
                    Menu.SOURCE -> session.entry?.let { entry ->
                        entry.sources.forEachIndexed { i, item ->
                            val active = i == session.source
                            val text = if (active && session.automaticSource) "${item.label}（自动换线）" else item.label
                            option(text, active) { session.selectSource(entry, i); close() }
                        }
                    }
                    Menu.MESSAGES -> Unit
                    Menu.TIMER -> {
                        if (session.timerAt > 0) {
                            val left = ((session.timerAt - SystemClock.elapsedRealtime()) / 60_000 + 1).coerceAtLeast(1)
                            Text("约剩 $left 分钟", color = MaterialTheme.colorScheme.secondary)
                        }
                        listOf(0, 15, 30, 45, 60, 90, 120).forEach { n ->
                            option(if (n == 0) "取消定时" else "$n 分钟") { session.setTimer(n); close() }
                        }
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = close) { Text("返回") } })
}

/** 仅在播放器区域接受上下拖动。亮度只作用于当前窗口。 */
private fun Modifier.playerDrag(host: Activity, enabled: Boolean, feedback: (String) -> Unit): Modifier {
    if (!enabled) return this
    return pointerInput(host) {
        val audio = host.getSystemService(AudioManager::class.java)
        val stream = AudioManager.STREAM_MUSIC
        var brightness = true
        var ratio = 0f
        val maximum = audio.getStreamMaxVolume(stream).coerceAtLeast(1)
        detectVerticalDragGestures(onDragStart = { point ->
            brightness = point.x < size.width / 2
            val window = host.window.attributes.screenBrightness
            ratio = if (!brightness) audio.getStreamVolume(stream).toFloat() / maximum
            else if (window >= 0) window
            else Settings.System.getInt(host.contentResolver, Settings.System.SCREEN_BRIGHTNESS, 128) / 255f
        }) { change, delta ->
            change.consume()
            ratio = (ratio - delta / size.height.coerceAtLeast(1)).coerceIn(if (brightness) .02f else 0f, 1f)
            if (brightness) {
                host.window.attributes = host.window.attributes.apply { screenBrightness = ratio }
            } else if (!audio.isVolumeFixed) {
                val next = (ratio * maximum).roundToInt()
                if (audio.getStreamVolume(stream) != next) audio.setStreamVolume(stream, next, 0)
            }
            feedback((if (brightness) "亮度 " else "音量 ") + "${(ratio * 100).roundToInt()}%")
        }
    }
}
