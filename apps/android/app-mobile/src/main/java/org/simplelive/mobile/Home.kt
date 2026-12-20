package org.simplelive.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.*
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.grid.*
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.*
import androidx.compose.material3.*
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.lifecycle.compose.LocalLifecycleOwner
import coil.compose.AsyncImage
import org.simplelive.android.coverUrl
import org.simplelive.android.publicMessage
import org.simplelive.bridge.LiveStatus
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.CategoryInfo
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.RoomPage

private val backdrop = Color(0xFF0C1421)
private val surface = Color(0xFF18283A)
private val accent = Color(0xFF74D8FF)
private val primary = Color(0xFFF0F5FC)
private val muted = Color(0xFFA1B3C9)
private val platforms = linkedMapOf(
    "huya" to ("虎牙" to R.drawable.huya),
    "douyu" to ("斗鱼" to R.drawable.douyu),
    "bilibili" to ("哔哩哔哩" to R.drawable.bilibili),
    "douyin" to ("抖音" to R.drawable.douyin),
)

private enum class Section(val title: String) {
    HOME("推荐"), CATEGORIES("分区"), FAVORITES("关注"), HISTORY("历史")
}

private data class Page(
    val site: String = "huya",
    val section: Section = Section.HOME,
    val category: CategoryInfo? = null,
    val query: String = "",
    val number: Int = 1,
) {
    val local get() = section == Section.FAVORITES || section == Section.HISTORY
    val browsingCategories get() = section == Section.CATEGORIES && category == null
    fun back(): Page? = when {
        number > 1 -> copy(number = number - 1)
        category != null -> copy(category = null)
        section != Section.HOME || query.isNotBlank() -> Page(site)
        else -> null
    }
}

/** 保留卡片在可见区中的相对位置。历史重排或取消关注后优先按站点和房间号查找。 */
internal data class HomeAnchor(
    val key: String, val index: Int, val first: Int, val offset: Int, val focused: Boolean,
) {
    fun restore(keys: List<String>): HomeAnchor? {
        if (keys.isEmpty()) return null
        val next = keys.indexOf(key).takeIf { it >= 0 } ?: index.coerceIn(keys.indices)
        return copy(key = keys[next], index = next, first = (first + next - index).coerceIn(0, next))
    }
}

private class Catalog(private val app: MobileApp, private val grid: LazyGridState) {
    private val requests = RequestSlot()
    private val status = LiveStatus()
    private var version = 0L
    private var loaded = false
    private var anchor: HomeAnchor? = null
    var visible by mutableStateOf(false)
        private set
    var page by mutableStateOf(Page())
        private set
    var rooms by mutableStateOf<List<RoomInfo>>(emptyList())
        private set
    var categories by mutableStateOf<List<CategoryInfo>>(emptyList())
        private set
    var loading by mutableStateOf(false)
        private set
    var failure by mutableStateOf<String?>(null)
        private set
    var more by mutableStateOf(false)
        private set
    var menu by mutableStateOf<RoomInfo?>(null)
    var focusKey by mutableStateOf<String?>(null)

    private fun cancel() {
        version++
        requests.cancel()
        status.cancel()
        menu = null
    }

    fun hide() {
        if (!visible) return
        visible = false
        cancel()
        loading = false
    }

    fun show() {
        if (visible || app.session != null) return
        visible = true
        if (!loaded || page.local) load(page) else restore()
    }

    private fun restore() {
        val saved = anchor?.restore(rooms.map { it.key })
        anchor = null
        if (saved != null) {
            grid.requestScrollToItem(saved.first, saved.offset)
            if (saved.focused) focusKey = saved.key
        }
    }

    fun rememberRoom(room: RoomInfo, focused: Boolean) {
        anchor = HomeAnchor(room.key, rooms.indexOfFirst { it.key == room.key },
            grid.firstVisibleItemIndex, grid.firstVisibleItemScrollOffset, focused)
    }

    fun dismissMenu() {
        menu = null
        anchor = null
    }

    fun open(room: RoomInfo) {
        if (!visible || app.session != null) return
        hide()
        app.open(room)
    }

