package org.simplelive.mobile

import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.LifecycleStartEffect
import coil.compose.AsyncImage
import org.simplelive.android.coverUrl
import org.simplelive.android.publicMessage
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.CardCover
import uniffi.simple_live_ffi.CategoryInfo
import uniffi.simple_live_ffi.RoomInfo

/** 保留卡片在可见区中的相对位置，数据重排时优先按站点和房间号查找。 */
internal data class HomeAnchor(
    val key: String, val index: Int, val first: Int, val offset: Int, val focused: Boolean,
) {
    fun restore(keys: List<String>): HomeAnchor? {
        if (keys.isEmpty()) return null
        val next = keys.indexOf(key).takeIf { it >= 0 } ?: index.coerceIn(keys.indices)
        return copy(key = keys[next], index = next, first = (first + next - index).coerceIn(0, next))
    }
}

internal fun audienceLabel(value: Long): String {
    val divisor = when {
        value >= 100_000_000L -> 100_000_000L
        value >= 10_000L -> 10_000L
        else -> return if (value > 0) value.toString() else ""
    }
    val tenth = value % divisor / (divisor / 10)
    val fraction = if (tenth == 0L) "" else ".$tenth"
    return "${value / divisor}$fraction" + if (divisor == 10_000L) "万" else "亿"
}

