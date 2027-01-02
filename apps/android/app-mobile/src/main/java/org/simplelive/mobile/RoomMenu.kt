package org.simplelive.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.OpenInNew
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import org.simplelive.player.Phase

internal enum class RoomMenu(val title: String) {
    MORE("更多"), QUALITY("切换清晰度"), SOURCE("切换线路"), SCALE("画面尺寸"),
    TIMER("定时关闭"), CUSTOM_TIMER("自定义时间"), MESSAGES("弹幕设置"), KEYWORDS("关键词屏蔽"),
    PROFILE("直播间资料"), FAVORITES("关注列表"), COPY_STREAM("复制播放直链"),
    INFO("播放信息"), UNFOLLOW("取消关注"), CHAT("聊天消息"), PORTRAIT_MESSAGES("竖屏全屏消息样式")
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun PlaybackMenu(
    type: RoomMenu, session: RoomSession, actions: RoomActions, pip: (() -> Unit)?, capture: () -> Unit,
    portrait: Boolean, rotate: (() -> Unit)?, exitRoom: () -> Unit, go: (RoomMenu) -> Unit, close: () -> Unit
) {
    when (type) {
        RoomMenu.MESSAGES -> {
            MessageDialog(session.messageSettings, close) { session.configureMessages(it); close() }
            return
        }
        RoomMenu.KEYWORDS -> {
            KeywordDialog(session.app, close)
            return
        }
        RoomMenu.CUSTOM_TIMER -> {
            DurationDialog(session.lastTimerMinutes, close) { session.setTimer(it); close() }
            return
        }
        RoomMenu.UNFOLLOW -> {
            val room = remember { session.room }
            AlertDialog(onDismissRequest = close,
                title = { Text("取消关注") },
                text = { Text("确定取消关注「${room?.name.orEmpty()}」吗？") },
                dismissButton = { TextButton(onClick = close) { Text("返回") } },
                confirmButton = {
                    TextButton(onClick = {
                        if (session.followed && session.room?.key == room?.key) session.toggleFollow()
                        close()
                    }) { Text("取消关注") }
                })
            return
        }
        else -> Unit
    }
    val content: @Composable () -> Unit = {
        Column {
            Row(Modifier.fillMaxWidth().padding(start = 20.dp, end = 8.dp), verticalAlignment = Alignment.CenterVertically) {
                Text(type.title, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                IconButton(onClick = close) { Icon(Icons.Default.Close, "关闭") }
            }
            if (type == RoomMenu.CHAT) {
                Box(Modifier.fillMaxWidth().fillMaxHeight(.62f)) {
                    ChatPane(session.lines, activePaid(session.lines), session.options.chat)
                }
            } else if (type == RoomMenu.FAVORITES) {
                FavoriteSwitcher(session.app, session.room, {
                    close()
                    session.switchRoom(it)
                }, Modifier.fillMaxWidth().heightIn(max = 480.dp))
            } else key(type) {
                Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(bottom = 8.dp)) {
                    MenuChoices(type, session, actions, pip, capture, portrait, rotate, exitRoom, go, close)
                }
            }
        }
    }
    val fold = LocalFold.current
    if (fold == null) {
        ModalBottomSheet(onDismissRequest = close,
            sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true)) { content() }
    } else {
        BackHandler(onBack = close)
        Box(Modifier.fillMaxSize()) {
            Box(Modifier.matchParentSize().background(Color.Black.copy(alpha = .45f)).clickable(onClick = close))
            val pane = if (fold.vertical) Modifier.absolutePadding(left = fold.end) else Modifier.padding(top = fold.end)
            Surface(Modifier.fillMaxSize().then(pane).windowInsetsPadding(WindowInsets.safeDrawing)) { content() }
        }
    }
}

