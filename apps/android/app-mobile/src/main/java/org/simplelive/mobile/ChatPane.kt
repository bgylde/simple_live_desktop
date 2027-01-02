package org.simplelive.mobile

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.text.InlineTextContent
import androidx.compose.foundation.text.appendInlineContent
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.text.Placeholder
import androidx.compose.ui.text.PlaceholderVerticalAlign
import androidx.compose.ui.unit.em
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.KeyboardArrowDown
import androidx.compose.material.icons.filled.Star
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.lerp
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay
import org.simplelive.danmaku.ChatLine

@Composable
internal fun activePaid(lines: List<ChatLine>): List<ChatLine> {
    var expiredThrough by remember { mutableLongStateOf(0) }
    val now = maxOf(expiredThrough, System.currentTimeMillis() / 1000)
    val pinned = lines.filter { (it.superChat?.endTime ?: 0L) > now }.asReversed()
    val deadline = pinned.minOfOrNull { checkNotNull(it.superChat?.endTime) }
    // 普通聊天持续到达时也只按最近截止时间唤醒，不启动逐秒或逐帧的倒计时。
    LaunchedEffect(deadline) {
        if (deadline != null) {
            delay((deadline * 1000L - System.currentTimeMillis()).coerceAtLeast(0L))
            expiredThrough = deadline
        }
    }
    return pinned
}

/** 宿主按到达顺序追加有界历史。付费留言单独置顶，滚动位置只跟随普通聊天。 */
@Composable
internal fun ChatPane(lines: List<ChatLine>, pinned: List<ChatLine>, appearance: ChatAppearance) {
    val messages = lines.filter { it.superChat == null }
    Column(Modifier.fillMaxSize()) {
        if (pinned.isNotEmpty()) {
            LazyRow(
                contentPadding = PaddingValues(horizontal = 14.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                items(pinned, key = { it.sequence }) { line ->
                    PaidMessage(line, Modifier.fillParentMaxWidth(if (pinned.size == 1) 1f else .92f))
                }
            }
        }
        Box(Modifier.fillMaxWidth().weight(1f)) {
            if (messages.isEmpty()) {
                EmptyChat(Modifier.align(Alignment.Center))
            } else {
                ChatHistory(messages, appearance)
            }
        }
    }
}

@Composable
internal fun BoxScope.ChatHistory(
    messages: List<ChatLine>, appearance: ChatAppearance, openChat: (() -> Unit)? = null
) {
    val floating = openChat != null
    val list = rememberLazyListState()
    var following by remember { mutableStateOf(true) }
    // 仅在滚动开始或结束时改变跟随状态。插入和裁剪历史也会改变索引，不能视为用户操作。
    LaunchedEffect(list) {
        snapshotFlow { list.isScrollInProgress }.collect { scrolling ->
            following = !scrolling && !list.canScrollBackward
        }
    }
    LaunchedEffect(messages.last().sequence, following) {
        if (following && !list.isScrollInProgress) list.requestScrollToItem(0)
    }
    LazyColumn(
        state = list,
        reverseLayout = true,
        modifier = if (!floating) Modifier.fillMaxSize() else Modifier.fillMaxWidth()
            .graphicsLayer { compositingStrategy = CompositingStrategy.Offscreen }
            .drawWithContent {
                drawContent()
                if (list.canScrollForward) drawRect(Brush.verticalGradient(
                    0f to Color.Transparent, .14f to Color.Black), blendMode = BlendMode.DstIn)
            }.clickable(onClick = checkNotNull(openChat)),
        contentPadding = if (floating) PaddingValues(0.dp) else PaddingValues(horizontal = 16.dp, vertical = 8.dp),
    ) {
        items(messages.asReversed(), key = { it.sequence }) { line ->
            val bubble = if (floating) Modifier.background(Color.Black.copy(alpha = .43f), RoundedCornerShape(15.dp))
                .padding(horizontal = 10.dp, vertical = 4.dp)
            else if (appearance.bubbles) Modifier.background(
                MaterialTheme.colorScheme.surfaceContainerHigh,
                RoundedCornerShape(0.dp, 12.dp, 12.dp, 12.dp)
            ).padding(horizontal = 12.dp, vertical = 4.dp) else Modifier.fillMaxWidth()
            val icons = remember(line) {
                line.emotes.mapIndexed { index, emote ->
                    val image = emote.bitmap.asImageBitmap()
                    val width = 1.22f * image.width / image.height
                    index.toString() to InlineTextContent(Placeholder(width.em, 1.22.em, PlaceholderVerticalAlign.TextCenter)) {
                        Image(image, null, Modifier.fillMaxSize())
                    }
                }.toMap()
            }
            Text(
                inlineContent = icons,
                text = buildAnnotatedString {
                    val nameColor = if (floating) Color(0xFFD6D6D6)
                        else MaterialTheme.colorScheme.onSurfaceVariant
                    withStyle(SpanStyle(color = nameColor)) {
                        append(line.user.ifBlank { "访客" })
                        append("：")
                    }
                    var cursor = 0
                    line.emotes.forEachIndexed { index, emote ->
                        append(line.text, cursor, emote.start)
                        appendInlineContent(index.toString(), line.text.substring(emote.start, emote.end))
                        cursor = emote.end
                    }
                    append(line.text, cursor, line.text.length)
                },
                modifier = Modifier.padding(vertical = appearance.gap.dp).then(bubble),
                color = if (floating) Color.White else MaterialTheme.colorScheme.onSurface,
                fontSize = appearance.size.sp,
                lineHeight = (appearance.size * 1.4f).sp,
            )
        }
    }
    if (!following && !list.isScrollInProgress && list.canScrollBackward) {
        Button(
            onClick = {
                following = true
                list.requestScrollToItem(0)
            },
            modifier = Modifier.align(Alignment.BottomEnd).padding(end = 12.dp, bottom = 8.dp),
            contentPadding = PaddingValues(horizontal = 14.dp),
        ) {
            Icon(Icons.Default.KeyboardArrowDown, contentDescription = null)
            Spacer(Modifier.width(4.dp))
            Text("回到最新")
        }
    }
}

@Composable
internal fun PaidMessage(line: ChatLine, modifier: Modifier) {
    var expanded by remember { mutableStateOf(false) }
    PaidCard(line, modifier) { expanded = true }
    if (expanded) PaidDialog(line) { expanded = false }
}

/** 视频上只有一两张卡片，按位置复用文字布局。详情跟随选中的留言，不能随新消息换人。 */
@Composable
internal fun PlayerPaidCards(visible: List<ChatLine>) {
    var expanded by remember { mutableStateOf<Long?>(null) }
    Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
        visible.forEach { line ->
            PaidCard(line, Modifier.fillMaxWidth()) { expanded = line.sequence }
        }
    }
    if (expanded != null) {
        val selected = visible.firstOrNull { it.sequence == expanded }
        if (selected == null) SideEffect { expanded = null }
        else PaidDialog(selected) { expanded = null }
    }
}

