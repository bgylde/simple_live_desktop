package org.simplelive.tv

import org.simplelive.bridge.Library
import org.simplelive.bridge.LiveStatus
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.CategoryInfo
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.RoomPage

internal data class SectionGroup(val name: String, val items: List<CategoryInfo>)

internal fun categoryGroups(rows: List<CategoryInfo>) = rows
    .groupBy { it.parentId to it.parentName }
    .map { (parent, items) ->
        SectionGroup(parent.second.ifBlank { "其他分区" }, items.distinctBy { it.id })
    }

internal fun directoryInput(value: String, direct: Boolean): String? {
    val text = value.trim()
    if (text.isEmpty()) return null
    if (direct && text.any { it.isWhitespace() || it.isISOControl() || it in ":/?#\\" }) return null
    return text
}

internal data class DirectoryQuery(
    val tab: Tab, val site: String, val number: Int, val category: CategoryInfo?, val keyword: String,
)

internal class DirectoryPage(val number: Int, val data: RoomPage)

/** 只在数据源和遥控器快速移动时使用批次边界，列表始终从第一条连续展示。 */
internal class DirectoryFeed {
    private val keys = HashSet<String>()
    private val starts = mutableListOf<Int>()
    var rows: List<RoomInfo> = emptyList()
        private set
    val number get() = starts.size
    var hasMore = false
        private set

    fun append(page: DirectoryPage): List<RoomInfo> {
        val fresh = if (page.number == number + 1) page.data.rooms.filter { keys.add(it.key) } else emptyList()
        // 站点有时重复返回最后一批，或者本地库在加载间隙发生了删除。
        hasMore = fresh.isNotEmpty() && page.data.hasMore
        if (fresh.isNotEmpty()) {
            starts += rows.size
            rows = rows + fresh
        }
        return fresh
    }

    fun updateStatus(changed: List<RoomInfo>) {
        val updates = changed.associateBy { it.key }
        rows = rows.map { updates[it.key] ?: it }
    }

    fun batch(key: String?): Int {
        val index = rows.indexOfFirst { it.key == key }
        return starts.indexOfLast { it <= index }.coerceAtLeast(0) + 1
    }

    fun firstInBatch(number: Int, site: String?): String? {
        val start = starts.getOrNull(number - 1) ?: return null
        val end = starts.getOrNull(number) ?: rows.size
        return rows.subList(start, end).firstOrNull { site == null || it.site == site }?.key
    }
}

/**
 * 本地库请求超出范围时返回最后一个有效页。绑定只提供 hasMore，末页需核对前一页。
 * 批量删除后可能跳过多页，用二分查找确定页号，避免将整个库读入内存。
 */
internal fun storedPage(number: Int, read: (Int) -> RoomPage): DirectoryPage {
    val result = read(number)
    if (result.rooms.isEmpty()) return DirectoryPage(1, result)
    if (number == 1 || result.hasMore || read(number - 1).hasMore) return DirectoryPage(number, result)
    var low = 1
    var high = number - 1
    while (low < high) {
        val mid = low + (high - low) / 2
        if (read(mid).hasMore) low = mid + 1 else high = mid
    }
    return DirectoryPage(low, result)
}

/** 目录与播放各自拥有请求槽。列表的取消、分批查状态和本地写入互不占用播放器资源。 */
internal interface DirectorySource {
    var site: String
    fun cancel()
    fun page(query: DirectoryQuery, failed: (Throwable) -> Unit, done: (DirectoryPage) -> Unit)
    fun categories(site: String, failed: (Throwable) -> Unit, done: (List<CategoryInfo>) -> Unit)
    fun status(rows: List<RoomInfo>, failed: (Throwable) -> Unit, changed: (List<RoomInfo>) -> Unit)
    fun followed(room: RoomInfo, done: (Boolean) -> Unit)
    fun follow(room: RoomInfo, enabled: Boolean, done: () -> Unit)
    fun forget(room: RoomInfo, done: () -> Unit)
}

internal class LiveDirectory(
    private val library: () -> Library,
    private val preferences: () -> Preferences,
) : DirectorySource {
    private val catalog = RequestSlot()
    private val liveStatus = LiveStatus()
    override var site: String
        get() = preferences().site
        set(value) { preferences().site = value }

    override fun cancel() {
        catalog.cancel()
        liveStatus.cancel()
    }

    override fun page(query: DirectoryQuery, failed: (Throwable) -> Unit, done: (DirectoryPage) -> Unit) {
        val number = query.number
        if (query.tab == Tab.FOLLOW || query.tab == Tab.HISTORY) {
            library().run({ db -> storedPage(number) { db.rooms(query.tab == Tab.HISTORY, it) } }, failed, done = done)
            return
        }
        catalog.run({ request ->
            when (query.tab) {
                Tab.CATEGORY -> request.categoryRooms(query.site, checkNotNull(query.category), number)
                Tab.SEARCH -> request.search(query.site, query.keyword, number)
                else -> request.recommend(query.site, number)
            }
        }, failed) { done(DirectoryPage(number, it)) }
    }

    override fun categories(site: String, failed: (Throwable) -> Unit, done: (List<CategoryInfo>) -> Unit) {
        catalog.run({ it.categories(site) }, failed, done = done)
    }

    override fun status(rows: List<RoomInfo>, failed: (Throwable) -> Unit, changed: (List<RoomInfo>) -> Unit) {
        liveStatus.append(rows, failed, changed)
    }

    override fun followed(room: RoomInfo, done: (Boolean) -> Unit) {
        library().run({ it.followed(room.site, room.id) }, done = done)
    }

    override fun follow(room: RoomInfo, enabled: Boolean, done: () -> Unit) {
        library().run({ it.follow(room, enabled) }) { done() }
    }

    override fun forget(room: RoomInfo, done: () -> Unit) {
        library().run({ it.forget(room.site, room.id) }) { done() }
    }
}