@Composable
private fun MenuChoices(
    type: RoomMenu, session: RoomSession, actions: RoomActions, pip: (() -> Unit)?, capture: () -> Unit,
    portrait: Boolean, rotate: (() -> Unit)?, exitRoom: () -> Unit, go: (RoomMenu) -> Unit, close: () -> Unit
) {
    @Composable fun option(label: String, icon: ImageVector? = null, selected: Boolean = false, click: () -> Unit) {
        Row(Modifier.fillMaxWidth().clickable(onClick = click).heightIn(min = 48.dp)
            .padding(horizontal = 20.dp, vertical = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            if (icon != null) {
                Icon(icon, null, Modifier.size(21.dp), tint = MaterialTheme.colorScheme.onSurfaceVariant)
                Spacer(Modifier.width(14.dp))
            }
            Text(label, Modifier.weight(1f), color = if (selected) MaterialTheme.colorScheme.primary else LocalContentColor.current)
            if (selected) Icon(Icons.Default.Check, "已选", tint = MaterialTheme.colorScheme.primary)
        }
    }
    val entry = session.entry
    when (type) {
        RoomMenu.MORE -> {
            if (rotate != null) option(if (portrait) "切换到横屏" else "切换到竖屏", Icons.Default.ScreenRotation) {
                close()
                rotate()
            }
            if (portrait) {
                option("竖屏全屏消息样式", Icons.Default.Subtitles) { go(RoomMenu.PORTRAIT_MESSAGES) }
            }
            option("刷新", Icons.Default.Refresh) { close(); session.refresh() }
            if (entry?.ticket != null) {
                option("切换清晰度", Icons.Default.HighQuality) { go(RoomMenu.QUALITY) }
                option("切换线路", Icons.Default.SwapHoriz) { go(RoomMenu.SOURCE) }
            }
            option("画面尺寸", Icons.Default.AspectRatio) { go(RoomMenu.SCALE) }
            if (session.phase == Phase.PLAYING) {
                option(if (android.os.Build.VERSION.SDK_INT >= 29) "截图并保存到相册" else "截图",
                    Icons.Default.CameraAlt) { close(); capture() }
                if (pip != null) option("小窗播放", Icons.Default.PictureInPictureAlt) { close(); pip() }
            }
            option(if (session.listening) "关闭后台听直播" else "开启后台听直播", Icons.Default.Headphones) {
                session.enableListening(!session.listening)
                close()
            }
            Text("后台只解码音频，直播流仍可能包含视频流量。",
                modifier = Modifier.padding(start = 55.dp, end = 16.dp, bottom = 8.dp),
                style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            option("定时关闭", Icons.Default.Timer) { go(RoomMenu.TIMER) }
            option("弹幕设置", Icons.Default.Subtitles) { go(RoomMenu.MESSAGES) }
            option("关键词屏蔽", Icons.Default.Block) { go(RoomMenu.KEYWORDS) }
            HorizontalDivider()
            if (session.room != null) {
                option("直播间资料", Icons.Default.Info) { go(RoomMenu.PROFILE) }
                option(if (session.followed) "取消关注" else "关注主播", Icons.Default.Favorite) {
                    if (session.followed) go(RoomMenu.UNFOLLOW)
                    else {
                        session.toggleFollow()
                        close()
                    }
                }
            }
            option("关注列表", Icons.Default.FavoriteBorder) { go(RoomMenu.FAVORITES) }
            if (actions.link != null) {
                option("分享直播间", Icons.Default.Share) { close(); actions.share() }
                option("复制链接", Icons.Default.ContentCopy) { close(); actions.copyLink() }
                option("在原站应用中打开", Icons.AutoMirrored.Filled.OpenInNew) { close(); actions.open() }
            }
            if (entry?.ticket != null) {
                option("复制播放直链", Icons.Default.Link) { go(RoomMenu.COPY_STREAM) }
            }
            option("播放信息", Icons.Default.Speed) { go(RoomMenu.INFO) }
            HorizontalDivider()
            option("退出直播间", Icons.Default.Close) {
                close()
                exitRoom()
            }
        }
        RoomMenu.INFO -> {
            Text(playbackSummary(session), Modifier.padding(20.dp), style = MaterialTheme.typography.bodyMedium)
            option("复制播放信息", Icons.Default.ContentCopy) { actions.copyInfo() }
            option(if (session.diagnostics) "隐藏诊断浮层" else "显示诊断浮层", Icons.Default.Speed) {
                session.showDiagnostics()
                close()
            }
        }
        RoomMenu.COPY_STREAM -> {
            Text("直链包含有时效的播放参数，仅供本人使用，请勿公开转发。", Modifier.padding(20.dp))
            if (entry?.ticket != null) {
                option("复制当前线路", Icons.Default.ContentCopy) {
                    if (session.entry === entry) copyStream(session.app, entry, session.source)
                    close()
                }
            }
        }
        RoomMenu.PROFILE -> {
            HostProfile(session)
            Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                session.room?.let { Text("房间号  ${it.id}", style = MaterialTheme.typography.labelLarge) }
                session.liveStartedAt?.let { LiveDuration(it) }
                Text(session.title, style = MaterialTheme.typography.titleMedium)
                val intro by produceState("", entry) {
                    value = withContext(Dispatchers.Default) {
                        runCatching { entry?.ticket?.introduction().orEmpty() }.getOrDefault("")
                    }
                }
                if (intro.isNotBlank()) Text(intro, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (actions.link != null) {
                option("复制链接", Icons.Default.ContentCopy) { close(); actions.copyLink() }
                option("在原站应用中打开", Icons.AutoMirrored.Filled.OpenInNew) { close(); actions.open() }
            }
        }
        RoomMenu.QUALITY -> entry?.qualities?.forEachIndexed { i, item ->
            val active = i == session.quality
            val text = if (active && session.playback.recovery.qualityFallbacks > 0)
                "${item.label}（自动降档）" else item.label
            option(text, selected = active) { session.selectQuality(entry, i); close() }
        }
        RoomMenu.SOURCE -> entry?.sources?.forEachIndexed { i, item ->
            val active = i == session.source
            val text = if (active && session.automaticSource) "${item.label}（自动换线）" else item.label
            option(text, selected = active) { session.selectSource(entry, i); close() }
        }
        RoomMenu.PORTRAIT_MESSAGES -> PortraitMessages.entries.forEach {
            option(it.label, selected = it == session.options.portraitMessages) {
                session.options.usePortraitMessages(it)
                if (it == PortraitMessages.SCROLL && !session.enabled) session.toggleDanmaku()
                close()
            }
        }
        RoomMenu.SCALE -> (if (portrait) portraitScales else VideoScale.entries).forEach {
            val selected = if (portrait) session.options.portraitScale else session.options.scale
            option(it.label, selected = it == selected) {
                if (portrait) session.options.usePortraitScale(it) else session.scale(it)
                close()
            }
        }
        RoomMenu.TIMER -> {
            if (session.timerAt > 0) {
                Row(Modifier.padding(horizontal = 20.dp, vertical = 8.dp)) {
                    Text("约剩 ")
                    TimeLeft(session.timerAt)
                }
                option("取消定时") { session.setTimer(0); close() }
            }
            listOf(15, 30, 45, 60, 90, 120).forEach { n ->
                option("$n 分钟") { session.setTimer(n); close() }
            }
            option("自定义时间") { go(RoomMenu.CUSTOM_TIMER) }
        }
        else -> Unit
    }
}
