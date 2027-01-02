package org.simplelive.mobile

import android.app.Activity
import android.content.pm.ActivityInfo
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalLayoutDirection
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import kotlinx.coroutines.delay
import org.simplelive.player.Phase
import kotlin.math.roundToInt

@Composable
internal fun PlayerScreen(
    session: RoomSession, pip: Boolean, supportsPip: Boolean,
    enterPip: () -> Unit, close: () -> Unit
) {
    val host = checkNotNull(LocalActivity.current)
    val actions = remember(session) { RoomActions(session) }
    val capture = rememberFrameCapture(session)
    var controls by remember { mutableStateOf(true) }
    var locked by remember { mutableStateOf(false) }
    var fullscreen by session.fullscreen
    var directionOverride by remember(session) { mutableStateOf<FullscreenDirection?>(null) }
    val configuration = LocalConfiguration.current
    val phone = configuration.smallestScreenWidthDp < 600 && LocalFold.current == null &&
        !host.isInMultiWindowMode
    val defaultPortrait = session.options.defaultWatchMode == DefaultWatchMode.PORTRAIT
    val direction = if (fullscreen && phone && !pip)
        directionOverride ?: if (defaultPortrait) FullscreenDirection.PORTRAIT else session.options.direction.resolve(session.videoAspect)
    else FullscreenDirection.AUTO
    LaunchedEffect(fullscreen) { if (!fullscreen) directionOverride = null }
    val portrait = direction == FullscreenDirection.PORTRAIT
    val canRotate = phone && (fullscreen || configuration.orientation == android.content.res.Configuration.ORIENTATION_LANDSCAPE)
    fun rotateFullscreen() {
        directionOverride = if (portrait) FullscreenDirection.LANDSCAPE else FullscreenDirection.PORTRAIT
        fullscreen = true
    }
    val messages = session.options.portraitMessages
    var menu by remember { mutableStateOf<RoomMenu?>(null) }
    var gesture by remember { mutableStateOf("") }
    var lastAction by remember { mutableLongStateOf(0L) }
    val touch = { lastAction = SystemClock.elapsedRealtime() }
    val back = {
        when {
            menu != null -> menu = null
            locked -> { locked = false; controls = true; touch() }
            // 从横屏全屏退出时：若默认观看方式为竖屏全屏，回到竖屏全屏而非跌回半屏分栏。
            fullscreen && !portrait && defaultPortrait && phone -> {
                directionOverride = FullscreenDirection.PORTRAIT
                controls = true
                touch()
            }
            // 默认观看方式为竖屏全屏时，在竖屏全屏按返回直接退出直播间（开启自动小窗时先入小窗）。
            fullscreen && portrait && defaultPortrait -> {
                if (session.options.autoPipOnExit && supportsPip && session.playing && !pip) enterPip()
                else close()
            }
            fullscreen -> { fullscreen = false; controls = true; touch() }
            else -> {
                if (session.options.autoPipOnExit && supportsPip && session.playing && !pip) enterPip()
                else close()
            }
        }
    }
    BackHandler(!pip) { back() }
    LaunchedEffect(portrait, pip) {
        if (portrait && !locked) controls = true
    }
    LaunchedEffect(controls, lastAction, menu, session.playing, portrait) {
        if (!portrait && controls && menu == null && session.playing) {
            delay(5000)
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

    BoxWithConstraints(Modifier.fillMaxSize().background(Color.Black)) {
        val padding = WindowInsets.safeDrawing.asPaddingValues()
        val layoutDirection = LocalLayoutDirection.current
        val left = padding.calculateLeftPadding(layoutDirection)
        val top = padding.calculateTopPadding()
        val width = maxWidth - left - padding.calculateRightPadding(layoutDirection)
        val height = maxHeight - top - padding.calculateBottomPadding()
        val hinge = LocalFold.current?.takeUnless { pip }?.takeIf {
            val before = it.start - if (it.vertical) left else top
            val after = (if (it.vertical) width else height) - before - (it.end - it.start)
            minOf(before, after) >= 140.dp
        }
        val tablet = maxWidth >= 780.dp && maxHeight >= 480.dp && maxWidth > maxHeight
        val landscape = maxWidth > maxHeight && !tablet && hinge == null
        var landscapePanel by remember(landscape) { mutableStateOf(false) }
        val immersive = !pip && (fullscreen || (landscape && !landscapePanel))
        val panel = !pip && (!immersive || hinge != null)
        val beside = panel && (hinge?.vertical ?: (tablet || landscape))
        fun toggleFull() {
            landscapePanel = landscape && immersive
            fullscreen = !immersive
            controls = true
            touch()
        }
        val gap = if (hinge == null) 0.dp else hinge.end - hinge.start
        val pageWidth = when {
            !beside -> width
            hinge != null -> if (layoutDirection == LayoutDirection.Ltr) hinge.start - left else width - (hinge.end - left)
            else -> width - minOf(width * .5f, (width * .34f).coerceIn(300.dp, 420.dp))
        }
        val portraitHeight = if (hinge != null && !hinge.vertical) {
            hinge.start - top - if (immersive) 0.dp else 52.dp
        } else minOf(width * 9 / 16, height * .46f)
        val sc = immersive && session.options.showPlayerSc && session.messageSettings.superChats &&
            session.supportsPinned
        val chat = panel || (portrait && (messages == PortraitMessages.CHAT || menu == RoomMenu.CHAT))
        val showSc = sc && (!portrait || messages != PortraitMessages.OFF)
        val hideScrolling = portrait && (messages != PortraitMessages.SCROLL || !controls || menu == RoomMenu.CHAT)
        LaunchedEffect(session, pip, chat, showSc, hideScrolling) {
            session.interactive(chat, pip, showSc, hideScrolling)
        }
        PlayerWindow(host, immersive, direction)

        // 铰链坐标以窗口左上角为原点。只改变约束，避免旋转、避让和画中画重建视频 Surface。
        val surface = if (panel) Modifier.background(MaterialTheme.colorScheme.surface).padding(padding) else Modifier
        Row(Modifier.fillMaxSize().then(surface)) {
            Column(if (beside) Modifier.width(pageWidth).fillMaxHeight() else Modifier.fillMaxSize()) {
                if (panel && !immersive) RoomBar(session, back) { menu = it }
                val video = if (!panel || beside) Modifier.fillMaxWidth().weight(1f)
                    else Modifier.fillMaxWidth().height(portraitHeight.coerceAtLeast(1.dp))
                Box(video.clipToBounds().background(Color.Black)) {
                    AndroidView(factory = { VideoPlane(it).also(session::attach) }, modifier = Modifier.fillMaxSize(),
                        onReset = null, onRelease = session::detach, update = {
                            it.scale = if (portrait) session.options.portraitScale else session.options.scale
                            it.overlayMargins(session.messageSettings, pip,
                                if (portrait) top.value + 64 else 0f,
                                if (portrait) padding.calculateBottomPadding().value + 64 else 0f)
                        })
                    if (!pip) {
                        Box(Modifier.fillMaxSize()
                            .pointerInput(locked, immersive, landscape) {
                                detectTapGestures(onTap = { controls = !controls; touch() },
                                    onDoubleTap = {
                                        if (!locked) {
                                            if (session.options.doubleTapPause) {
                                                session.togglePlayback()
                                                controls = true
                                                touch()
                                            } else toggleFull()
                                        }
                                    })
                            }
                            .playerDrag(host, !locked) { gesture = it; touch() })
                        val safe = when {
                            panel -> Modifier
                            portrait -> Modifier.windowInsetsPadding(WindowInsets.safeDrawing)
                            else -> Modifier.windowInsetsPadding(WindowInsets.displayCutout)
                        }
                        Box(Modifier.matchParentSize().then(safe)) {
                            if (!portrait && sc && !controls && !locked) {
                                ActivePlayerMessage(session, Modifier.align(Alignment.BottomStart).padding(20.dp))
                            }
                            VideoStatus(session, controls, portrait, gesture) { menu = RoomMenu.INFO }
                            androidx.compose.animation.AnimatedVisibility(
                                controls || session.phase == Phase.FAILED, Modifier.matchParentSize()
                            ) {
                                if (locked) {
                                    Box(Modifier.fillMaxSize()) {
                                        FilledTonalButton(onClick = { locked = false; touch() },
                                            modifier = Modifier.align(Alignment.CenterStart).padding(16.dp)) { Text("解锁") }
                                    }
                                } else if (portrait) {
                                    PortraitControls(
                                        session = session,
                                        showSc = showSc,
                                        back = back,
                                        onLandscape = if (canRotate) ({ rotateFullscreen() }) else null,
                                        menu = { menu = it },
                                    )
                                } else {
                                    VideoControls(session, immersive, pageWidth >= 480.dp, supportsPip, enterPip, capture,
                                        toggleFull = ::toggleFull,
                                        lock = { locked = true; controls = false },
                                        touch = touch, back = back, menu = { menu = it })
                                }
                            }
                        }
                    }
                }
                if (panel && !beside) {
                    Spacer(Modifier.height(gap))
                    RoomPanel(session, Modifier.fillMaxWidth().weight(1f)) { menu = it }
                }
                if (panel && !immersive) RoomActionBar(session, actions, wide = pageWidth >= 500.dp) {
                    menu = it
                }
            }
            if (beside) {
                Spacer(Modifier.width(gap))
                RoomPanel(session, Modifier.weight(1f).fillMaxHeight()) { menu = it }
            }
        }
    }

    if (!pip) menu?.let { choice ->
        PlaybackMenu(choice, session, actions, if (supportsPip) enterPip else null, capture,
            portrait = portrait,
            rotate = if (canRotate) ::rotateFullscreen else null,
            exitRoom = close,
            go = { menu = it }, close = { menu = null; touch() })
    }
    if (!pip && session.timerAt > 0) TimerPrompt(session)
}

@Composable
private fun PlayerWindow(host: Activity, immersive: Boolean, direction: FullscreenDirection) {
    DisposableEffect(immersive, direction, host) {
        val bars = WindowCompat.getInsetsController(host.window, host.window.decorView)
        val hidden = if (direction == FullscreenDirection.PORTRAIT) WindowInsetsCompat.Type.navigationBars()
            else WindowInsetsCompat.Type.systemBars()
        if (immersive) {
            bars.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            bars.hide(hidden)
        }
        onDispose { if (immersive) bars.show(hidden) }
    }
    DisposableEffect(direction, host) {
        val original = host.requestedOrientation
        when (direction) {
            FullscreenDirection.LANDSCAPE -> host.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            FullscreenDirection.PORTRAIT -> host.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            FullscreenDirection.AUTO -> Unit
        }
        onDispose { if (direction != FullscreenDirection.AUTO) host.requestedOrientation = original }
    }
}

@Composable
internal fun ActivePlayerMessage(session: RoomSession, modifier: Modifier) {
    // SC 在视频上最多停留 15 秒，聊天页仍按平台给出的真实截止时间保留。
    var expiredThrough by remember { mutableLongStateOf(0L) }
    val now = maxOf(expiredThrough, SystemClock.uptimeMillis())
    val rows = activePaid(session.lines).filter { it.receivedAtMs + 15_000L > now }.take(2)
    val deadline = rows.minOfOrNull { it.receivedAtMs + 15_000L } ?: return
    LaunchedEffect(deadline) {
        delay((deadline - SystemClock.uptimeMillis()).coerceAtLeast(0L))
        expiredThrough = deadline
    }
    BoxWithConstraints(modifier.widthIn(max = 280.dp)) {
        PlayerPaidCards(if (maxHeight >= 300.dp) rows else rows.take(1))
    }
}

@Composable
private fun BoxScope.VideoStatus(
    session: RoomSession, controls: Boolean, portrait: Boolean, gesture: String, info: () -> Unit
) {
    if ((!portrait || controls) && session.diagnostics && session.metrics.isNotEmpty()) {
        Text(session.metrics, Modifier.align(Alignment.TopStart)
            .padding(start = 10.dp, top = if (portrait) 68.dp else if (controls) 48.dp else 10.dp)
            .background(Color.Black.copy(alpha = .68f), RoundedCornerShape(6.dp))
            .padding(horizontal = 8.dp, vertical = 4.dp),
            fontSize = 10.sp, lineHeight = 13.sp, color = Color.White)
    }
    val center = gesture.ifBlank { session.status }
    if (center.isNotBlank()) {
        Surface(Modifier.align(Alignment.Center), shape = RoundedCornerShape(12.dp),
            color = Color.Black.copy(alpha = .70f), contentColor = Color.White) {
            if (session.phase == Phase.FAILED) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    TextButton(onClick = session::togglePlayback, modifier = Modifier.weight(1f, fill = false)) {
                        Text("$center　重试", color = Color.White)
                    }
                    IconButton(onClick = info) { Icon(Icons.Default.Info, "查看故障信息") }
                }
            } else Text(center, Modifier.padding(12.dp), style = MaterialTheme.typography.bodyMedium)
        }
    } else if (session.phase == Phase.PREPARING || session.phase == Phase.BUFFERING) {
        CircularProgressIndicator(Modifier.align(Alignment.Center).size(34.dp), color = Color.White)
    }
}

