package org.simplelive.danmaku

import kotlin.math.ceil

/** 使用垂直同步的单调时间戳决定是否重绘。非整数倍刷新率按时间轴交替跳过不同数量的帧。 */
internal class FrameCadence {
    private var periodNs = 0L
    private var deadlineNs = 0L
    private var everyVsync = false

    fun arm(frameNs: Long, fps: Int, syncToDisplay: Boolean = false) {
        // 跟屏时不按取整后的 Hz 推算下一帧，避免 119.88 等非整数刷新率累积偏差。
        everyVsync = syncToDisplay
        if (everyVsync) {
            periodNs = 0L
            return
        }
        val interval = 1_000_000_000L / fps
        if (periodNs == interval) return
        periodNs = interval
        deadlineNs = frameNs + interval
    }

    fun due(frameNs: Long): Boolean {
        if (everyVsync) return true
        // 首次绘制的 drawingTime 只精确到毫秒，允许少量时间量化误差。
        if (periodNs == 0L || frameNs + 1_000_000L < deadlineNs) return false
        deadlineNs += periodNs
        if (deadlineNs <= frameNs + 1_000_000L) deadlineNs = frameNs + periodNs
        return true
    }

    /** 预留半个刷新周期请求下一次垂直同步，最终始终由 due 检查真实帧时间。 */
    fun delayMs(nowNs: Long, refreshHz: Float): Long {
        if (everyVsync) return 0L
        val vsyncNs = (1_000_000_000.0 / refreshHz.coerceAtLeast(1f)).toLong()
        val remaining = deadlineNs - nowNs
        if (remaining <= vsyncNs + vsyncNs / 2) return 0L
        return (remaining - vsyncNs / 2) / 1_000_000L
    }

    fun reset() {
        everyVsync = false
        periodNs = 0L
    }
}

/** 同一运动时间轴供工作线程排版和主线程插值。调速时保留已走过的距离。 */
internal class MotionClock(
    private val origin: Long,
    val speed: Float,
    private val offset: Double = 0.0,
) {
    private fun motionMs(uptimeMs: Double) = offset + (uptimeMs - origin).coerceAtLeast(0.0) * speed

    // Rust 排版按毫秒工作，滚动插值和调速保留不足一毫秒的位移。
    fun now(uptime: Long): Long = motionMs(uptime.toDouble()).toLong()
    fun atFrame(frameNs: Long): Double = motionMs(frameNs / 1_000_000.0)

    fun atSpeed(uptime: Long, speed: Float) = MotionClock(uptime, speed, motionMs(uptime.toDouble()))

    fun delayFor(remaining: Long): Long =
        if (speed > 0f) ceil(remaining / speed.toDouble()).toLong().coerceAtLeast(1)
        else Long.MAX_VALUE
}

/** 第一个样本立即发出，之后按固定序号推导时间，避免累积定时器误差。 */
internal class ReplaySchedule(private val rate: Int?, seconds: Int = 0) {
    init {
        require(rate == null || rate in 1..1000)
        require(seconds in 0..3600)
    }

    private val limit = when {
        rate == null -> 1120L
        seconds > 0 -> rate.toLong() * seconds
        else -> Long.MAX_VALUE
    }

    // 固定脚本：空闲 2 秒，20 条/秒 5 秒，1000 条/秒 1 秒，5 条/秒 4 秒。
    private fun at(next: Long): Long = when {
        next >= limit -> Long.MAX_VALUE
        rate != null -> (next * 1000 + rate - 1) / rate
        next < 100 -> 2000 + 50 * next
        next < 1100 -> 7000 + next - 100
        next < 1120 -> 8000 + 200 * (next - 1100)
        else -> Long.MAX_VALUE
    }

    fun delayMs(next: Long, elapsed: Long): Long =
        (at(next) - elapsed).coerceAtLeast(0)

    fun finished(next: Long) = next >= limit

    fun due(next: Long, elapsed: Long): Int {
        var count = 0
        while (count < 64 && next + count < limit && at(next + count) <= elapsed) count++
        return count
    }
}

/** 仅固定回放按需安装。输入在工作线程记录，绘制和投递在主线程记录。 */
internal interface ReplayProbe {
    fun input(total: Long, cacheBytes: Int)
    fun delivered(waitMs: Long)
    fun drawn(intervalMs: Long, visible: Int)
    fun finished()
}
