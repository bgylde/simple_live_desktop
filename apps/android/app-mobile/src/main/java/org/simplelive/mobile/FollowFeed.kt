package org.simplelive.mobile

import android.content.Context
import android.content.SharedPreferences
import android.os.SystemClock
import androidx.compose.runtime.*
import androidx.lifecycle.compose.LifecycleStartEffect
import kotlinx.coroutines.*
import org.json.JSONArray
import org.json.JSONObject
import org.simplelive.android.publicMessage
import org.simplelive.bridge.Library
import uniffi.simple_live_ffi.CardCover
import uniffi.simple_live_ffi.Collection as Kind
import uniffi.simple_live_ffi.FollowStatus
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest
import java.util.WeakHashMap

internal const val MAX_FOLLOW_WORKERS = 20
internal fun followWorkerLimit(count: Int, cores: Int = Runtime.getRuntime().availableProcessors()) =
    if (count in 1..MAX_FOLLOW_WORKERS) count else cores.coerceIn(1, 4)
internal val automaticFollowWorkers get() = followWorkerLimit(0)
internal val MobileApp.followPreferences get() = getSharedPreferences("follow", Context.MODE_PRIVATE)

/** 分栏下另一侧的搜索结果也可以直接修改关注。 */
internal object LibraryUpdates {
    var revision by mutableIntStateOf(0)
}

internal data class FollowTag(val id: String, val name: String, val members: Set<String> = emptySet())

internal val RoomInfo.memberId get() = "${site}_$id"

internal fun liveDuration(started: Long?, now: Long): String? {
    if (started == null || started <= 0 || started > now) return null
    val minutes = (now - started) / 60
    return buildString {
        append("开播了")
        if (minutes == 0L) append("不足1分钟")
        if (minutes >= 60L) append("${minutes / 60}小时")
        if (minutes % 60 != 0L) append("${minutes % 60}分钟")
    }
}

private class TagSnapshot(val bytes: ByteArray = "[]".toByteArray()) {
    val groups: List<FollowTag>
    val names: Map<String, String>

    init {
        val array = JSONArray(bytes.decodeToString())
        groups = List(array.length()) { i ->
            val row = array.getJSONObject(i)
            val ids = row.getJSONArray("userId")
            FollowTag(row.getString("id"), row.getString("tag"), buildSet {
                repeat(ids.length()) { add(ids.getString(it)) }
            })
        }
        names = buildMap {
            for (group in groups) for (id in group.members) put(id, group.name)
        }
    }
}

private fun List<FollowTag>.encode() = JSONArray(map { group ->
    JSONObject().put("id", group.id).put("tag", group.name).put("userId", JSONArray(group.members))
}).toString().toByteArray()

private fun LiveLibrary.favorites() = buildList {
    var page = 1
    do {
        val result = rooms(false, page++)
        addAll(result.rooms)
    } while (result.hasMore)
}

// 在主线程逐条记录结果。快速进房或切页会取消尚未完成的请求，已完成的房间无须重查。
internal const val DEFAULT_FOLLOW_REFRESH_MINUTES = 10
private const val RATE_LIMIT_REUSE_MS = 60_000L
private data class RecentStatus(val status: FollowStatus, val updatedAt: Long)

internal fun followAutoUpdateIntervalMs(enabled: Boolean, minutes: Int): Long? =
    if (enabled) minutes.coerceIn(1, 1439) * 60_000L else null

/** 自动更新关闭时切回前台沿用已有状态，仅手动刷新或未查过时查询；开启时在设定间隔内复用。 */
internal fun shouldReuseFollowStatus(updatedAtMs: Long, nowMs: Long, autoUpdateIntervalMs: Long?): Boolean {
    if (autoUpdateIntervalMs == null) return true
    val age = nowMs - updatedAtMs
    return age in 0 until autoUpdateIntervalMs
}

/** 计算距下一次自动更新的剩余等待时长，后台切回且缓存未过期时按剩余时间继续计时。 */
internal fun nextFollowAutoUpdateDelayMs(
    oldestUpdatedAtMs: Long?, nowMs: Long, intervalMs: Long, limitedUntilMs: Long = 0L,
): Long {
    val elapsed = oldestUpdatedAtMs?.let { nowMs - it } ?: 0L
    val delayMs = (intervalMs - elapsed).coerceIn(1_000L, intervalMs)
    return maxOf(delayMs, limitedUntilMs - nowMs)
}
private class RecentFollows {
    val rows = mutableMapOf<String, RecentStatus>()
    var limitedUntil = 0L
}
private val recentByLibrary = WeakHashMap<Library, RecentFollows>()

