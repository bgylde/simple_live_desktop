package org.simplelive.mobile

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.material.icons.Icons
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
import coil.compose.AsyncImage
import org.simplelive.android.coverUrl

private val controlBackground = Color.Black.copy(alpha = .43f)
private val controlHeight = 40.dp

private fun Modifier.capsule() = clip(CircleShape).background(controlBackground)

@Composable
private fun PortraitAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    // 只给按钮内部着色，让 48 dp 的触控区域保持透明。
    IconButton(onClick = onClick, colors = IconButtonDefaults.iconButtonColors(
        containerColor = controlBackground, contentColor = Color.White
    )) {
        Icon(icon, label, Modifier.size(20.dp))
    }
}

@Composable
internal fun PortraitControls(
    session: RoomSession,
    showSc: Boolean,
    back: () -> Unit,
    onLandscape: (() -> Unit)? = null,
    menu: (RoomMenu) -> Unit,
) {
    val room = session.room
    val options = session.options
    val mode = options.portraitMessages
    var previous by remember(session) { mutableStateOf(PortraitMessages.CHAT) }
    val visible = mode != PortraitMessages.OFF && (mode != PortraitMessages.SCROLL || session.enabled)
    CompositionLocalProvider(LocalContentColor provides Color.White) {
        BoxWithConstraints(Modifier.fillMaxSize().padding(12.dp)) {
            val maxChatHeight = maxHeight * .25f
            Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
                verticalAlignment = Alignment.CenterVertically) {
                Row(Modifier.weight(1f).wrapContentWidth(Alignment.Start).capsule().padding(4.dp), verticalAlignment = Alignment.CenterVertically) {
                    val logo = painterResource(platforms[room?.site]?.second ?: R.drawable.logo)
                    Row(Modifier.weight(1f, false).clickable { menu(RoomMenu.PROFILE) },
                        verticalAlignment = Alignment.CenterVertically) {
                        AsyncImage(coverUrl(room?.avatar.orEmpty()), null, Modifier.size(30.dp).clip(CircleShape),
                            contentScale = ContentScale.Crop, error = logo, fallback = logo)
                        Text(room?.name ?: session.title, Modifier.padding(horizontal = 6.dp),
                            maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                    }
                    if (room != null) {
                        val followed = session.followed
                        Text(if (followed) "已关注" else "＋关注", Modifier.clip(CircleShape)
                            .background(if (followed) Color.White.copy(alpha = .16f) else MaterialTheme.colorScheme.primary)
                            .clickable { if (followed) menu(RoomMenu.UNFOLLOW) else session.toggleFollow() }
                            .padding(horizontal = 8.dp, vertical = 5.dp),
                            color = if (followed) Color.White else MaterialTheme.colorScheme.onPrimary,
                            style = MaterialTheme.typography.labelMedium)
                    }
                }
                if (room != null && room.online > 0) {
                    Text(audienceLabel(room.online), Modifier.capsule().padding(horizontal = 8.dp, vertical = 7.dp),
                        style = MaterialTheme.typography.labelMedium)
                }
                PortraitAction(Icons.Default.Close, "退出全屏", back)
            }
            Column(Modifier.align(Alignment.BottomStart).fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
                if (showSc) ActivePlayerMessage(session, Modifier.fillMaxWidth(.75f))
                if (mode == PortraitMessages.CHAT) {
                    val lines = session.lines.filter { it.superChat == null }
                    if (lines.isNotEmpty()) {
                        val appearance = options.chat.copy(gap = 2)
                        val limit = minOf(maxChatHeight, (6 * (appearance.size * 1.4f + 12)).dp)
                        Box(Modifier.fillMaxWidth(.75f).heightIn(max = limit)) {
                            ChatHistory(lines, appearance) { menu(RoomMenu.CHAT) }
                        }
                    }
                }
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(2.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Row(Modifier.weight(1f).capsule().height(controlHeight).clickable { menu(RoomMenu.CHAT) }
                        .padding(horizontal = 10.dp), verticalAlignment = Alignment.CenterVertically) {
                        Text("聊天消息", Modifier.weight(1f), maxLines = 1, overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.bodyMedium)
                        Icon(Icons.Default.KeyboardArrowUp, null, Modifier.size(18.dp))
                    }
                    PortraitAction(if (session.playing) Icons.Default.Pause else Icons.Default.PlayArrow,
                        if (session.playing) "暂停" else "继续", session::togglePlayback)
                    PortraitAction(if (visible) Icons.Default.Subtitles else Icons.Default.SubtitlesOff,
                        if (visible) "关闭消息" else "开启消息") {
                        if (visible) {
                            previous = mode
                            options.usePortraitMessages(PortraitMessages.OFF)
                        } else {
                            val restore = if (mode == PortraitMessages.OFF) previous else mode
                            if (restore == PortraitMessages.SCROLL && !session.enabled) session.toggleDanmaku()
                            options.usePortraitMessages(restore)
                        }
                    }
                    PortraitAction(Icons.Default.FavoriteBorder, "关注列表") { menu(RoomMenu.FAVORITES) }
                    if (onLandscape != null) {
                        PortraitAction(Icons.Default.Fullscreen, "横屏全屏", onLandscape)
                    }
                    session.entry?.takeIf { it.ticket != null }?.let { entry ->
                        Text(entry.qualities.getOrNull(session.quality)?.label ?: "画质",
                            Modifier.widthIn(max = 70.dp).height(controlHeight).capsule().clickable { menu(RoomMenu.QUALITY) }
                                .padding(horizontal = 8.dp).wrapContentHeight(),
                            maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.labelMedium)
                    }
                    PortraitAction(Icons.Default.MoreHoriz, "更多") { menu(RoomMenu.MORE) }
                }
            }
        }
    }
}
