package org.simplelive.danmaku

/** 只在调试页显式订阅时生成。窗口止于定时输入完成，不包含等待弹幕离场的时间。 */
class ReplayWindow internal constructor(
    val seed: Long,
    val rate: Int?,
    val seconds: Int,
    val fps: Int,
    val elapsedMs: Long,
    val processCpuMs: Long,
    val mainCpuMs: Long,
    val input: Long,
    val blocked: Long,
    val frameIntervals: Long,
    val deliveries: Long,
    val visiblePeak: Int,
    val visible: Int,
    val scheduled: Boolean,
    val summary: String,
    val layoutCounts: String,
)

/** 只保留按毫秒分桶的频数。上界之外单独报告，不把超长间隔当成上界值。 */
internal class Milliseconds {
    private val bins = IntArray(5002)
    var count = 0L
        private set

    fun record(ms: Long) {
        bins[ms.coerceIn(0L, bins.lastIndex.toLong()).toInt()]++
        count++
    }

    fun p95(): String {
        if (count == 0L) return "—"
        var rank = (count * 95 + 99) / 100
        for (i in 0 until bins.lastIndex) {
            rank -= bins[i]
            if (rank <= 0) return "${i}ms"
        }
        return ">5000ms"
    }
}

/** 一个试次持有一份报告。工作线程只更新输入与缓存，主线程统计投递和绘制。 */
internal class ReplayReport(private val enabled: Boolean, private val drained: () -> Unit) : ReplayProbe {
    @Volatile var total = 0L
        private set
    @Volatile private var cachePeak = 0
    var visiblePeak = 0
        private set
    private val frames = if (enabled) Milliseconds() else null
    private val batches = if (enabled) Milliseconds() else null
    val frameIntervals get() = frames?.count ?: 0L
    val deliveries get() = batches?.count ?: 0L
    private var ended = false

    override fun input(total: Long, cacheBytes: Int) {
        if (!enabled) return
        this.total = total
        cachePeak = maxOf(cachePeak, cacheBytes)
    }

    override fun delivered(waitMs: Long) {
        batches?.record(waitMs)
    }

    override fun drawn(intervalMs: Long, visible: Int) {
        if (visible == 0) {
            if (ended) drained()
        } else if (enabled) {
            visiblePeak = maxOf(visiblePeak, visible)
            if (intervalMs > 0) frames?.record(intervalMs)
        }
    }

    override fun finished() {
        ended = true
        drained()
    }

    fun summary(): String {
        if (frames == null || batches == null) return ""
        return "输入 $total  可见峰值 $visiblePeak  缓存峰值 ${cachePeak / 1024} KiB  " +
            "帧 P95 ${frames.p95()} (${frames.count})  等待 P95 ${batches.p95()} (${batches.count})"
    }
}