    fun load(next: Page) {
        if (!visible || app.session != null) return
        cancel()
        val token = version
        fun current() = token == version && visible && app.session == null
        if (next != page) {
            rooms = emptyList()
            categories = emptyList()
            more = false
            anchor = null
            focusKey = null
            grid.requestScrollToItem(0)
        }
        page = next
        loading = true
        failure = null
        loaded = false
        fun failed(error: Throwable) {
            if (!current()) return
            loading = false
            if (rooms.isEmpty() && categories.isEmpty()) failure = error.publicMessage()
            else app.notice(error.publicMessage())
        }
        fun ready(result: RoomPage) {
            if (!current()) return
            if (next.local && next.number > 1 && result.rooms.isEmpty()) {
                load(next.copy(number = next.number - 1))
                return
            }
            val rows = result.rooms.distinctBy { it.key }
            rooms = rows
            more = result.hasMore
            loading = false
            loaded = true
            restore()
            if (next.section == Section.FAVORITES) {
                status.refresh(rows, { if (current()) app.notice(it.publicMessage()) }) {
                    if (current()) rooms = it
                }
            }
        }
        val section = next.category
        when {
            next.local -> app.library.run(
                { it.rooms(next.section == Section.HISTORY, next.number) }, ::failed, done = ::ready)
            next.browsingCategories -> requests.run({ it.categories(next.site) }, ::failed) {
                if (current()) {
                    categories = it.distinctBy { row -> row.parentId to row.id }
                    loaded = true
                    loading = false
                }
            }
            section != null -> requests.run(
                { it.categoryRooms(next.site, section, next.number) }, ::failed, done = ::ready)
            next.query.isNotEmpty() -> requests.run(
                { it.search(next.site, next.query, next.number) }, ::failed, done = ::ready)
            else -> requests.run({ it.recommend(next.site, next.number) }, ::failed, done = ::ready)
        }
    }

    fun edit(room: RoomInfo, follow: Boolean?) {
        menu = null
        if (!page.local) anchor = null
        val token = version
        app.library.run({
            if (follow == null) it.forget(room.site, room.id) else it.follow(room, follow)
        }) {
            if (token == version && visible) {
                app.notice(when (follow) {
                    true -> "已关注"
                    false -> "已取消关注"
                    null -> "已删除观看记录"
                })
                if (page.local) load(page)
            }
        }
    }
}