@Composable
private fun VideoControls(
    session: RoomSession, immersive: Boolean, wide: Boolean, supportsPip: Boolean,
    enterPip: () -> Unit, capture: () -> Unit, toggleFull: () -> Unit, lock: () -> Unit,
    touch: () -> Unit, back: () -> Unit, menu: (RoomMenu) -> Unit
) {
    CompositionLocalProvider(LocalContentColor provides Color.White) {
        Column(Modifier.fillMaxSize().background(Brush.verticalGradient(
            0f to Color.Black.copy(alpha = .6f), .36f to Color.Transparent,
            .65f to Color.Transparent, 1f to Color.Black.copy(alpha = .8f)))) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (immersive) {
                    IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
                    val anchor = session.room?.anchor?.takeIf { it.isNotBlank() && it != session.title }
                    Text(if (anchor == null) session.title else "${session.title} · $anchor",
                        Modifier.weight(1f), style = MaterialTheme.typography.titleSmall,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (wide && session.playing) IconButton(onClick = capture) { Icon(Icons.Default.CameraAlt, "截图") }
                    IconButton(onClick = { menu(RoomMenu.FAVORITES) }) { Icon(Icons.Default.FavoriteBorder, "关注列表") }
                } else {
                    val started = session.liveStartedAt
                    if (started != null && !wide) LiveDuration(started, Modifier.weight(1f).padding(start = 12.dp))
                    else Spacer(Modifier.weight(1f))
                }
                IconButton(onClick = lock) { Icon(Icons.Default.Lock, "锁定") }
                if (supportsPip && session.playing) {
                    IconButton(onClick = enterPip) { Icon(Icons.Default.PictureInPictureAlt, "小窗播放") }
                }
                if (immersive) IconButton(onClick = { menu(RoomMenu.MORE) }) {
                    Icon(Icons.Default.MoreHoriz, "播放设置")
                }
            }
            Spacer(Modifier.weight(1f))
            Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
                IconButton(onClick = { session.togglePlayback(); touch() }) {
                    when (session.phase) {
                        Phase.PAUSED -> Icon(Icons.Default.PlayArrow, "继续")
                        Phase.FAILED -> Icon(Icons.Default.Refresh, "重试")
                        else -> Icon(Icons.Default.Pause, "暂停")
                    }
                }
                Row(Modifier.weight(1f).horizontalScroll(rememberScrollState()),
                    verticalAlignment = Alignment.CenterVertically) {
                    if (immersive) IconButton(onClick = { session.refresh(); touch() }) {
                        Icon(Icons.Default.Refresh, "刷新")
                    }
                    IconButton(onClick = { session.toggleDanmaku(); touch() }) {
                        if (session.enabled) Icon(Icons.Default.Subtitles, "关闭弹幕")
                        else Icon(Icons.Default.SubtitlesOff, "开启弹幕")
                    }
                    IconButton(onClick = { menu(RoomMenu.MESSAGES) }) { Icon(Icons.Default.Settings, "弹幕设置") }
                    if (wide || immersive) session.liveStartedAt?.let { LiveDuration(it, Modifier.padding(horizontal = 6.dp)) }
                    val entry = session.entry
                    if (entry?.ticket != null) {
                        TextButton(onClick = { menu(RoomMenu.QUALITY) }) {
                            Text(entry.qualities.getOrNull(session.quality)?.label ?: "画质", color = Color.White)
                        }
                        TextButton(onClick = { menu(RoomMenu.SOURCE) }) {
                            Text("线路 ${session.source + 1}", color = Color.White)
                        }
                    }
                }
                IconButton(onClick = toggleFull) {
                    if (immersive) Icon(Icons.Default.FullscreenExit, "退出全屏")
                    else Icon(Icons.Default.Fullscreen, "全屏")
                }
            }
        }
    }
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
                try {
                    if (audio.getStreamVolume(stream) != next) audio.setStreamVolume(stream, next, 0)
                } catch (_: SecurityException) {
                    feedback("系统限制了音量调节")
                    return@detectVerticalDragGestures
                }
            }
            feedback((if (brightness) "亮度 " else "音量 ") + "${(ratio * 100).roundToInt()}%")
        }
    }
}
