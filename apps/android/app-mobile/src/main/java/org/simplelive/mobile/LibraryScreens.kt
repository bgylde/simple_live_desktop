@file:OptIn(ExperimentalMaterial3Api::class, ExperimentalFoundationApi::class)

package org.simplelive.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.lazy.items as listItems
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import kotlinx.coroutines.launch
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.ViewList
import androidx.compose.material.icons.filled.*
import androidx.compose.material.icons.outlined.HeartBroken
import androidx.compose.material3.*
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil.compose.AsyncImage
import org.simplelive.android.coverUrl
import org.simplelive.android.publicMessage
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.WatchInfo
import java.time.LocalDate

@Composable
internal fun FavoritesScreen(
    app: MobileApp, onSearch: () -> Unit, modifier: Modifier = Modifier, reselect: Int = 0,
    feed: FollowFeed = rememberFollowFeed(app), open: (RoomInfo) -> Unit = { app.open(it) },
) {
    var filter by rememberSaveable { mutableStateOf("") }
    var query by rememberSaveable { mutableStateOf<String?>(null) }
    var editing by remember { mutableStateOf<RoomInfo?>(null) }
    var removing by remember { mutableStateOf<RoomInfo?>(null) }
    var manage by remember { mutableStateOf(false) }
    var previewMode by remember {
        mutableStateOf(app.followPreferences.getBoolean("followPreviewMode", false))
    }
    val tabs = remember(feed.tags) {
        buildList {
            add("" to "全部")
            add("live" to "直播中")
            add("offline" to "未开播")
            feed.tags.forEach { add("tag/${it.id}" to it.name) }
        }
    }
    val initialPage = tabs.indexOfFirst { it.first == filter }.coerceAtLeast(0)
    val pager = rememberPagerState(initialPage = initialPage) { tabs.size }
    val scope = rememberCoroutineScope()
    val grid = rememberLazyGridState()
    var previous by remember { mutableIntStateOf(reselect) }
    LaunchedEffect(pager.currentPage, tabs) {
        val next = tabs.getOrNull(pager.currentPage)?.first.orEmpty()
        if (filter != next) filter = next
    }
    LaunchedEffect(reselect) {
        if (reselect != previous) {
            previous = reselect
            if (grid.canScrollBackward) grid.scrollToItem(0) else if (!feed.saving && !feed.loading) feed.load()
        }
    }
    fun choose(key: String) {
        filter = key
        val index = tabs.indexOfFirst { it.first == key }.coerceAtLeast(0)
        scope.launch { pager.animateScrollToPage(index) }
        grid.requestScrollToItem(0)
    }

    Column(modifier.fillMaxSize()) {
        CenterAlignedTopAppBar(
            windowInsets = WindowInsets(0),
            title = { SearchableTitle("关注用户", query) { query = it } },
            navigationIcon = {
                if (query != null) {
                    LibraryBack { query = null }
                } else {
                    IconButton(onClick = feed::load, enabled = !feed.loading && !feed.saving) {
                        if (feed.loading) CircularProgressIndicator(Modifier.size(20.dp), strokeWidth = 2.dp)
                        else Icon(Icons.Default.Refresh, "刷新直播状态")
                    }
                }
            },
            actions = {
                if (query == null) {
                    IconButton(onClick = {
                        previewMode = !previewMode
                        app.followPreferences.edit().putBoolean("followPreviewMode", previewMode).apply()
                    }) {
                        Icon(
                            if (previewMode) Icons.AutoMirrored.Filled.ViewList else Icons.Default.GridView,
                            if (previewMode) "切换为列表视图" else "切换为预览卡片",
                        )
                    }
                    IconButton(onClick = { query = "" }) { Icon(Icons.Default.Search, "搜索关注") }
                    FavoriteMenu(app, feed, manage = { manage = true }, onSearch = onSearch)
                }
            },
        )
        LazyRow(contentPadding = PaddingValues(horizontal = 8.dp),
            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            val all = filter.isEmpty() || filter.startsWith("tag/") && feed.tags.none { filter == "tag/${it.id}" }
            item { FollowFilter("全部", all) { choose("") } }
            item { FollowFilter("直播中", filter == "live") { choose("live") } }
            item { FollowFilter("未开播", filter == "offline") { choose("offline") } }
            listItems(feed.tags, key = { "tag/${it.id}" }) { tag ->
                val key = "tag/${tag.id}"
                FollowFilter(tag.name, filter == key) { choose(key) }
            }
        }
        if (feed.error != null) LibraryError(feed.error.orEmpty(), feed::load)
        PullToRefreshBox(isRefreshing = feed.refreshing, onRefresh = { if (!feed.saving && !feed.loading) feed.load() },
            modifier = Modifier.weight(1f)) {
            HorizontalPager(state = pager, modifier = Modifier.fillMaxSize(), key = { tabs.getOrNull(it)?.first ?: it }) { page ->
                val pageKey = tabs.getOrNull(page)?.first.orEmpty()
                val pageRows by remember(pageKey, query, feed) {
                    derivedStateOf { feed.filtered(pageKey, query.orEmpty().trim()) }
                }
                val pageGrid = if (page == pager.currentPage) grid else rememberLazyGridState()
                Box(Modifier.fillMaxSize()) {
                    if (previewMode) {
                        LazyVerticalGrid(
                            GridCells.Adaptive(180.dp),
                            state = pageGrid,
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(10.dp),
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            items(pageRows, key = { it.key }) { room ->
                                FollowPreviewCard(
                                    room = room,
                                    feed = feed,
                                    select = { open(room) },
                                    edit = { editing = room },
                                    modifier = Modifier.animateItem(),
                                )
                            }
                        }
                    } else {
                        LazyVerticalGrid(GridCells.Adaptive(480.dp), state = pageGrid, modifier = Modifier.fillMaxSize(),
                            horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                            items(pageRows, key = { it.key }) { room ->
                                FollowRow(room, feed, select = { open(room) }, edit = { editing = room },
                                    remove = { removing = room }, modifier = Modifier.animateItem())
                            }
                        }
                    }
                    if (pageRows.isEmpty() && !feed.loading && feed.error == null) {
                        val empty = feed.size == 0
                        EmptyListMessage(if (empty) "还没有关注的主播" else "没有符合条件的关注", feed::load) {
                            if (empty) FilledTonalButton(onClick = onSearch) { Text("搜索主播") }
                        }
                    }
                }
            }
        }
    }
    if (manage) TagManager(feed) { manage = false }
    if (!manage) editing?.let { room ->
        AssignTag(feed, room, manage = { manage = true }, close = { editing = null })
    }
    removing?.let { room ->
        LibraryConfirm("取消关注", "确定要取消关注${room.name}吗？", { removing = null }) { feed.remove(room) }
    }
}

