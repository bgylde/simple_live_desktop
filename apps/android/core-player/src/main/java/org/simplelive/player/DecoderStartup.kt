package org.simplelive.player

/** 同一次播放尝试内的相对毫秒数。没有独立观测点时留空，不能用首帧回调来补齐。 */
data class DecoderStartup(
    val gateReadyMs: Long? = null,
    val audioStartedMs: Long? = null,
    val videoRequestedMs: Long? = null,
    val creatingMs: Long? = null,
    val createdMs: Long? = null,
    val configuredMs: Long? = null,
    val startedMs: Long? = null,
    val firstInputMs: Long? = null,
    val firstOutputMs: Long? = null,
    val firstSkewUs: Long? = null,
    val firstPcmMs: Long? = null,
    val audioPlayMs: Long? = null,
    val firstReleaseMs: Long? = null,
    val droppedBeforeSubmit: Long? = null,
)

/** 仅在控制线程记录。听直播或换 Surface 可能再次创建解码器，保留最初一组观测。 */
internal class StartupTracker(private val now: () -> Long) {
    var times = DecoderStartup()
        private set

    fun gateReady() {
        if (times.gateReadyMs == null) times = times.copy(gateReadyMs = now())
    }

    fun audioStarted() {
        if (times.audioStartedMs == null) times = times.copy(audioStartedMs = now())
    }

    fun requested() {
        if (times.videoRequestedMs == null) times = times.copy(videoRequestedMs = now())
    }

    fun creating() {
        if (times.creatingMs == null) times = times.copy(creatingMs = now())
    }

    fun created() {
        if (times.createdMs == null) times = times.copy(createdMs = now())
    }

    fun configured() {
        if (times.configuredMs == null) times = times.copy(configuredMs = now())
    }

    fun started() {
        if (times.startedMs == null) times = times.copy(startedMs = now())
    }

    fun input() {
        if (times.firstInputMs == null) times = times.copy(firstInputMs = now())
    }

    fun output() {
        if (times.firstOutputMs == null) times = times.copy(firstOutputMs = now())
    }

    private var measured = false

    // 首帧尚未提交就切到听直播时，恢复画面会创建另一个解码器。不能跨实例拼接时延。
    fun videoDetached() {
        if (times.firstReleaseMs != null || times.videoRequestedMs == null) return
        measured = false
        times = DecoderStartup(
            gateReadyMs = times.gateReadyMs, audioStartedMs = times.audioStartedMs,
            firstPcmMs = times.firstPcmMs, audioPlayMs = times.audioPlayMs,
        )
    }

    fun skew(skewUs: Long?) {
        if (!measured) {
            measured = true
            times = times.copy(firstSkewUs = skewUs)
        }
    }

    fun pcm() {
        if (times.firstPcmMs == null) times = times.copy(firstPcmMs = now())
    }

    fun audioPlay() {
        if (times.audioPlayMs == null) times = times.copy(audioPlayMs = now())
    }

    fun released(drops: Long?) {
        if (times.firstReleaseMs == null) times = times.copy(firstReleaseMs = now(), droppedBeforeSubmit = drops)
    }
}
