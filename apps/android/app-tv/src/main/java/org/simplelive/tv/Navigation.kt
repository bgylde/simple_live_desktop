package org.simplelive.tv

import uniffi.simple_live_ffi.RoomInfo
import kotlin.math.abs

internal enum class Tab(val label: String) {
    FOLLOW("关注"), HOME("推荐"), CATEGORY("分类"), HISTORY("历史"), SYNC("同步"), SEARCH("搜索"), OPTIONS("设置")
}

/** 优先选刷新前仍在视口内的邻居，距离相同时沿列表顺序向后。 */
internal fun neighborKeys(keys: List<String>, index: Int, visible: IntRange = IntRange.EMPTY): List<String> {
    if (index !in keys.indices) return emptyList()
    return keys.indices.filter { it != index }
        .sortedWith(compareBy<Int> { it !in visible }.thenBy { abs(it - index) }.thenByDescending { it })
        .map(keys::get)
}

internal fun restoreIndex(keys: List<String>, key: String?, previous: Int, neighbors: List<String> = emptyList()): Int {
    if (keys.isEmpty()) return -1
    val same = keys.indexOf(key)
    if (same >= 0) return same
    for (candidate in neighbors) {
        val position = keys.indexOf(candidate)
        if (position >= 0) return position
    }
    return previous.coerceIn(keys.indices)
}

/** 一次连续选台只按站点和房间号定位一次。后续连发按原快照移动，不重复遍历所有关注。 */
internal class ChannelSelection(rows: List<RoomInfo>, current: RoomInfo?) {
    private val snapshot = rows.toList()
    private var index = if (current == null) -1 else snapshot.indexOfFirst {
        it.site == current.site && it.id == current.id
    }

    fun move(delta: Int): RoomInfo? {
        if (snapshot.isEmpty()) return null
        index = when {
            index >= 0 -> Math.floorMod(index + delta, snapshot.size)
            delta > 0 -> 0
            else -> snapshot.lastIndex
        }
        return snapshot[index]
    }
}

/** 系统长按事件、超时任务和松键只允许一个消费对应的按下事件。 */
internal class ConfirmPress {
    private var pressed: Int? = null

    fun begin(code: Int) { pressed = code }
    fun cancel() { pressed = null }

    fun consume(code: Int? = pressed): Boolean {
        if (code == null || code != pressed) return false
        cancel()
        return true
    }
}