@Composable
private fun FollowFilter(label: String, active: Boolean, choose: () -> Unit) {
    val color = if (active) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.outline
    Box(Modifier.clip(CircleShape).selectable(active, role = Role.Tab, onClick = choose)
        .heightIn(min = 48.dp), contentAlignment = Alignment.Center) {
        Text(label, Modifier.widthIn(max = 192.dp).border(1.dp, color, CircleShape)
            .padding(horizontal = 12.dp, vertical = 4.dp), maxLines = 1,
            overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium, color = color)
    }
}

@Composable
internal fun FavoriteSwitcher(
    app: MobileApp,
    current: RoomInfo?,
    select: (RoomInfo) -> Unit,
    modifier: Modifier = Modifier,
    feed: FollowFeed = key(app.session?.followed) { rememberFollowFeed(app) },
) {
    var filter by rememberSaveable { mutableStateOf("live") }
    val rows by remember(feed, filter) { derivedStateOf { feed.filtered(filter, "") } }
    Column(modifier) {
        LazyRow(
            contentPadding = PaddingValues(horizontal = 8.dp, vertical = 2.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            item { FollowFilter("直播中", filter == "live") { filter = "live" } }
            item { FollowFilter("全部", filter.isEmpty()) { filter = "" } }
            listItems(feed.tags, key = { "sw/${it.id}" }) { tag ->
                val key = "tag/${tag.id}"
                FollowFilter(tag.name, filter == key) { filter = key }
            }
        }
        feed.error?.let { LibraryError(it, feed::load) }
        if (feed.loading) LinearProgressIndicator(Modifier.fillMaxWidth())
        PullToRefreshBox(feed.refreshing, { if (!feed.loading) feed.load() }, Modifier.weight(1f, fill = false)) {
            LazyColumn(Modifier.fillMaxWidth()) {
                listItems(rows, key = { it.key }) { room ->
                    FollowRow(room, feed, select = { select(room) }, playing = room.key == current?.key,
                        modifier = Modifier.animateItem())
                }
                if (!feed.loading && rows.isEmpty() && feed.error == null) item {
                    TextButton(onClick = feed::load, modifier = Modifier.fillMaxWidth().padding(16.dp)) {
                        Icon(Icons.Default.Refresh, null)
                        Spacer(Modifier.width(8.dp))
                        Text(if (feed.size == 0) "还没有关注的主播" else "暂无符合条件的关注，点击刷新")
                    }
                }
            }
        }
    }
}

@Composable
private fun FollowPreviewCard(
    room: RoomInfo,
    feed: FollowFeed,
    select: () -> Unit,
    edit: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val context = androidx.compose.ui.platform.LocalContext.current
    val status = feed.status(room)
    val platform = platforms[room.site]
    val logo = painterResource(platform?.second ?: R.drawable.logo)
    val title = feed.previewTitle(room) ?: room.title.ifBlank { room.name }
    val coverUrlValue = feed.previewCover(room) ?: room.cover
    val tempCover = feed.previewCardCover(room)
    val online = feed.previewOnline(room)
    val model = remember(tempCover, coverUrlValue, room.avatar) {
        when {
            tempCover != null -> tempCover.imageRequest(context)
            coverUrlValue.isNotBlank() -> coverUrl(coverUrlValue)
            else -> coverUrl(room.avatar)
        }
    }
    Card(
        modifier = modifier.fillMaxWidth().combinedClickable(
            onClick = select,
            onLongClick = edit,
            onLongClickLabel = "设置标签",
        ),
    ) {
        Column {
            Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f).background(Color(0xFF1A202C))) {
                AsyncImage(
                    model = model,
                    contentDescription = title,
                    modifier = Modifier.fillMaxSize(),
                    contentScale = ContentScale.Crop,
                    error = logo,
                    fallback = logo,
                )
                Surface(
                    modifier = Modifier.align(Alignment.TopStart).padding(6.dp),
                    shape = CircleShape,
                    color = Color.Black.copy(alpha = 0.68f),
                ) {
                    Row(
                        Modifier.padding(horizontal = 7.dp, vertical = 2.dp),
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        Box(
                            Modifier.size(6.dp).background(
                                if (status == true) Color(0xFF22C55E) else Color(0xFF94A3B8),
                                CircleShape,
                            )
                        )
                        Text(
                            when (status) {
                                true -> "直播中"
                                false -> "未开播"
                                null -> "查询中"
                            },
                            style = MaterialTheme.typography.labelSmall,
                            color = Color.White,
                        )
                    }
                }
                if (online != null) {
                    Surface(
                        modifier = Modifier.align(Alignment.BottomEnd).padding(6.dp),
                        shape = CircleShape,
                        color = Color.Black.copy(alpha = 0.68f),
                    ) {
                        Text(
                            audienceLabel(online),
                            Modifier.padding(horizontal = 6.dp, vertical = 2.dp),
                            style = MaterialTheme.typography.labelSmall,
                            color = Color.White,
                        )
                    }
                }
            }
            Column(Modifier.padding(horizontal = 10.dp, vertical = 8.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Image(logo, platform?.first, Modifier.size(16.dp))
                    Text(
                        room.name,
                        Modifier.weight(1f),
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                    feed.duration(room)?.let {
                        Text(it, maxLines = 1, style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant)
                    }
                }
            }
        }
    }
}

