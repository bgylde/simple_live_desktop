package org.simplelive.tv

import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.RoomInfo

private const val STATUS_BATCH = 4

internal data class ChannelStatus(val live: Set<String>, val stop: Boolean = false)

/** 单项失效不影响下一项。限流立即停止，整批网络故障时也不再遍历余下的关注。 */
internal fun checkChannels(rows: List<RoomInfo>, live: (RoomInfo) -> Boolean): ChannelStatus {
    val confirmed = mutableSetOf<String>()
    var unreachable = 0
    for (room in rows) {
        try {
            if (live(room)) confirmed += room.key
        } catch (error: LiveException) {
            when (error) {
                is LiveException.Cancelled -> throw error
                is LiveException.RateLimited -> return ChannelStatus(confirmed, stop = true)
                is LiveException.Network, is LiveException.Timeout -> unreachable++
                else -> Unit
            }
        }
    }
    return ChannelStatus(confirmed, stop = unreachable == STATUS_BATCH)
}

/** 读取和查询都异步交回主线程。null 表示失败，保留已确认的结果并停止这一轮。 */
internal interface ChannelSource {
    fun read(number: Int, done: (DirectoryPage?) -> Unit)
    fun check(rows: List<RoomInfo>, done: (ChannelStatus?) -> Unit)
    fun cancel()
}

internal class SavedChannels(
    private val library: Library,
    private val slot: RequestSlot = RequestSlot(),
) : ChannelSource {
    @Volatile private var revision = 0L

    override fun read(number: Int, done: (DirectoryPage?) -> Unit) {
        val current = revision
        library.run({ db ->
            if (revision != current) null else storedPage(number) { db.rooms(false, it) }
        }, failed = { done(null) }, done = done)
    }

    override fun check(rows: List<RoomInfo>, done: (ChannelStatus?) -> Unit) {
        slot.run({ request -> checkChannels(rows) { request.liveStatus(it.site, it.id) } },
            failed = { done(null) }, done = done)
    }

    override fun cancel() {
        revision++
        slot.cancel()
    }
}

/** 先查观看前所在的关注页，再顺序查到末页并绕回第一页。显示顺序始终与本地库一致。 */
internal class FavoriteChannels(
    private val source: ChannelSource,
    private val changed: (List<RoomInfo>) -> Unit,
) {
    private var token = 0L
    private var paused = false
    private var pending: ((Long) -> Unit)? = null

    fun refresh(number: Int, known: Set<String>, paused: Boolean = false, skip: String? = null) {
        cancel()
        this.paused = paused
        changed(emptyList())
        Scan(known, skip).page(number)
    }

    fun cancel() {
        token++
        pending = null
        source.cancel()
    }

    // 选台时优先把请求资源让给播放器。松手后只重做中断的那一批，不从第一页重新扫描。
    fun pause() {
        if (paused) return
        paused = true
        token++
        source.cancel()
    }

    fun resume() {
        if (!paused) return
        paused = false
        pending?.invoke(++token)
    }

    private fun submit(task: (Long) -> Unit) {
        pending = task
        if (!paused) task(++token)
    }

    private inner class Scan(private val known: Set<String>, private val skip: String?) {
        private var first = 0
        private val seen = HashSet<String>()
        private val live = sortedMapOf<Int, List<RoomInfo>>()

        fun page(number: Int) = submit { expected ->
            source.read(number) { result ->
                if (token != expected) return@read
                if (result == null || result.data.rooms.isEmpty()) cancel() else inspect(result)
            }
        }

        private fun inspect(result: DirectoryPage) {
            val number = result.number
            if (first == 0) first = number
            val rows = result.data.rooms.filter { seen.add(it.key) }
            // 仅含待跳过房间的末页仍要绕回第一页，不能视为空库。
            val candidates = rows.filterNot { it.key == skip }
            val confirmed = candidates.filter { it.key in known }.mapTo(HashSet()) { it.key }
            fun publish() {
                live[number] = candidates.filter { it.key in confirmed }.map { it.copy(live = true) }
                changed(live.values.flatten())
            }
            if (confirmed.isNotEmpty()) publish()
            val groups = candidates.filterNot { it.key in known }.chunked(STATUS_BATCH)
            fun next(index: Int) {
                if (index == groups.size) {
                    when {
                        number == first - 1 || rows.isEmpty() -> cancel()
                        result.data.hasMore -> page(number + 1)
                        number >= first && first > 1 -> page(1)
                        else -> cancel()
                    }
                    return
                }
                submit { expected ->
                    source.check(groups[index]) { status ->
                        if (token != expected) return@check
                        if (status != null && confirmed.addAll(status.live)) publish()
                        if (status == null || status.stop) cancel() else next(index + 1)
                    }
                }
            }
            next(0)
        }
    }
}