@Composable
private fun PaidCard(line: ChatLine, modifier: Modifier, onClick: () -> Unit) {
    val paid = checkNotNull(line.superChat)
    val chatAccent = MaterialTheme.colorScheme.primary
    val chatBackground = MaterialTheme.colorScheme.surface
    val chatText = MaterialTheme.colorScheme.onSurface
    val gradient = remember(chatBackground, line.color, paid.bottomColor) {
        Brush.horizontalGradient(listOf(
            lerp(chatBackground, Color(line.color), .32f),
            lerp(chatBackground, Color(paid.bottomColor), .2f),
        ))
    }
    Column(
        modifier.clip(RoundedCornerShape(14.dp)).background(gradient)
            .clickable(onClickLabel = "查看完整留言", onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Icon(Icons.Default.Star, contentDescription = "置顶留言", tint = chatAccent,
                modifier = Modifier.size(16.dp))
            Spacer(Modifier.width(6.dp))
            Text(line.user.ifBlank { "访客" }, color = chatText, fontSize = 14.sp,
                fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f))
            Spacer(Modifier.width(8.dp))
            paid.priceLabel?.let { Text(it, color = chatAccent, fontSize = 15.sp, fontWeight = FontWeight.Bold) }
        }
        Spacer(Modifier.height(4.dp))
        Text(line.text, color = chatText, fontSize = 15.sp, lineHeight = 21.sp,
            maxLines = 2, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun PaidDialog(line: ChatLine, dismiss: () -> Unit) {
    val chatAccent = MaterialTheme.colorScheme.primary
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text(listOfNotNull(line.user, line.superChat?.priceLabel).joinToString("　"), color = chatAccent, maxLines = 2,
            overflow = TextOverflow.Ellipsis) },
        text = { Text(line.text, color = MaterialTheme.colorScheme.onSurface,
            modifier = Modifier.verticalScroll(rememberScrollState())) },
        confirmButton = {
            TextButton(onClick = dismiss) { Text("关闭", color = chatAccent) }
        },
    )
}

@Composable
private fun EmptyChat(modifier: Modifier) {
    val chatAccent = MaterialTheme.colorScheme.primary
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally) {
        Canvas(Modifier.size(38.dp)) {
            val d = size.minDimension
            val bubble = Path().apply {
                moveTo(.5f * d, .1f * d)
                cubicTo(.03f * d, .1f * d, -.08f * d, .58f * d, .22f * d, .74f * d)
                lineTo(.17f * d, .91f * d)
                lineTo(.42f * d, .81f * d)
                cubicTo(1.05f * d, .9f * d, 1.14f * d, .1f * d, .5f * d, .1f * d)
                close()
            }
            drawPath(bubble, chatAccent.copy(alpha = .8f), style = Stroke(1.8.dp.toPx(), join = StrokeJoin.Round))
            repeat(3) { drawCircle(chatAccent, d * .045f, Offset(d * (.33f + it * .17f), .46f * d)) }
        }
        Spacer(Modifier.height(10.dp))
        Text("等待聊天消息", color = MaterialTheme.colorScheme.onSurfaceVariant, fontSize = 14.sp)
    }
}
