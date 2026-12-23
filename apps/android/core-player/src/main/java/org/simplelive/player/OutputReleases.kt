package org.simplelive.player

import java.util.WeakHashMap

/** 仅记录已要求退出的线程，不持有播放器，也不让同时使用的实例互相等待。 */
internal class OutputReleases {
    enum class State { READY, WAITING, TIMEOUT }

    private data class Pending(val at: Long, val control: Boolean)
    private val retiring = WeakHashMap<Thread, Pending>()

    @Synchronized fun track(worker: Thread, nowMs: Long, control: Boolean = false) {
        if (worker.isAlive) retiring[worker] = Pending(nowMs, control)
    }

    @Synchronized fun publishRemaining() {
        for ((worker, entry) in retiring) shared.track(worker, entry.at, entry.control)
    }

    @Synchronized fun state(startMs: Long, nowMs: Long): State {
        // 控制线程退出前可能发现 Media3 的播放线程尚未退出，因此等待期间也要接收新记录。
        // 驱动卡死时本次明确失败。旧线程仍未退出时，手动重试也不抢占旧输出。
        var first = startMs
        var pending = false
        val iterator = retiring.iterator()
        while (iterator.hasNext()) {
            val (worker, entry) = iterator.next()
            if (!worker.isAlive) iterator.remove()
            else {
                first = minOf(first, entry.at)
                pending = true
            }
        }
        if (!pending) return State.READY
        return if (nowMs - first >= LIMIT_MS) State.TIMEOUT else State.WAITING
    }

    /** 仅调试包超时后采样一次。锁外检查最早退出的线程，不保留线程、栈、类名或异常内容。 */
    fun timeoutSummary(startMs: Long, nowMs: Long): String {
        val pending = synchronized(this) {
            retiring.entries.mapNotNull { (worker, info) -> if (worker.isAlive) worker to info else null }
        }
        val controls = pending.count { it.second.control }
        val oldest = pending.minByOrNull { it.second.at }
        val since = oldest?.second?.at?.let { nowMs - it } ?: 0L
        val position = oldest?.first?.let(::location) ?: "已退出"
        return "退出等待 ${nowMs - startMs}ms 最久 ${since}ms 控制 $controls 播放 ${pending.size - controls} 位置 $position"
    }

    private fun location(worker: Thread): String {
        val stack = try { worker.stackTrace } catch (_: SecurityException) { return "未知" }
        val codec = stack.firstOrNull { it.className == "android.media.MediaCodec" }
        return when {
            codec != null -> when (codec.methodName) {
                "native_setup", "<init>", "createByCodecName", "createDecoderByType" -> "解码器创建"
                "native_configure", "configure", "native_start", "start" -> "解码器配置"
                "native_release", "release", "native_stop", "stop", "native_flush", "flush" -> "解码器释放"
                else -> "解码器调用"
            }
            stack.any { it.className == "android.media.AudioTrack" } -> "音轨调用"
            stack.any { it.className.startsWith("androidx.media3.") && it.methodName == "release" } -> "播放器释放"
            stack.any { it.className == "android.os.MessageQueue" } -> "消息队列"
            else -> "未知"
        }
    }

    companion object {
        private const val LIMIT_MS = 3_000L
        val shared = OutputReleases()
    }
}
