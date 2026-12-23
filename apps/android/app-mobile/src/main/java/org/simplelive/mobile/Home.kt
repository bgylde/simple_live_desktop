package org.simplelive.mobile

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Image
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Search
import androidx.compose.material.icons.outlined.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.launch
import org.simplelive.android.Exchange
import org.simplelive.android.WebDav
import uniffi.simple_live_ffi.CategoryInfo

internal val platforms = linkedMapOf(
    "bilibili" to ("哔哩哔哩" to R.drawable.bilibili),
    "douyu" to ("斗鱼" to R.drawable.douyu),
    "huya" to ("虎牙" to R.drawable.huya),
    "douyin" to ("抖音" to R.drawable.douyin),
)

internal val navigationIcons = mapOf(
    "recommend" to Icons.Outlined.Home,
    "follow" to Icons.Outlined.FavoriteBorder,
    "category" to Icons.Outlined.Apps,
    "user" to Icons.Outlined.PersonOutline,
)

private sealed interface Detail {
    class Search(val state: SearchState) : Detail
    class Links(val text: String) : Detail
    class Category(val feed: DirectoryFeed) : Detail
    data object History : Detail
}

/** 页面退到后台或进入房间时只留下目录数据和滚动位置，取消请求并释放封面。 */
@Composable
internal fun Home(
    app: MobileApp, exchange: Exchange, dav: WebDav,
    sharedText: String?, consumed: () -> Unit,
) {
    val prefs = LocalAppearance.current
    val tabs = prefs.homeOrder
    var section by rememberSaveable { mutableStateOf(tabs.first()) }
    val recommended = remember { SiteShelf() }
    val categories = remember { SiteShelf(categories = true) }
    val pages = rememberSaveableStateHolder()
    var followReselect by remember { mutableIntStateOf(0) }
    var detail by remember { mutableStateOf<Detail?>(null) }
    if (app.session != null) return

    LaunchedEffect(sharedText) {
        if (sharedText != null) {
            detail = Detail.Links(sharedText)
            consumed()
        }
    }
    fun back() { detail = null }
    fun search(site: String) { detail = Detail.Search(SearchState(site)) }
    fun openCategory(site: String, item: CategoryInfo) {
        detail = Detail.Category(DirectoryFeed(site, category = item))
    }
    fun select(target: String) {
        if (target == section && detail == null) {
            when (target) {
                "recommend" -> recommended.reselect()
                "category" -> categories.reselect()
                "follow" -> followReselect++
            }
        }
        back()
        section = target
    }

    BackHandler(enabled = section != tabs.first() && detail == null) { section = tabs.first() }
    AdaptiveDirectory(
        detailOpen = detail != null,
        main = { expanded ->
            Navigation(tabs, section, ::select, expanded) {
                pages.SaveableStateProvider(section) {
                    when (section) {
                        "recommend" -> DirectoryPager(app, recommended, ::search, ::openCategory)
                        "category" -> DirectoryPager(app, categories, null, ::openCategory)
                        "follow" -> FavoritesScreen(app, {
                            detail = Detail.Search(SearchState(prefs.siteOrder.first(), initialAnchors = true))
                        }, reselect = followReselect)
                        "user" -> MineScreen(app, { detail = Detail.History }, { detail = Detail.Links("") },
                            exchange, dav)
                    }
                }
            }
        },
        companion = {
            // 有分隔铰链时两块屏幕各自滚动。个人页面不主动发起额外的站点查询。
            when (section) {
                "recommend" -> DirectoryPager(app, categories, null, ::openCategory)
                "category" -> DirectoryPager(app, recommended, ::search, ::openCategory)
                else -> SearchScreen(app, remember { SearchState(prefs.siteOrder.first()) }, null)
            }
        },
        detail = {
            BackHandler { back() }
            when (val current = detail) {
                is Detail.Category -> Column(Modifier.fillMaxSize()) {
                    DetailHeader(current.feed.category!!.name, ::back)
                    DirectoryContent(app, current.feed, true, ::openCategory)
                }
                is Detail.Search -> SearchScreen(app, current.state, ::back)
                is Detail.Links -> key(current) { LinkTools(app, current.text, ::back) }
                Detail.History -> pages.SaveableStateProvider("history") { HistoryScreen(app, ::back) }
                null -> Unit
            }
        },
    )
}

@Composable
internal fun DetailHeader(title: String, back: () -> Unit) {
    Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = back) { Icon(Icons.AutoMirrored.Filled.ArrowBack, "返回") }
        Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
