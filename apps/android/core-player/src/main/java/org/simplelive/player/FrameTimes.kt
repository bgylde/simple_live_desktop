package org.simplelive.player

/** 本次尝试启动后的相对时间。null 表示尚无有效读数。 */
data class FrameTimes(
    val firstSubmittedMs: Long? = null,
    val firstRenderedMs: Long? = null,
    val firstCallbackMs: Long? = null,
    val submittedFrames: Long = 0,
    val lastIntervalUs: Long? = null,
    val intervalFromRender: Boolean = false,
)

/**
 * Media3 在播放线程通知即将提交的帧，MediaCodec 在控制线程报告渲染时间。
 * 不向页面逐帧投递，也不把时间戳与媒体 PTS 相减。
 */
internal class FrameTracker(private val preferRendered: Boolean = false) {
    private var firstSubmitUs = -1L
    private var firstRenderUs = -1L
    private var firstCallbackUs = -1L
    private var lastSubmitUs = -1L
    private var lastRenderUs = -1L
    private var submitIntervalUs = -1L
    private var renderIntervalUs = -1L
    private var submissions = 0L
    private var callbacks = 0L
    private var timedFrames = 0L
    private var consecutive = 0

    @Synchronized fun submitted(nowUs: Long) {
        if (nowUs < 0 || nowUs < lastSubmitUs) return
        if (submissions == 0L) firstSubmitUs = nowUs
        if (lastSubmitUs >= 0) submitIntervalUs = nowUs - lastSubmitUs
        consecutive = if (submitIntervalUs in 1..1_500_000L) minOf(3, consecutive + 1) else 1
        lastSubmitUs = nowUs
        submissions++
    }

    @Synchronized fun rendered(renderUs: Long, callbackUs: Long) {
        val valid = renderUs in 0..callbackUs
        if (callbacks++ == 0L) {
            firstCallbackUs = callbackUs
            if (valid) firstRenderUs = renderUs
        }
        // 厂商回调可能成批到达、重复，或使用了不兼容的时间基。
        if (!valid || renderUs <= lastRenderUs) return
        if (lastRenderUs >= 0) renderIntervalUs = renderUs - lastRenderUs
        lastRenderUs = renderUs
        timedFrames++
    }

    @Synchronized fun started() = callbacks > 0

    /** 保留本次尝试的首帧与累计计数，不把听直播时长算作丢帧或冻结。 */
    @Synchronized fun resetWindow() {
        lastSubmitUs = -1L
        lastRenderUs = -1L
        submitIntervalUs = -1L
        renderIntervalUs = -1L
        consecutive = 0
        timedFrames = 0
    }

    // 静止封面、极低帧率和首帧等待不作为画面冻结证据。
    @Synchronized fun progress(): Long? = when {
        callbacks == 0L || consecutive < 3 -> null
        // 先确认设备持续提供有效时间戳。仅首帧回调或旧设备按提交与回调共同判断。
        preferRendered && timedFrames >= 8 -> timedFrames
        else -> submissions + callbacks
    }

    @Synchronized fun snapshot() = FrameTimes(
        firstSubmitUs.takeIf { it >= 0 }?.div(1_000),
        firstRenderUs.takeIf { it >= 0 }?.div(1_000),
        firstCallbackUs.takeIf { it >= 0 }?.div(1_000),
        submissions,
        (if (renderIntervalUs > 0) renderIntervalUs else submitIntervalUs).takeIf { it > 0 },
        renderIntervalUs > 0,
    )
}

/** 单次尝试独占。仅连续、正常推进的音频时钟能确认视频单独停滞。 */
internal class VideoMonitor {
    enum class Signal { NONE, FROZEN, STABLE }

    private var previousMs = -1L
    private var previousVideo: Long? = null
    private var previousAudioMs: Long? = null
    private var stalledMs = 0L
    private var playedMs = 0L
    private var stableMs = 0L

    fun buffering() {
        stableMs = 0L
    }

    fun sample(nowMs: Long, video: Long?, audioMs: Long?, playing: Boolean): Signal {
        val delta = nowMs - previousMs
        val oldVideo = previousVideo
        val oldAudio = previousAudioMs
        previousMs = nowMs
        previousVideo = video
        previousAudioMs = audioMs
        val continuous = delta in 1..2_500L
        val advancing = continuous && video != null && oldVideo != null && video > oldVideo
        stableMs = if (playing && advancing) stableMs + delta else 0L

        val audioStep = if (audioMs == null || oldAudio == null) 0L else audioMs - oldAudio
        if (continuous && video != null && video == oldVideo && audioStep in 1..(delta * 2 + 100)) {
            stalledMs += delta
            playedMs += audioStep
        } else {
            stalledMs = 0L
            playedMs = 0L
        }
        return when {
            stalledMs >= 6_000 && playedMs >= 5_000 -> Signal.FROZEN
            stableMs >= 30_000 -> {
                stableMs = 0L
                Signal.STABLE
            }
            else -> Signal.NONE
        }
    }
}