@Composable
private fun FollowRow(
    room: RoomInfo, feed: FollowFeed, select: () -> Unit, playing: Boolean = false,
    edit: (() -> Unit)? = null, remove: (() -> Unit)? = null, modifier: Modifier = Modifier,
) {
    val status = feed.status(room)
    val color = if (playing) MaterialTheme.colorScheme.primaryContainer else MaterialTheme.colorScheme.surface
    LibraryRow(room, modifier.combinedClickable(onLongClick = edit, onLongClickLabel = "设置标签",
        onClick = select), color, titleSuffix = {
        if (status != null || !feed.loading) {
            Box(Modifier.size(8.dp).background(
                if (status == true) Color(0xFF36A860) else MaterialTheme.colorScheme.outline, CircleShape))
            Text(when (status) {
                true -> "直播中"
                false -> "未开播"
                null -> "状态未知"
            }, style = MaterialTheme.typography.bodySmall,
                color = if (status == true) MaterialTheme.colorScheme.onSurface else MaterialTheme.colorScheme.onSurfaceVariant)
        }
    }, detail = if (playing) "正在观看" else feed.duration(room) ?: feed.tagName(room), trailing = {
        if (remove != null) {
            IconButton(onClick = remove, enabled = !feed.saving) {
                Icon(Icons.Outlined.HeartBroken, "取消关注${room.name}")
            }
        } else if (playing) Icon(Icons.Default.PlayArrow, "正在观看")
    })
}