/** 一个站点的一个查询持有独立的分页和滚动状态，页面销毁时不保留网络任务。 */
internal class DirectoryFeed(
    val site: String, val categories: Boolean = false, val category: CategoryInfo? = null,
    private val query: String = "", val anchors: Boolean = false,
) {
    val grid = LazyGridState()
    private val requests = RequestSlot()
    private var page = 0
    private var failedAppend = false
    private var anchor: HomeAnchor? = null
    var focusKey by mutableStateOf<String?>(null)
    val expanded = mutableStateMapOf<String, Boolean>()
    private val covers = mutableStateMapOf<String, CardCover>()
    fun cover(room: RoomInfo) = covers[room.id]

    var rooms by mutableStateOf<List<RoomInfo>>(emptyList())
        private set
    var groups by mutableStateOf<Map<String, List<CategoryInfo>>>(emptyMap())
        private set
    var active by mutableStateOf(false)
        private set
    var refreshing by mutableStateOf(false)
        private set
    var loading by mutableStateOf(false)
        private set
    var more by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    var menu by mutableStateOf<RoomInfo?>(null)
    val unsupported get() = anchors && site == "douyin"

    fun enter() {
        active = true
        if (page == 0 && error == null && !unsupported) load()
        anchor?.restore(rooms.map { it.key })?.let {
            grid.requestScrollToItem(it.first, it.offset)
            if (it.focused) focusKey = it.key
        }
        anchor = null
    }

    fun leave() {
        requests.cancel()
        active = false
        loading = false
        refreshing = false
        menu = null
    }

    fun open(app: MobileApp, room: RoomInfo, focused: Boolean = false) {
        if (!active || app.session != null) return
        anchor = HomeAnchor(room.key, rooms.indexOfFirst { it.key == room.key },
            grid.firstVisibleItemIndex, grid.firstVisibleItemScrollOffset, focused)
        leave()
        app.open(room)
    }

    fun reselect() {
        if (grid.canScrollBackward) grid.requestScrollToItem(0) else load()
    }

    fun retry() = load(append = failedAppend)

    fun load(append: Boolean = false) {
        if (!active || unsupported || (append && (!more || loading))) return
        val next = if (append) page + 1 else 1
        refreshing = !append && page > 0
        loading = true
        error = null
        fun finish(message: String? = null) {
            loading = false
            refreshing = false
            error = message
        }
        fun failed(cause: Throwable) {
            failedAppend = append
            finish(cause.publicMessage())
        }
        if (categories) {
            requests.run({ it.categories(site) }, ::failed) { rows ->
                groups = rows.distinctBy { it.parentId to it.id }.groupBy { it.parentName.ifBlank { "全部分类" } }
                expanded.keys.retainAll(groups.keys)
                page = 1
                grid.requestScrollToItem(0)
                finish()
            }
        } else {
            requests.run({ request ->
                val result = when {
                    category != null -> request.categoryRooms(site, category, next)
                    anchors -> request.searchAnchors(site, query, next)
                    query.isNotBlank() -> request.search(site, query, next)
                    else -> request.recommend(site, next)
                }
                result to if (site == "douyin") request.takeCardCovers() else emptyMap()
            }, ::failed, discard = { (_, images) -> images.values.forEach { it.close() } }) { (result, images) ->
                if (!append) {
                    covers.values.forEach { it.close() }
                    covers.clear()
                }
                images.forEach { (id, image) -> covers.put(id, image)?.close() }
                val previous = if (append) rooms else emptyList()
                val merged = (previous + result.rooms).distinctBy { it.key }
                rooms = merged
                more = result.hasMore && previous.size < merged.size
                page = next
                if (!append) grid.requestScrollToItem(0)
                finish()
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun DirectoryContent(
    app: MobileApp, feed: DirectoryFeed, selected: Boolean, category: (String, CategoryInfo) -> Unit,
) {
    if (selected) LifecycleStartEffect(feed) {
        feed.enter()
        onStopOrDispose { feed.leave() }
    }
    val empty = feed.rooms.isEmpty() && feed.groups.isEmpty()
    PullToRefreshBox(feed.refreshing, { feed.load() }, Modifier.fillMaxSize()) {
        if (empty) {
            Column(Modifier.align(Alignment.Center).verticalScroll(rememberScrollState()).padding(20.dp),
                horizontalAlignment = Alignment.CenterHorizontally) {
                if (feed.loading) CircularProgressIndicator(Modifier.size(32.dp))
                else {
                    Icon(Icons.Outlined.LiveTv, null, Modifier.size(44.dp), tint = MaterialTheme.colorScheme.primary)
                    Spacer(Modifier.height(12.dp))
                    Text(feed.error ?: when {
                        feed.unsupported -> "抖音暂不支持搜索主播，请切换到房间搜索"
                        feed.categories -> "暂无分类"
                        feed.anchors -> "没有找到相关主播"
                        else -> "暂无相关直播间"
                    })
                    if (!feed.unsupported) TextButton(onClick = { feed.load() }) { Text("重新加载") }
                }
            }
        } else {
            BoxWithConstraints(Modifier.fillMaxSize()) {
                val count = when {
                    feed.categories -> (maxWidth / 80.dp).toInt().coerceAtLeast(1)
                    feed.anchors -> (maxWidth / 500.dp).toInt().coerceAtLeast(1)
                    maxWidth < 280.dp -> 1
                    else -> (maxWidth / 200.dp).toInt().coerceAtLeast(2)
                }
                LazyVerticalGrid(
                    GridCells.Fixed(count), Modifier.fillMaxSize(), state = feed.grid,
                    contentPadding = PaddingValues(12.dp),
                    verticalArrangement = Arrangement.spacedBy(if (feed.anchors) 4.dp else 12.dp),
                    horizontalArrangement = Arrangement.spacedBy(if (feed.categories) 8.dp else 12.dp),
                ) {
                    if (feed.categories) {
                        categoryGroups(feed, category)
                    } else {
                        items(feed.rooms, key = { it.key }) { room -> RoomCard(app, feed, room) }
                        if (feed.more) item(key = "more", span = { GridItemSpan(maxLineSpan) }) {
                            LaunchedEffect(feed.rooms.size, feed.active, feed.error) {
                                if (feed.active && feed.error == null) feed.load(append = true)
                            }
                            Box(Modifier.fillMaxWidth().height(52.dp), contentAlignment = Alignment.Center) {
                                if (feed.loading) CircularProgressIndicator(Modifier.size(22.dp), strokeWidth = 2.dp)
                                else TextButton(onClick = { feed.load(append = true) }) { Text("加载更多") }
                            }
                        }
                    }
                }
            }
            feed.error?.let {
                Snackbar(Modifier.align(Alignment.BottomCenter).padding(12.dp), action = {
                    TextButton(onClick = feed::retry) { Text("重试") }
                }) { Text(it) }
            }
        }
    }
    feed.menu?.let { DirectoryActions(app, feed, it) }
}

@OptIn(ExperimentalFoundationApi::class)
private fun LazyGridScope.categoryGroups(feed: DirectoryFeed, open: (String, CategoryInfo) -> Unit) {
    feed.groups.forEach { (parent, all) ->
        val expanded = feed.expanded[parent] == true
        val collapsed = all.size > 16 && !expanded
        stickyHeader(key = "parent/$parent") {
            Row(Modifier.fillMaxWidth().background(MaterialTheme.colorScheme.surface).heightIn(min = 40.dp),
                verticalAlignment = Alignment.CenterVertically) {
                Text(parent, Modifier.weight(1f).padding(horizontal = 4.dp),
                    style = MaterialTheme.typography.titleMedium, fontWeight = androidx.compose.ui.text.font.FontWeight.Bold)
                if (all.size > 16) TextButton(onClick = { feed.expanded[parent] = !expanded }) {
                    Text(if (expanded) "收起" else "全部 ${all.size} 项")
                }
            }
        }
        items(if (collapsed) all.take(15) else all, key = { "category/${it.parentId}/${it.id}" }) { item ->
            Surface(onClick = { open(feed.site, item) }, shape = RoundedCornerShape(10.dp),
                color = MaterialTheme.colorScheme.surfaceContainerLow) {
                Column(Modifier.padding(6.dp), horizontalAlignment = Alignment.CenterHorizontally) {
                    val iconUrl = remember(item.icon) { coverUrl(item.icon) }
                    if (iconUrl != null) {
                        val fallback = painterResource(platforms.getValue(feed.site).second)
                        AsyncImage(iconUrl, null, Modifier.size(44.dp)
                            .clip(RoundedCornerShape(8.dp)), contentScale = ContentScale.Crop, fallback = fallback, error = fallback)
                    } else {
                        val glyph = item.name.trim().firstOrNull()?.toString() ?: "播"
                        Box(
                            Modifier.size(44.dp).clip(RoundedCornerShape(10.dp))
                                .background(MaterialTheme.colorScheme.primaryContainer),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                glyph,
                                style = MaterialTheme.typography.titleMedium,
                                color = MaterialTheme.colorScheme.onPrimaryContainer,
                            )
                        }
                    }
                    Spacer(Modifier.height(5.dp))
                    Text(item.name, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        if (collapsed) item(key = "all/$parent") {
            TextButton(onClick = { feed.expanded[parent] = true }, contentPadding = PaddingValues(0.dp),
                modifier = Modifier.heightIn(min = 76.dp)) { Text("显示全部", style = MaterialTheme.typography.labelMedium) }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun RoomCard(app: MobileApp, feed: DirectoryFeed, room: RoomInfo) {
    val logo = painterResource(platforms.getValue(room.site).second)
    val requester = remember { FocusRequester() }
    var focused by remember { mutableStateOf(false) }
    val shape = RoundedCornerShape(10.dp)
    val open = { feed.open(app, room, focused) }
    val options = { feed.menu = room }
    val modifier = Modifier.fillMaxWidth().clip(shape)
        .then(if (focused) Modifier.border(2.dp, MaterialTheme.colorScheme.primary, shape) else Modifier)
        .focusRequester(requester).onFocusChanged { focused = it.isFocused }
        .combinedClickable(onLongClick = options, onLongClickLabel = "管理直播间",
            onClickLabel = "进入直播间", onClick = open)
    if (feed.anchors) {
        Row(modifier.padding(vertical = 8.dp, horizontal = 4.dp), verticalAlignment = Alignment.CenterVertically) {
            AsyncImage(remember(room.avatar) { coverUrl(room.avatar) }, null, Modifier.size(48.dp).clip(CircleShape),
                contentScale = ContentScale.Crop, fallback = logo, error = logo)
            Column(Modifier.weight(1f).padding(horizontal = 12.dp)) {
                Text(room.name, style = MaterialTheme.typography.titleMedium, maxLines = 1,
                    overflow = TextOverflow.Ellipsis)
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(8.dp).background(if (room.live) Color(0xFF42B66A)
                        else MaterialTheme.colorScheme.outline, CircleShape))
                    Spacer(Modifier.width(5.dp))
                    Text(if (room.live) "直播中" else "未开播", style = MaterialTheme.typography.bodySmall,
                        color = if (room.live) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            IconButton(onClick = options) { Icon(Icons.Outlined.MoreVert, "管理${room.name}") }
        }
    } else {
        ElevatedCard(shape = shape, elevation = CardDefaults.elevatedCardElevation(defaultElevation = 1.dp),
            colors = CardDefaults.elevatedCardColors(containerColor = MaterialTheme.colorScheme.surfaceContainerLow)) {
            Column(modifier) {
                Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f)
                    .background(MaterialTheme.colorScheme.surfaceContainerHigh)) {
                    Image(logo, null, Modifier.size(40.dp).align(Alignment.Center), alpha = .5f)
                    val temporary = feed.cover(room)
                    val image = remember(room.cover, room.avatar, temporary) {
                        temporary?.imageRequest(app) ?: coverUrl(room.cover) ?: coverUrl(room.avatar)
                    }
                    if (image != null && (temporary == null || feed.active)) {
                        AsyncImage(image, null, Modifier.matchParentSize(), contentScale = ContentScale.Crop)
                    }
                    if (room.online > 0) {
                        Row(Modifier.align(Alignment.BottomCenter).fillMaxWidth()
                            .background(Brush.verticalGradient(listOf(Color.Transparent, Color.Black.copy(alpha = .72f))))
                            .padding(start = 6.dp, end = 6.dp, top = 14.dp, bottom = 6.dp),
                            horizontalArrangement = Arrangement.End, verticalAlignment = Alignment.CenterVertically) {
                            Icon(Icons.Outlined.LocalFireDepartment, "人气", Modifier.size(15.dp), tint = Color.White)
                            Spacer(Modifier.width(3.dp))
                            Text(audienceLabel(room.online), style = MaterialTheme.typography.labelSmall, color = Color.White)
                        }
                    }
                }
                Text(room.title.ifBlank { room.name }, Modifier.padding(start = 9.dp, end = 9.dp, top = 8.dp),
                    style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                Text(room.anchor.ifBlank { "房间号 ${room.id}" }, Modifier.padding(9.dp, 4.dp, 9.dp, 9.dp),
                    color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall,
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
    if (feed.focusKey == room.key) LaunchedEffect(requester) {
        requester.requestFocus()
        feed.focusKey = null
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun DirectoryActions(app: MobileApp, feed: DirectoryFeed, room: RoomInfo) {
    var followed by remember(room.key) { mutableStateOf<Boolean?>(null) }
    var removing by remember(room.key) { mutableStateOf(false) }
    fun close() { feed.menu = null }
    fun failed(error: Throwable) {
        if (feed.menu === room) {
            app.notice(error.publicMessage())
            close()
        }
    }
    fun follow(value: Boolean) {
        if (followed != !value) return
        followed = null
        app.library.run({ it.follow(room, value) }, ::failed) {
            LibraryUpdates.revision++
            app.webDavAutoSync.scheduleAfterChange()
            if (feed.menu === room) close()
            app.notice(if (value) "已关注" else "已取消关注")
        }
    }
    if (removing) {
        LibraryConfirm("取消关注", "确定要取消关注「${room.name}」吗？", { removing = false }) { follow(false) }
    }
    LaunchedEffect(room.key) {
        app.library.run({ it.followed(room.site, room.id) }, ::failed) { followed = it }
    }
    ModalBottomSheet(onDismissRequest = ::close) {
        Column(Modifier.verticalScroll(rememberScrollState()).padding(bottom = 14.dp)) {
            Text(room.name, Modifier.padding(horizontal = 18.dp), style = MaterialTheme.typography.titleLarge,
                maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text("${platforms.getValue(room.site).first} · 房间号 ${room.id}", Modifier.padding(18.dp, 6.dp),
                color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
            ListItem(
                headlineContent = { Text("进入直播间") },
                leadingContent = { Icon(Icons.Outlined.PlayCircle, null) },
                modifier = Modifier.clickable { feed.open(app, room) },
            )
            val saved = followed
            if (saved == null) LinearProgressIndicator(Modifier.fillMaxWidth())
            else ListItem(
                headlineContent = { Text(if (saved) "取消关注" else "关注主播") },
                leadingContent = { Icon(if (saved) Icons.Outlined.HeartBroken else Icons.Outlined.FavoriteBorder, null) },
                modifier = Modifier.clickable {
                    if (saved) removing = true else follow(true)
                },
            )
        }
    }
}
