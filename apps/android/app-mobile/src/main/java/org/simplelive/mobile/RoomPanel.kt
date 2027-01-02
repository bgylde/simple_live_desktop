package org.simplelive.mobile

import android.os.SystemClock
import androidx.compose.foundation.Image
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import coil.compose.AsyncImage
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import org.simplelive.android.coverUrl
import org.simplelive.danmaku.ChatLine
import java.util.Locale

@Composable
internal fun RoomBar(session: RoomSession, back: () -> Unit, menu: (RoomMenu) -> Unit) {
    Row(Modifier.fillMaxWidth().height(52.dp), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
        Text(session.title, Modifier.weight(1f).clickable { menu(RoomMenu.PROFILE) },
            style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        if (session.listening) Icon(Icons.Default.Headphones, "后台听直播已开启", tint = MaterialTheme.colorScheme.primary)
        if (session.timerAt > 0) {
            TextButton(onClick = { menu(RoomMenu.TIMER) }) {
                TimeLeft(session.timerAt)
            }
        }
        IconButton(onClick = { menu(RoomMenu.MORE) }) { Icon(Icons.Default.MoreHoriz, "更多") }
    }
}

@Composable
internal fun TimeLeft(deadline: Long) {
    var minutes by remember(deadline) {
        mutableLongStateOf(((deadline - SystemClock.elapsedRealtime() + 59_999) / 60_000).coerceAtLeast(1L))
    }
    LaunchedEffect(deadline) {
        while (true) {
            val remaining = deadline - SystemClock.elapsedRealtime()
            if (remaining <= 0) break
            minutes = (remaining + 59_999) / 60_000
            delay((remaining - 1) % 60_000 + 1)
        }
    }
    Text("$minutes 分钟")
}

/** 不延长既定截止时间。后台或无人确认时仍由 RoomSession 按原计划释放播放器。 */
@Composable
internal fun TimerPrompt(session: RoomSession) {
    val deadline = session.timerAt
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    var remaining by remember(deadline) { mutableIntStateOf(0) }
    var dismissed by remember(deadline) { mutableStateOf(false) }
    LaunchedEffect(deadline, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            delay((deadline - SystemClock.elapsedRealtime() - 10_000).coerceAtLeast(0))
            while (true) {
                val left = deadline - SystemClock.elapsedRealtime()
                if (left <= 0) break
                remaining = ((left + 999) / 1000).toInt()
                delay((left - 1) % 1000 + 1)
            }
        }
    }
    if (!dismissed && remaining > 0) AlertDialog(
        onDismissRequest = { dismissed = true },
        title = { Text("定时关闭") },
        text = { Text("将在 $remaining 秒后关闭直播间，是否延长观看时间？") },
        dismissButton = { TextButton(onClick = { session.app.exit(session) }) { Text("立即关闭") } },
        confirmButton = {
            TextButton(onClick = {
                session.scheduleStop((deadline - SystemClock.elapsedRealtime()).coerceAtLeast(0) + 600_000L)
            }) { Text("延长 10 分钟") }
        },
    )
}