private fun Navigation(
    tabs: List<String>, selected: String, choose: (String) -> Unit, expanded: Boolean,
    content: @Composable () -> Unit,
) {
    BoxWithConstraints(Modifier.fillMaxSize()) {
        val rail = maxWidth >= 600.dp || ((expanded || maxWidth > maxHeight) && maxWidth >= 420.dp)
        val labels = maxHeight >= 440.dp
        Row(Modifier.fillMaxSize()) {
            if (rail) {
                NavigationRail(windowInsets = WindowInsets(0)) {
                    Column(Modifier.verticalScroll(rememberScrollState()).padding(vertical = 6.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                        verticalArrangement = Arrangement.spacedBy(if (labels) 12.dp else 2.dp)) {
                        tabs.forEach { tab ->
                            NavigationRailItem(
                                selected = selected == tab, onClick = { choose(tab) },
                                icon = { Icon(navigationIcons.getValue(tab), if (labels) null else pageLabels[tab]) },
                                label = if (labels) ({ Text(pageLabels.getValue(tab)) }) else null,
                            )
                        }
                    }
                }
                VerticalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .55f))
            }
            Column(Modifier.weight(1f)) {
                Box(Modifier.fillMaxWidth().weight(1f)) { content() }
                if (!rail) {
                    NavigationBar(Modifier.height(60.dp), windowInsets = WindowInsets(0)) {
                        tabs.forEach { tab ->
                            NavigationBarItem(
                                selected = selected == tab, onClick = { choose(tab) },
                                icon = { Icon(navigationIcons.getValue(tab), pageLabels.getValue(tab)) },
                            )
                        }
                    }
                }
            }
        }
    }
}

internal class SiteShelf(
    val categories: Boolean = false, initial: String? = null,
    private val query: String = "", private val anchors: Boolean = false,
) {
    var selected by mutableStateOf(initial)
    private val feeds = mutableMapOf<String, DirectoryFeed>()

    fun feed(site: String) = feeds.getOrPut(site) {
        DirectoryFeed(site, categories = categories, query = query, anchors = anchors)
    }

    fun reselect() { feeds[selected]?.reselect() }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun DirectoryPager(
    app: MobileApp,
    shelf: SiteShelf,
    search: ((String) -> Unit)?,
    category: (String, CategoryInfo) -> Unit,
    showResults: Boolean = true,
    empty: @Composable () -> Unit = {},
) {
    val sites = LocalAppearance.current.siteOrder
    val scope = rememberCoroutineScope()
    key(shelf, sites) {
        val pager = rememberPagerState(sites.indexOf(shelf.selected).coerceAtLeast(0)) { sites.size }
        val active = sites[pager.currentPage]
        SideEffect { shelf.selected = active }
        Column(Modifier.fillMaxSize()) {
            Row(Modifier.fillMaxWidth().heightIn(min = 52.dp), verticalAlignment = Alignment.CenterVertically) {
                BoxWithConstraints(Modifier.weight(1f), contentAlignment = Alignment.Center) {
                    val compact = maxWidth < 406.dp
                    val scale = LocalDensity.current.fontScale
                    val short = compact && maxWidth < (36.dp + 56.dp * scale) * sites.size
                    val tabs: @Composable () -> Unit = {
                        sites.forEachIndexed { index, site ->
                            val (name, logo) = platforms.getValue(site)
                            Tab(selected = pager.currentPage == index,
                                unselectedContentColor = MaterialTheme.colorScheme.onSurfaceVariant,
                                onClick = {
                                    if (index == pager.currentPage) shelf.reselect()
                                    else scope.launch { pager.animateScrollToPage(index) }
                                }) {
                                Row(Modifier.heightIn(min = 48.dp).padding(horizontal = if (compact) 5.dp else 14.dp),
                                    verticalAlignment = Alignment.CenterVertically) {
                                    Image(painterResource(logo), null, Modifier.size(if (compact) 21.dp else 23.dp))
                                    Spacer(Modifier.width(if (compact) 4.dp else 7.dp))
                                    Text(if (short && site == "bilibili") "B站" else name,
                                        style = MaterialTheme.typography.titleSmall, maxLines = 1)
                                }
                            }
                        }
                    }
                    val tabWidth = if (compact) 36.dp else 58.dp
                    val labelWidth = if (short) 28.dp else 56.dp
                    if (maxWidth >= (tabWidth + labelWidth * scale) * sites.size) {
                        PrimaryTabRow(selectedTabIndex = pager.currentPage,
                            modifier = Modifier.widthIn(max = (62.dp + 56.dp * scale) * sites.size),
                            divider = {}, tabs = tabs)
                    } else {
                        PrimaryScrollableTabRow(selectedTabIndex = pager.currentPage, edgePadding = 4.dp,
                            divider = {}, tabs = tabs)
                    }
                }
                if (search != null) IconButton(onClick = { search(active) }) { Icon(Icons.Default.Search, "搜索") }
            }
            HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant.copy(alpha = .45f))
            // 搜索尚未提交时也要挂载 Pager，否则点击平台标签会一直等待首次布局。
            HorizontalPager(pager, Modifier.fillMaxWidth().weight(1f), key = { sites[it] }) { index ->
                if (showResults) DirectoryContent(app, shelf.feed(sites[index]), pager.settledPage == index, category)
                else Column(Modifier.fillMaxSize()) { empty() }
            }
        }
    }
}