@Composable
private fun LibraryRow(
    room: RoomInfo, modifier: Modifier, color: Color = MaterialTheme.colorScheme.surface,
    detail: String? = null, titleSuffix: @Composable RowScope.() -> Unit = {},
    trailing: @Composable RowScope.() -> Unit = {},
) {
    val platform = platforms[room.site]
    val logo = painterResource(platform?.second ?: R.drawable.logo)
    BoxWithConstraints(modifier.fillMaxWidth().background(color)) {
        val narrow = maxWidth < 288.dp
        Row(Modifier.fillMaxWidth().padding(start = if (narrow) 8.dp else 16.dp, end = 8.dp,
            top = 12.dp, bottom = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            AsyncImage(model = remember(room.avatar) { coverUrl(room.avatar) }, contentDescription = null,
                modifier = Modifier.size(if (narrow) 36.dp else 48.dp).clip(CircleShape), contentScale = ContentScale.Crop,
                error = logo, fallback = logo)
            Spacer(Modifier.width(if (narrow) 8.dp else 14.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Text(room.name, Modifier.weight(1f, fill = false), style = MaterialTheme.typography.bodyLarge,
                        maxLines = 1, overflow = TextOverflow.Ellipsis)
                    if (!narrow) titleSuffix()
                }
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                    Image(logo, platform?.first, Modifier.size(20.dp))
                    if (narrow) titleSuffix()
                    else Text(platform?.first ?: room.site, style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant)
                    if (!detail.isNullOrBlank()) Text(detail, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall,
                        textAlign = if (narrow) null else androidx.compose.ui.text.style.TextAlign.End,
                        maxLines = 1, overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            }
            Spacer(Modifier.width(8.dp))
            trailing()
        }
    }
}

internal fun historyLabel(watchedAt: String, today: String): String {
    val timestamp = watchedAt.replace('T', ' ').take(16)
    return when {
        timestamp.startsWith(today) -> timestamp.drop(11)
        timestamp.startsWith(today.take(5)) -> timestamp.drop(5)
        else -> timestamp
    }
}

@Composable
internal fun HistoryScreen(
    app: MobileApp, back: () -> Unit, modifier: Modifier = Modifier, library: Library = app.library,
    open: (RoomInfo) -> Unit = { app.open(it) },
) {
    var records by remember { mutableStateOf<List<WatchInfo>>(emptyList()) }
    var query by rememberSaveable { mutableStateOf<String?>(null) }
    var removing by remember { mutableStateOf<RoomInfo?>(null) }
    var clearing by remember { mutableStateOf(false) }
    var loading by remember { mutableStateOf(false) }
    var failure by remember { mutableStateOf<String?>(null) }

    fun load() {
        loading = true
        failure = null
        library.run({ db ->
            buildList {
                var page = 1
                do {
                    val result = db.watchHistory(page++)
                    addAll(result.records)
                } while (result.hasMore)
            }
        }, {
            failure = it.publicMessage()
            loading = false
        }) {
            records = it
            loading = false
        }
    }

    LaunchedEffect(app) { load() }
    val today = remember(records) { LocalDate.now().toString() }
    val rows = remember(records, query) {
        if (query.isNullOrBlank()) records else records.filter { it.room.matchesSearch(query.orEmpty().trim()) }
    }
    Column(modifier.fillMaxSize()) {
        CenterAlignedTopAppBar(
            windowInsets = WindowInsets(0),
            title = { SearchableTitle("观看记录", query) { query = it } },
            navigationIcon = { LibraryBack { if (query != null) query = null else back() } },
            actions = {
                if (query == null) {
                    IconButton(onClick = { query = "" }) { Icon(Icons.Default.Search, "搜索历史") }
                    TextButton(onClick = { clearing = true }, enabled = records.isNotEmpty() && !loading) {
                        Icon(Icons.Default.DeleteOutline, null, Modifier.size(18.dp))
                        Text("清空")
                    }
                }
            },
        )
        failure?.let { LibraryError(it, ::load) }
        PullToRefreshBox(loading, ::load, Modifier.weight(1f)) {
            LazyVerticalGrid(GridCells.Adaptive(480.dp), Modifier.fillMaxSize(),
                horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                items(rows, key = { it.room.key }) { record ->
                    val room = record.room
                    val swipe = rememberSwipeToDismissBoxState(confirmValueChange = {
                        if (it == SwipeToDismissBoxValue.EndToStart) removing = room
                        false
                    })
                    SwipeToDismissBox(swipe, modifier = Modifier.animateItem(), backgroundContent = {
                        Box(Modifier.fillMaxSize().background(MaterialTheme.colorScheme.error).padding(16.dp),
                            contentAlignment = Alignment.CenterEnd) {
                            Icon(Icons.Default.Delete, null, tint = MaterialTheme.colorScheme.onError)
                        }
                    }, enableDismissFromStartToEnd = false) {
                        val label = historyLabel(record.watchedAt, today)
                        LibraryRow(room, Modifier.combinedClickable(onClick = { open(room) },
                            onLongClick = { removing = room }, onLongClickLabel = "删除记录"), detail = label)
                    }
                }
            }
            if (!loading && rows.isEmpty() && failure == null) {
                EmptyListMessage(if (records.isEmpty()) "还没有观看记录" else "没有符合条件的观看记录", ::load)
            }
        }
    }
    removing?.let { room ->
        LibraryConfirm("删除记录", "确定要删除${room.name}的观看记录吗？", { removing = null }) {
            library.run({ it.forget(room.site, room.id) }) {
                app.webDavAutoSync.scheduleAfterChange()
                load()
            }
        }
    }
    if (clearing) {
        LibraryConfirm("清空观看记录", "确定要清空全部 ${records.size} 条观看记录吗？", { clearing = false }) {
            library.run({ it.clearHistory() }) {
                app.webDavAutoSync.scheduleAfterChange()
                load()
            }
        }
    }
}

@Composable
private fun SearchableTitle(title: String, query: String?, update: (String?) -> Unit) {
    if (query == null) {
        Text(title, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    } else {
        val focus = remember { FocusRequester() }
        val manager = LocalFocusManager.current
        TextField(query, { update(it.take(128)) }, Modifier.fillMaxWidth().focusRequester(focus),
            singleLine = true, placeholder = { Text("主播、平台或房间号") },
            keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
            keyboardActions = KeyboardActions(onSearch = { manager.clearFocus() }),
            trailingIcon = { IconButton(onClick = { update("") }) { Icon(Icons.Default.Close, "清空输入") } })
        LaunchedEffect(Unit) { focus.requestFocus() }
        BackHandler { update(null) }
    }
}

@Composable
private fun BoxScope.EmptyListMessage(text: String, refresh: () -> Unit, action: @Composable () -> Unit = {}) {
    Column(Modifier.align(Alignment.Center).padding(16.dp), horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(12.dp)) {
        Column(Modifier.clip(MaterialTheme.shapes.large).clickable(onClickLabel = "刷新", onClick = refresh)
            .padding(12.dp), horizontalAlignment = Alignment.CenterHorizontally) {
            Icon(Icons.Default.Inbox, contentDescription = null, modifier = Modifier.size(56.dp),
                tint = MaterialTheme.colorScheme.outlineVariant)
            Text(text, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
        }
        action()
    }
}

@Composable
private fun LibraryError(message: String, retry: () -> Unit) {
    Row(Modifier.fillMaxWidth().padding(horizontal = 16.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(message, Modifier.weight(1f), style = MaterialTheme.typography.bodySmall)
        TextButton(onClick = retry) { Text("重试") }
    }
}

@Composable
internal fun LibraryBack(back: () -> Unit) {
    IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
}

@Composable
internal fun LibraryConfirm(title: String, question: String, close: () -> Unit, confirm: () -> Unit) {
    AlertDialog(onDismissRequest = close, title = { Text(title) }, text = { Text(question) },
        confirmButton = {
            TextButton(onClick = { close(); confirm() }) { Text("确定", color = MaterialTheme.colorScheme.error) }
        }, dismissButton = { TextButton(onClick = close) { Text("取消") } })
}
