package org.simplelive.player

/** 本地压缩队列的三个独立水位，均为毫秒。不会改变 HLS 分片或直播端的延迟。 */
enum class BufferProfile(val startupMs: Int, val resumeMs: Int, val capacityMs: Int) {
    LOW_LATENCY(50, 150, 600),
    BALANCED(120, 360, 2_000),
    STABLE(350, 1_200, 4_000),
}

/** 由控制线程推进。计时从收到第一包开始，空队列期间不消耗预缓冲等待时间。 */
internal class BufferGate(private val profile: BufferProfile) {
    private var targetMs = profile.startupMs
    private var sinceMs: Long? = null
    val filling get() = targetMs != 0

    fun depleted() {
        targetMs = profile.resumeMs
        sinceMs = null
    }

    fun ready(nowMs: Long, durationUs: Long, hasPacket: Boolean, blocked: Boolean, ended: Boolean): Boolean {
        if (!filling) return true
        if (!ended && !blocked) {
            if (!hasPacket) return false
            val start = sinceMs ?: nowMs.also { sinceMs = it }
            // 低帧率、稀疏时间戳和单包大关键帧都不能令解码器与生产者相互等待。
            if (durationUs < targetMs * 1_000L && nowMs - start < maxOf(150, targetMs * 2)) return false
        }
        targetMs = 0
        return true
    }
}

/** 只协调首次起播。音频可以先写入 AudioTrack，给首张视频输出留出有上限的解码时间。 */
internal class AudioStart {
    private var firstPcmMs: Long? = null
    var videoReady = false
    var started = false
        private set
    private var submitted = false

    // AAC 常比首个视频包早一个采样块（48 kHz 时约 21 ms，44.1 kHz 时约 23 ms）。
    // 启动音轨后仅首帧可以多预排 10 ms，仍按音频时钟给 Surface 指定未来的呈现时间。
    fun canScheduleVideo(leadUs: Long) = leadUs <= 15_000 || (!submitted && started && leadUs <= 25_000)

    fun videoSubmitted() {
        submitted = true
    }

    fun shouldPlay(nowMs: Long, hasSurface: Boolean): Boolean {
        if (started) return false
        val since = firstPcmMs ?: nowMs.also { firstPcmMs = it }
        if (hasSurface && !videoReady && nowMs - since < 350) return false
        started = true
        return true
    }
}