@Composable
internal fun Home(app: MobileApp, onSettings: () -> Unit, modifier: Modifier = Modifier) {
    val grid = rememberLazyGridState()
    val catalog = remember(app) { Catalog(app, grid) }
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val watching = app.session != null
    DisposableEffect(lifecycle, watching, catalog) {
        val observer = LifecycleEventObserver { _, event ->
            if (event == Lifecycle.Event.ON_START && !watching) catalog.show()
            if (event == Lifecycle.Event.ON_STOP) catalog.hide()
        }
        lifecycle.addObserver(observer)
        onDispose {
            lifecycle.removeObserver(observer)
            catalog.hide()
        }
    }
    // 保留目录和滚动锚点，离开时释放网格的封面请求。
    if (!catalog.visible || watching) return
    var searching by remember { mutableStateOf(false) }
    val page = catalog.page
    val back = page.back()
    BackHandler(enabled = back != null) { back?.let(catalog::load) }
    Column(modifier.fillMaxSize().background(backdrop)) {
        Row(Modifier.fillMaxWidth().padding(start = 16.dp, end = 6.dp).heightIn(min = 54.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Image(painterResource(R.drawable.logo), null, Modifier.size(33.dp))
            Spacer(Modifier.width(9.dp))
            Text("Simple Live", fontWeight = FontWeight.Bold, color = primary, fontSize = 22.sp,
                letterSpacing = (-.6).sp, modifier = Modifier.weight(1f), maxLines = 1)
            IconButton(onClick = { searching = true }) {
                Icon(Icons.Default.Search, "搜索或进房", tint = primary)
            }
            IconButton(onClick = onSettings) { Icon(Icons.Default.Settings, "设置", tint = primary) }
        }
        Row(Modifier.fillMaxWidth().padding(horizontal = 6.dp), verticalAlignment = Alignment.CenterVertically) {
            if (page.query.isNotEmpty() || page.category != null) {
                IconButton(onClick = { catalog.load(if (page.category != null) Page(page.site, Section.CATEGORIES) else Page(page.site)) }) {
                    Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回目录", tint = primary)
                }
                Text(page.category?.name ?: "搜索「${page.query}」", fontSize = 18.sp,
                    fontWeight = FontWeight.SemiBold, color = primary, modifier = Modifier.weight(1f),
                    maxLines = 1, overflow = TextOverflow.Ellipsis)
            } else {
                Row(Modifier.weight(1f).horizontalScroll(rememberScrollState())) {
                    Section.entries.forEach { tab ->
                        val active = page.section == tab
                        Column(
                            Modifier.selectable(selected = active, role = Role.Tab) {
                                if (!active) catalog.load(Page(page.site, tab))
                            }.padding(horizontal = 11.dp).heightIn(min = 46.dp),
                            verticalArrangement = Arrangement.Center,
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Text(tab.title, fontSize = 17.sp, color = if (active) accent else muted,
                                fontWeight = if (active) FontWeight.Bold else FontWeight.Medium)
                            Spacer(Modifier.height(5.dp))
                            Box(Modifier.size(20.dp, 3.dp).background(if (active) accent else Color.Transparent, CircleShape))
                        }
                    }
                }
            }
            IconButton(onClick = { catalog.load(page) }, enabled = !catalog.loading) {
                Icon(Icons.Default.Refresh, "刷新", tint = muted)
            }
        }
        if (!page.local) {
            Sites(page.site) { if (it != page.site) catalog.load(page.copy(site = it, category = null, number = 1)) }
        }
        Box(Modifier.fillMaxWidth().weight(1f)) {
            if (catalog.rooms.isEmpty() && catalog.categories.isEmpty()) {
                EmptyPage(catalog, Modifier.align(Alignment.Center))
            } else {
                Directory(catalog, grid)
                if (catalog.loading) LinearProgressIndicator(Modifier.fillMaxWidth().height(2.dp), color = accent)
            }
        }
    }
    if (searching) SearchRooms(page, catalog) { searching = false }
    catalog.menu?.let { RoomActions(app, catalog, it) }
}

@Composable
private fun Sites(selected: String, choose: (String) -> Unit) {
    val position = rememberLazyListState(initialFirstVisibleItemIndex = platforms.keys.indexOf(selected).coerceAtLeast(0))
    LazyRow(state = position, contentPadding = PaddingValues(horizontal = 14.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        platforms.forEach { (site, spec) ->
            item(key = site) {
                val active = site == selected
                Row(Modifier.clip(CircleShape).background(if (active) Color(0xFF19435A) else surface)
                    .selectable(selected = active, role = Role.Tab) { choose(site) }
                    .padding(horizontal = 9.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically) {
                    Image(painterResource(spec.second), null, Modifier.size(18.dp))
                    Spacer(Modifier.width(5.dp))
                    Text(spec.first, fontSize = 13.sp, fontWeight = FontWeight.Medium,
                        color = if (active) accent else primary)
                }
            }
        }
    }
}

@Composable
private fun Directory(catalog: Catalog, grid: LazyGridState) {
    val page = catalog.page
    val categories = catalog.categories
    val groups = remember(categories) { categories.groupBy { it.parentName.ifBlank { "全部分区" } } }
    LazyVerticalGrid(
        columns = GridCells.Adaptive(if (page.browsingCategories) 102.dp else 148.dp),
        state = grid,
        modifier = Modifier.fillMaxSize(),
        contentPadding = PaddingValues(horizontal = 14.dp, vertical = 12.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (page.browsingCategories) {
            groups.forEach { (parent, rows) ->
                item(key = "group/$parent", span = { GridItemSpan(maxLineSpan) }) {
                    Text(parent, color = primary, fontSize = 17.sp, fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(top = 5.dp))
                }
                items(rows, key = { "category/${it.parentId}/${it.id}" }) { item ->
                    Column(
                        Modifier.fillMaxWidth().clip(RoundedCornerShape(12.dp)).background(surface)
                            .clickable { catalog.load(page.copy(category = item, number = 1)) }
                            .padding(horizontal = 6.dp, vertical = 10.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        val icon = remember(item.icon) { coverUrl(item.icon) }
                        val fallback = painterResource(platforms.getValue(page.site).second)
                        AsyncImage(icon, null, modifier = Modifier.size(44.dp).clip(RoundedCornerShape(10.dp)),
                            contentScale = ContentScale.Crop, fallback = fallback, error = fallback)
                        Spacer(Modifier.height(7.dp))
                        Text(item.name, color = primary, fontSize = 14.sp, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
            }
        } else {
            items(catalog.rooms, key = { it.key }) { room ->
                RoomCard(catalog, room)
            }
            if (catalog.more || page.number > 1) {
                item(key = "pages", span = { GridItemSpan(maxLineSpan) }) {
                    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.Center,
                        verticalAlignment = Alignment.CenterVertically) {
                        TextButton(enabled = page.number > 1 && !catalog.loading,
                            onClick = { catalog.load(page.copy(number = page.number - 1)) }) { Text("上一页") }
                        Text("第 ${page.number} 页", fontSize = 14.sp, color = muted,
                            modifier = Modifier.padding(horizontal = 16.dp))
                        TextButton(enabled = catalog.more && !catalog.loading,
                            onClick = { catalog.load(page.copy(number = page.number + 1)) }) { Text("下一页") }
                    }
                }
            }
        }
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

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun RoomCard(catalog: Catalog, room: RoomInfo) {
    val shape = RoundedCornerShape(14.dp)
    val platform = platforms[room.site]
    val logo = painterResource(platform?.second ?: R.drawable.logo)
    val image = remember(room.cover, room.avatar) { coverUrl(room.cover) ?: coverUrl(room.avatar) }
    val requester = remember { FocusRequester() }
    var focused by remember { mutableStateOf(false) }
    fun options() {
        catalog.rememberRoom(room, focused)
        catalog.menu = room
    }
    Column(
        Modifier.fillMaxWidth().clip(shape).background(surface)
            .then(if (focused) Modifier.border(2.dp, accent, shape) else Modifier)
            .focusRequester(requester).onFocusChanged { focused = it.isFocused }
            .combinedClickable(onLongClick = ::options, onLongClickLabel = "管理直播间",
                onClickLabel = "进入直播间") {
                catalog.rememberRoom(room, focused)
                catalog.open(room)
            },
    ) {
        Box(Modifier.fillMaxWidth().aspectRatio(16f / 9f)
            .background(Brush.linearGradient(listOf(Color(0xFF213F5B), Color(0xFF14263C))))) {
            Image(logo, null, Modifier.size(38.dp).align(Alignment.Center), alpha = .6f)
            if (image != null) {
                AsyncImage(image, null, Modifier.matchParentSize(), contentScale = ContentScale.Crop)
            }
            Box(Modifier.matchParentSize().background(Brush.verticalGradient(
                listOf(Color.Transparent, Color.Transparent, Color(0xB0000712)))))
            if (room.live) {
                Row(Modifier.padding(7.dp).clip(RoundedCornerShape(6.dp)).background(Color(0xBA09101A))
                    .padding(horizontal = 6.dp, vertical = 3.dp), verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(6.dp).background(Color(0xFFFF637D), CircleShape))
                    Spacer(Modifier.width(4.dp))
                    Text("直播中", color = Color.White, fontSize = 10.sp, lineHeight = 13.sp,
                        fontWeight = FontWeight.Medium)
                }
            }
            if (room.online > 0) {
                Text("${audienceLabel(room.online)} 人气", color = Color.White, fontSize = 11.sp,
                    fontWeight = FontWeight.Medium, modifier = Modifier.align(Alignment.BottomEnd).padding(8.dp, 5.dp))
            }
        }
        Text(room.title.ifBlank { room.name }, color = primary, fontSize = 14.sp, lineHeight = 19.sp,
            fontWeight = FontWeight.Medium, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.padding(start = 10.dp, end = 10.dp, top = 8.dp))
        Row(Modifier.fillMaxWidth().padding(start = 10.dp, end = 2.dp, bottom = 2.dp),
            verticalAlignment = Alignment.CenterVertically) {
            Image(logo, platform?.first, Modifier.size(15.dp))
            Spacer(Modifier.width(5.dp))
            Text(room.anchor.ifBlank { "${platform?.first.orEmpty()} · ${room.id}" },
                color = muted, fontSize = 12.sp, lineHeight = 16.sp,
                maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
            IconButton(onClick = ::options, modifier = Modifier.size(34.dp)) {
                Icon(Icons.Default.MoreVert, "管理${room.name}", tint = muted, modifier = Modifier.size(18.dp))
            }
        }
    }
    if (catalog.focusKey == room.key) {
        LaunchedEffect(requester) {
            requester.requestFocus()
            catalog.focusKey = null
        }
    }
}

@Composable
private fun EmptyPage(catalog: Catalog, modifier: Modifier) {
    val page = catalog.page
    Column(modifier.verticalScroll(rememberScrollState()).padding(20.dp),
        horizontalAlignment = Alignment.CenterHorizontally) {
        if (catalog.loading) {
            CircularProgressIndicator(Modifier.size(30.dp), color = accent, strokeWidth = 3.dp)
            Spacer(Modifier.height(14.dp))
            Text("正在加载", color = muted, fontSize = 14.sp)
        } else {
            val text = catalog.failure ?: when (page.section) {
                Section.FAVORITES -> "还没有关注的主播"
                Section.HISTORY -> "还没有观看记录"
                Section.CATEGORIES -> if (page.browsingCategories) "暂无分区" else "该分区暂无直播"
                Section.HOME -> if (page.query.isNotBlank()) "没有找到相关直播间" else "暂时没有推荐"
            }
            Icon(if (catalog.failure != null) Icons.Default.Refresh else Icons.Default.Search,
                contentDescription = null, tint = muted, modifier = Modifier.size(34.dp))
            Spacer(Modifier.height(12.dp))
            Text(text, color = primary, fontWeight = FontWeight.Medium, fontSize = 16.sp)
            if (catalog.failure == null && page.section == Section.FAVORITES) {
                Text("长按直播卡片即可添加关注", color = muted, fontSize = 13.sp,
                    modifier = Modifier.padding(top = 5.dp))
            }
            Spacer(Modifier.height(12.dp))
            Row {
                if (catalog.failure != null || !page.local) {
                    TextButton(onClick = { catalog.load(page) }) { Text("重新加载", color = accent) }
                }
                val previous = page.back()
                if (previous != null) {
                    TextButton(onClick = { catalog.load(previous) }) {
                        Text(when {
                            page.number > 1 -> "上一页"
                            page.category != null -> "返回分区"
                            else -> "去看推荐"
                        }, color = accent)
                    }
                }
            }
        }
    }
}

@Composable
private fun SearchRooms(page: Page, catalog: Catalog, dismiss: () -> Unit) {
    var query by remember { mutableStateOf(page.query) }
    var site by remember { mutableStateOf(page.site) }
    val focus = remember { FocusRequester() }
    fun search() {
        val text = query.trim()
        if (text.isEmpty()) return
        dismiss()
        catalog.load(Page(site, query = text))
    }
    AlertDialog(
        onDismissRequest = dismiss,
        containerColor = surface,
        title = { Text("搜索或进房", color = primary, fontWeight = FontWeight.SemiBold) },
        text = {
            Column(Modifier.verticalScroll(rememberScrollState())) {
                Sites(site) { site = it }
                Spacer(Modifier.height(12.dp))
                OutlinedTextField(
                    value = query,
                    onValueChange = { if (it.length <= 128) query = it },
                    modifier = Modifier.fillMaxWidth().focusRequester(focus),
                    placeholder = { Text("主播、关键词或房间号") },
                    singleLine = true,
                    keyboardOptions = KeyboardOptions(imeAction = ImeAction.Search),
                    keyboardActions = KeyboardActions(onSearch = { search() }),
                    shape = RoundedCornerShape(12.dp),
                )
                LaunchedEffect(focus) { focus.requestFocus() }
            }
        },
        confirmButton = { Button(enabled = query.isNotBlank(), onClick = ::search) { Text("搜索") } },
        dismissButton = {
            TextButton(enabled = query.isNotBlank(), onClick = {
                dismiss()
                catalog.open(RoomInfo(site, query.trim(), "", "", "", "", 0, false))
            }) { Text("按房间号进入", color = accent) }
        },
    )
}

@Composable
private fun RoomActions(app: MobileApp, catalog: Catalog, room: RoomInfo) {
    var followed by remember(room.key) { mutableStateOf<Boolean?>(null) }
    LaunchedEffect(room.key) {
        app.library.run({ it.followed(room.site, room.id) }, {
            if (catalog.menu === room) {
                app.notice(it.publicMessage())
                catalog.dismissMenu()
            }
        }) { if (catalog.menu === room) followed = it }
    }
    AlertDialog(
        onDismissRequest = catalog::dismissMenu,
        containerColor = surface,
        title = { Text(room.name, fontWeight = FontWeight.SemiBold, color = primary, maxLines = 1,
            overflow = TextOverflow.Ellipsis) },
        text = {
            Column(Modifier.fillMaxWidth().verticalScroll(rememberScrollState())) {
                TextButton(onClick = { catalog.open(room) }) { Text("进入直播间", color = primary) }
                val saved = followed
                if (saved != null) {
                    TextButton(onClick = { catalog.edit(room, !saved) }) {
                        Text(if (saved) "取消关注" else "关注主播", color = accent)
                    }
                } else LinearProgressIndicator(Modifier.fillMaxWidth(), color = accent)
                if (catalog.page.section == Section.HISTORY) {
                    TextButton(onClick = { catalog.edit(room, null) }) {
                        Text("删除这条历史", color = Color(0xFFFF98A5))
                    }
                }
            }
        },
        confirmButton = { TextButton(onClick = catalog::dismissMenu) { Text("关闭", color = muted) } },
    )
}