/** 一个页面拥有一组请求，切到后台或离开页面即撤销。未查到的房间不能当作未开播。 */
internal class FollowFeed(
    private val app: MobileApp,
    private val scope: CoroutineScope,
    val library: Library,
    private val preferences: SharedPreferences,
    private val lookup: (SiteRequest, RoomInfo) -> FollowStatus,
) {
    private val recent = recentByLibrary.getOrPut(library) { RecentFollows() }
    private val readers = mutableSetOf<SiteRequest>()
    private var workers: Job? = null
    private var generation = 0L
    private var snapshot by mutableStateOf(TagSnapshot())
    private val results = mutableStateMapOf<String, FollowStatus?>()
    private val cardCovers = mutableStateMapOf<String, CardCover>()
    private var now by mutableLongStateOf(System.currentTimeMillis() / 1000)
    private var rooms by mutableStateOf<List<RoomInfo>>(emptyList())
    private var byMember by mutableStateOf<Map<String, RoomInfo>>(emptyMap())
    var active by mutableStateOf(false)
        private set
    var loading by mutableStateOf(false)
        private set
    var refreshing by mutableStateOf(false)
        private set
    var saving by mutableStateOf(false)
        private set
    var error by mutableStateOf<String?>(null)
        private set
    val tags get() = snapshot.groups
    val size get() = rooms.size

    fun status(room: RoomInfo) = results[room.key]?.live
    fun previewTitle(room: RoomInfo) = results[room.key]?.title?.takeIf { it.isNotBlank() }
    fun previewCover(room: RoomInfo) = results[room.key]?.cover?.takeIf { it.isNotBlank() }
    fun previewOnline(room: RoomInfo) = results[room.key]?.online?.takeIf { status(room) == true && it > 0L }
    fun previewCardCover(room: RoomInfo) = cardCovers[room.key]
    fun tick() { now = System.currentTimeMillis() / 1000 }

    fun duration(room: RoomInfo): String? {
        val state = results[room.key]?.takeIf { it.live } ?: return null
        return liveDuration(state.startedAt, now)
    }

    fun tagName(room: RoomInfo) = snapshot.names[room.memberId]

    fun filtered(filter: String, query: String): List<RoomInfo> {
        val group = tags.firstOrNull { filter == "tag/${it.id}" }
        val source = group?.members?.mapNotNull { byMember[it] }?.sortedByDescending(::status) ?: rooms
        return source.filter { row ->
            val matches = when (filter) {
                "live" -> status(row) == true
                "offline" -> status(row) == false
                else -> true
            }
            matches && (query.isBlank() || row.matchesSearch(query))
        }
    }

    private fun cancel() {
        generation++
        workers?.cancel()
        workers = null
        readers.toList().forEach { it.cancel() }
        loading = false
        refreshing = false
    }

    fun start() {
        active = true
        load(reuseRecent = true)
    }

    fun stop() {
        active = false
        cancel()
        cardCovers.values.forEach { it.close() }
        cardCovers.clear()
    }

    fun load() = load(reuseRecent = false)

    private fun autoUpdateIntervalMs(): Long? = followAutoUpdateIntervalMs(
        preferences.getBoolean("autoUpdateFollowEnable", true),
        preferences.getInt("autoUpdateFollowDuration", DEFAULT_FOLLOW_REFRESH_MINUTES),
    )

    internal fun nextAutoUpdateDelayMs(nowMs: Long = SystemClock.elapsedRealtime()): Long? {
        val intervalMs = autoUpdateIntervalMs() ?: return null
        val oldestUpdatedAt = rooms.mapNotNull { recent.rows[it.memberId]?.updatedAt }.minOrNull()
        return nextFollowAutoUpdateDelayMs(oldestUpdatedAt, nowMs, intervalMs, recent.limitedUntil)
    }

    private fun load(reuseRecent: Boolean) {
        if (!active) return
        cancel()
        val token = generation
        error = null
        loading = true
        refreshing = rooms.isNotEmpty()
        library.run({ db ->
            db.favorites() to TagSnapshot(db.exportList(Kind.TAGS))
        }, {
            if (generation == token) {
                loading = false
                refreshing = false
                error = it.publicMessage()
            }
        }) { (rows, tags) ->
            if (generation != token) return@run
            refreshing = false
            byMember = rows.associateBy { it.memberId }
            snapshot = tags
            val time = SystemClock.elapsedRealtime()
            recent.rows.keys.retainAll(byMember.keys)
            results.clear()
            val intervalMs = autoUpdateIntervalMs()
            if (reuseRecent) for (row in rows) {
                val cached = recent.rows[row.memberId] ?: continue
                if (shouldReuseFollowStatus(cached.updatedAt, time, intervalMs)) results[row.key] = cached.status
            }
            rooms = rows.sortedByDescending(::status)
            if (reuseRecent && time < recent.limitedUntil && rows.isNotEmpty()) {
                error = LiveException.RateLimited().publicMessage()
                loading = false
                return@run
            }
            recent.limitedUntil = 0L
            refreshStatus(rows.filter { !results.containsKey(it.key) })
        }
    }

    private fun refreshStatus(rows: List<RoomInfo>) {
        if (rows.isEmpty()) {
            loading = false
            return
        }
        // 按平台轮转，不把大量关注一次性排进目录和播放器共用的请求队列。
        val queues = rows.groupBy { it.site }.values.map { ArrayDeque(it) }
        var cursor = 0
        fun take(): RoomInfo? {
            repeat(queues.size) {
                queues[cursor++ % queues.size].removeFirstOrNull()?.let { return it }
            }
            return null
        }
        val limit = followWorkerLimit(preferences.getInt("updateFollowThreadCount", 0))
        workers = scope.launch {
            var firstFailure: String? = null
            coroutineScope {
                repeat(minOf(limit, rows.size)) {
                    launch worker@{
                        // 请求句柄仅由主线程管理。取消同时通知 Rust，阻塞的联网调用始终留在 IO 线程。
                        val reader = SiteRequest()
                        readers.add(reader)
                        try {
                            while (isActive) {
                                val row = take() ?: break
                                val (value, cover) = try {
                                    withContext(Dispatchers.IO) {
                                        val st = lookup(reader, row)
                                        val temp = if (row.site == "douyin") runCatching { reader.takeCardCover(row.id) }.getOrNull() else null
                                        st to temp
                                    }
                                } catch (failure: LiveException) {
                                    ensureActive()
                                    when (failure) {
                                        is LiveException.RateLimited -> {
                                            recent.limitedUntil = SystemClock.elapsedRealtime() + RATE_LIMIT_REUSE_MS
                                            error = failure.publicMessage()
                                            this@FollowFeed.cancel()
                                            return@worker
                                        }
                                        is LiveException.Offline -> FollowStatus(false, null, null, null, null) to null
                                        else -> {
                                            if (firstFailure == null) firstFailure = failure.publicMessage()
                                            null to null
                                        }
                                    }
                                }
                                ensureActive()
                                results[row.key] = value
                                cardCovers.remove(row.key)?.close()
                                if (cover != null) cardCovers[row.key] = cover
                                if (value == null) recent.rows.remove(row.memberId)
                                else recent.rows[row.memberId] = RecentStatus(value, SystemClock.elapsedRealtime())
                            }
                        } finally {
                            readers.remove(reader)
                            reader.close()
                        }
                    }
                }
            }
            if (results.values.all { it == null }) error = firstFailure
            rooms = rooms.sortedByDescending(::status)
            loading = false
        }
    }

    fun remove(room: RoomInfo) {
        edit { db -> db.follow(room, false) }
    }

    fun save(next: List<FollowTag>) {
        val expected = snapshot.bytes
        edit { db -> db.saveFavoriteTags(expected, next.encode()) }
    }

    private fun edit(work: (LiveLibrary) -> Unit) {
        if (saving || !active) return
        saving = true
        library.run({ db ->
            work(db)
            db.favorites() to TagSnapshot(db.exportList(Kind.TAGS))
        }, {
            saving = false
            app.notice(it.publicMessage())
            load()
        }) { (updated, tags) ->
            saving = false
            app.webDavAutoSync.scheduleAfterChange()
            snapshot = tags
            byMember = updated.associateBy { it.memberId }
            rooms = updated.sortedByDescending(::status)
        }
    }
}

