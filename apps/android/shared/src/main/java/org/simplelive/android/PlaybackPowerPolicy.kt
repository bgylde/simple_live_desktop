package org.simplelive.android

import org.simplelive.danmaku.OverlayLoad

internal enum class PowerPressure { NONE, MODERATE, SEVERE }

internal data class PowerReading(
    val lowBattery: Boolean = false,
    val powerSave: Boolean = false,
    val thermal: PowerPressure = PowerPressure.NONE,
) {
    val pressure get() = if (thermal == PowerPressure.NONE && (lowBattery || powerSave))
        PowerPressure.MODERATE else thermal

    companion object {
        /** 无电池的 TV 和已接电的设备仅依赖省电模式与热状态。 */
        fun batteryLow(present: Boolean, powered: Boolean, systemLow: Boolean, level: Int, scale: Int): Boolean {
            if (!present || powered) return false
            return systemLow || (scale > 0 && level in 0..scale && level * 100L <= scale * 15L)
        }
    }
}

/** 每段可见播放独立计时。只在压力变化或单次计时到期时推进。 */
internal class PlaybackPowerPolicy {
    var load = OverlayLoad.NORMAL
        private set
    var deadlineMs: Long? = null
        private set
    private var pressure = PowerPressure.NONE

    fun update(reading: PowerReading, nowMs: Long) {
        val next = reading.pressure
        if (pressure == next) return
        pressure = next
        deadlineMs = null
        when (next) {
            PowerPressure.SEVERE -> load = OverlayLoad.SAVING
            PowerPressure.MODERATE -> if (load != OverlayLoad.SAVING) {
                load = OverlayLoad.REDUCED
                deadlineMs = nowMs + PERSIST_MS
            }
            PowerPressure.NONE -> if (load != OverlayLoad.NORMAL) deadlineMs = nowMs + COOL_MS
        }
    }

    fun elapse(nowMs: Long) {
        val due = deadlineMs ?: return
        if (nowMs < due) return
        deadlineMs = null
        when {
            pressure != PowerPressure.NONE -> load = OverlayLoad.SAVING
            load == OverlayLoad.SAVING -> {
                load = OverlayLoad.REDUCED
                // 主线程被阻塞时，下一档仍从实际降档时刻独立冷却。
                deadlineMs = nowMs + COOL_MS
            }
            else -> load = OverlayLoad.NORMAL
        }
    }

    private companion object {
        const val PERSIST_MS = 60_000L
        const val COOL_MS = 60_000L
    }
}