@Composable
internal fun RoomActionBar(session: RoomSession, actions: RoomActions, wide: Boolean, menu: (RoomMenu) -> Unit) {
    @Composable fun RowScope.action(icon: ImageVector, label: String, click: () -> Unit) {
        TextButton(onClick = click, modifier = Modifier.weight(1f), contentPadding = PaddingValues(4.dp)) {
            Icon(icon, null, Modifier.size(19.dp))
            Spacer(Modifier.width(5.dp))
            Text(label, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
    HorizontalDivider()
    Row(Modifier.fillMaxWidth()) {
        if (session.room != null) {
            if (session.followed) action(Icons.Default.Favorite, "取消关注") { menu(RoomMenu.UNFOLLOW) }
            else action(Icons.Default.FavoriteBorder, "关注", session::toggleFollow)
        }
        action(Icons.Default.Refresh, "刷新", session::refresh)
        if (actions.link != null) {
            action(Icons.Default.Share, "分享", actions::share)
            if (wide) action(Icons.Default.ContentCopy, "复制链接", actions::copyLink)
        }
        if (wide && session.entry?.ticket != null) {
            action(Icons.Default.Link, "播放直链") { menu(RoomMenu.COPY_STREAM) }
        }
    }
}

/** 只在开播时间实际可见时更新，控件隐藏后停止唤醒。 */
@Composable
internal fun LiveDuration(start: Long, modifier: Modifier = Modifier) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val elapsed by produceState(System.currentTimeMillis() / 1000 - start, start, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) {
            while (true) {
                val now = System.currentTimeMillis()
                value = now / 1000 - start
                delay(1000 - now % 1000)
            }
        }
    }
    if (elapsed >= 0) {
        Text(String.format(Locale.ROOT, "已开播 %02d:%02d:%02d", elapsed / 3600, elapsed / 60 % 60, elapsed % 60),
            modifier, style = MaterialTheme.typography.labelMedium, maxLines = 1)
    }
}

@Composable
internal fun HostProfile(session: RoomSession, onClick: (() -> Unit)? = null) {
    val room = session.room
    val site = platforms[room?.site]
    val logo = painterResource(site?.second ?: R.drawable.logo)
    val action = if (onClick == null) Modifier else Modifier.clickable(onClickLabel = "直播间资料", onClick = onClick)
    Row(Modifier.fillMaxWidth().then(action).padding(horizontal = 12.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically) {
        AsyncImage(coverUrl(room?.avatar.orEmpty()), null, Modifier.size(48.dp).clip(CircleShape),
            contentScale = ContentScale.Crop, error = logo, fallback = logo)
        Spacer(Modifier.width(12.dp))
        Column(Modifier.weight(1f)) {
            Text(room?.name ?: "Simple Live", style = MaterialTheme.typography.titleSmall,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Spacer(Modifier.height(4.dp))
            Row(verticalAlignment = Alignment.CenterVertically) {
                Image(logo, null, Modifier.size(16.dp))
                Spacer(Modifier.width(6.dp))
                Text(site?.first ?: "本地播放", color = MaterialTheme.colorScheme.onSurfaceVariant,
                    style = MaterialTheme.typography.bodySmall)
            }
        }
        if (room != null && room.online > 0) {
            Icon(Icons.Default.LocalFireDepartment, "人气", tint = Color(0xFFED8625), modifier = Modifier.size(20.dp))
            Spacer(Modifier.width(4.dp))
            Text(audienceLabel(room.online), style = MaterialTheme.typography.bodyMedium)
        }
    }
}

private enum class PanelTab(val label: String) { CHAT("聊天"), SC("SC"), FAVORITES("关注"), SETTINGS("设置") }

@Composable
internal fun RoomPanel(session: RoomSession, modifier: Modifier, menu: (RoomMenu) -> Unit) {
    val tabs = remember(session.room?.site) {
        PanelTab.entries.filter { it != PanelTab.SC || session.supportsPinned }
    }
    val pager = rememberPagerState { tabs.size }
    val scope = rememberCoroutineScope()
    Column(modifier) {
        HorizontalDivider()
        HostProfile(session) { menu(RoomMenu.PROFILE) }
        val paid = activePaid(session.lines)
        val history = session.lines.asReversed().filter { it.superChat?.let { sc -> sc.endTime == null } == true }
        TabRow(selectedTabIndex = pager.currentPage) {
            tabs.forEachIndexed { index, tab ->
                Tab(selected = index == pager.currentPage, onClick = { scope.launch { pager.animateScrollToPage(index) } },
                    modifier = Modifier.height(44.dp)) {
                    val label = if (tab == PanelTab.SC && paid.isNotEmpty()) "SC(${paid.size})" else tab.label
                    Text(label, style = MaterialTheme.typography.labelLarge, maxLines = 1)
                }
            }
        }
        HorizontalPager(state = pager, modifier = Modifier.fillMaxWidth().weight(1f)) { index ->
            when (tabs[index]) {
                PanelTab.CHAT -> Column(Modifier.fillMaxSize()) {
                    session.chatStatus?.let {
                        Text(it, Modifier.padding(12.dp), color = MaterialTheme.colorScheme.secondary,
                            style = MaterialTheme.typography.bodySmall)
                    }
                    if (session.messageSettings.messages || session.messageSettings.superChats) {
                        ChatPane(session.lines, paid, session.options.chat)
                    } else EmptyPanel("已关闭聊天与置顶留言")
                }
                PanelTab.SC -> PaidList(paid + history)
                PanelTab.FAVORITES -> FavoriteSwitcher(session.app, session.room, session::switchRoom, Modifier.fillMaxSize())
                PanelTab.SETTINGS -> InRoomSettings(session, menu)
            }
        }
    }
}

@Composable
private fun EmptyPanel(label: String) {
    Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
        Text(label, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

@Composable
private fun PaidList(paid: List<ChatLine>) {
    if (paid.isEmpty()) EmptyPanel("暂无置顶留言")
    else LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        items(paid, key = { it.sequence }) { PaidMessage(it, Modifier.fillMaxWidth()) }
    }
}

@Composable
private fun InRoomSettings(session: RoomSession, menu: (RoomMenu) -> Unit) {
    Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 12.dp)
        .padding(bottom = 12.dp)) {
        if (session.timerAt > 0) {
            Row(Modifier.padding(top = 12.dp, start = 12.dp)) {
                TimeLeft(session.timerAt)
                Text("后自动关闭")
            }
        }
        OptionGroup("聊天区") { session.options.ChatControls() }
        OptionGroup("直播间") {
            OptionRow("关键词屏蔽") { menu(RoomMenu.KEYWORDS) }
            OptionRow("弹幕设置") { menu(RoomMenu.MESSAGES) }
            OptionRow("定时关闭", if (session.timerAt > 0) "已开启" else "未开启") { menu(RoomMenu.TIMER) }
            OptionRow("画面尺寸", session.options.scale.label) { menu(RoomMenu.SCALE) }
            OptionRow("后台听直播", if (session.listening) "已开启" else "未开启") {
                session.enableListening(!session.listening)
            }
        }
    }
}