internal fun RoomInfo.matchesSearch(query: String) =
    name.contains(query, ignoreCase = true) || id.contains(query, ignoreCase = true) ||
        title.contains(query, ignoreCase = true) || platforms[site]?.first?.contains(query) == true

@Composable
internal fun rememberFollowFeed(
    app: MobileApp, library: Library = app.library, preferences: SharedPreferences = app.followPreferences,
    lookup: (SiteRequest, RoomInfo) -> FollowStatus = { reader, room -> reader.followStatus(room.site, room.id) },
): FollowFeed {
    val scope = rememberCoroutineScope()
    val feed = remember(app, scope, library, preferences, lookup) {
        FollowFeed(app, scope, library, preferences, lookup)
    }
    LifecycleStartEffect(feed, LibraryUpdates.revision) {
        feed.start()
        onStopOrDispose { feed.stop() }
    }
    LaunchedEffect(feed, feed.active) {
        while (feed.active) {
            feed.tick()
            delay(60_000L)
        }
    }
    LaunchedEffect(feed, feed.active, feed.loading, feed.saving) {
        if (feed.active && !feed.loading && !feed.saving) {
            val delayMs = feed.nextAutoUpdateDelayMs() ?: return@LaunchedEffect
            delay(delayMs)
            feed.load()
        }
    }
    return feed
}
