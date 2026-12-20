package org.simplelive.player

enum class Phase { IDLE, PREPARING, PLAYING, BUFFERING, PAUSED, RECOVERING, FAILED, SUSPENDED }
enum class Backend { MEDIA3, MEDIA_CODEC, RUST_FLV }

/** 手选画质只保留上一张已经出画的票据。回退不另开一轮重试。 */
enum class QualityChange { NONE, TRIAL, RESTORE }

data class PlaybackState(
    val phase: Phase = Phase.IDLE,
    val message: String = "",
    val sourceIndex: Int = 0,
    val diagnostics: String = "",
    val session: Long = 0,
    val attempt: Int = 0,
    val expired: Boolean = false,
    val videoAspect: Float = 0f,
    val frames: FrameTimes = FrameTimes(),
    val audioOnly: Boolean = false,
    val receivedBytes: Long = 0,
    val media: MediaDiagnostics = MediaDiagnostics(),
    val demoInputHeld: Boolean = false,
    val recovery: PlaybackRecovery = PlaybackRecovery(),
    /** 仅在播放控制器确认当前档无法继续时，允许房间页请求一次较低画质。 */
    val canLowerQuality: Boolean = false,
    val canRestoreQuality: Boolean = false,
)

internal enum class Fault(val message: String) {
    NETWORK("直播中断，请检查网络后重试"),
    OUTPUT_BUSY("上一次播放仍在退出，请稍后重试"),
    FORMAT("此线路的媒体格式或解码器不可用"),
    AUDIO_OUTPUT("音频解码或播放失败，请重试或切换线路"),
    HEVC_UNAVAILABLE("当前设备或解码设置不支持此 HEVC 线路，请切换画质或线路"),
    HEVC_SOFTWARE("HEVC 解码失败，请切换画质或线路"),
    FROZEN("画面停止更新，请切换线路或重试"),
    NO_AUDIO("此线路没有可用的音频，请切换线路"),
    EXPIRED("播放地址已过期"),
    DENIED("站点限制访问或需要验证"),
    LIMITED("请求过于频繁，请稍后再试"),
    OFFLINE("房间暂未开播"),
    CANCELLED(""),
}

internal data class Attempt(val session: Long, val attempt: Int)

/** 播放请求的只读封装提示。切换备用线路后按当前下标路由，旧调用仍能提供单条提示。 */
internal class SourceFormats(
    private val initialIndex: Int,
    private val fallbackHls: Boolean,
    sourceHls: List<Boolean>,
) {
    val flags = sourceHls.toList()

    fun hls(index: Int) = flags.getOrNull(index) ?: fallbackHls

    // RustFLV 的兼容回退不能借自动换线启用 HEVC。只有两端都已明确为 HLS 才沿用 HLS 策略。
    fun hlsOnly(index: Int) = hls(initialIndex) && (index == initialIndex || flags.getOrNull(index) == true)
}

/** 用户明确开启才允许无 Surface 继续播放。退出听直播时等新 Surface 就绪。 */
internal class PlaybackRoute {
    var requested = false
    var keepOnSurfaceLoss = false
    var audioOnly = false
        private set

    fun update(surfaceReady: Boolean, active: Boolean): Boolean {
        val next = requested || ((audioOnly || keepOnSurfaceLoss) && active && !surfaceReady)
        if (next == audioOnly) return false
        audioOnly = next
        return true
    }

    fun stop() {
        requested = false
        keepOnSurfaceLoss = false
        audioOnly = false
    }
}

/** 只用有实际音频输出证据的播放位置确认听直播已开始。 */
internal class AudioMonitor {
    enum class Signal { NONE, PLAYING, BUFFERING, STABLE }

    private var previousMs = -1L
    private var position: Long? = null
    private var stalled = 0L
    private var playing = 0L

    fun sample(nowMs: Long, positionMs: Long?): Signal {
        val previous = position
        val delta = nowMs - previousMs
        previousMs = nowMs
        position = positionMs
        if (previous != null && positionMs != null && delta in 1..2_500L &&
            positionMs - previous in 1..(delta * 2 + 100)
        ) {
            stalled = 0
            playing += delta
            if (playing >= 30_000) {
                playing = 0
                return Signal.STABLE
            }
            return Signal.PLAYING
        }
        playing = 0
        stalled = if (delta in 1..2_500L) stalled + delta else 0
        return if (stalled >= 3_000) Signal.BUFFERING else Signal.NONE
    }
}

/** 只在播放控制线程变更。自动重试、解码回退和换线共用同一预算。 */
internal class PlaybackPlan {
    private companion object {
        const val ATTEMPT_LIMIT = 4
    }

    var session = 0L
        private set
    var attempt = 0
        private set
    var index = 0
        private set
    var compatible = false
        private set
    var softwareOnly = false
        private set
    var recovery = PlaybackRecovery()
        private set
    var canLowerQuality = false
        private set
    var canRestoreQuality = false
        private set
    private var trial = false
    private var previousCompatible = false
    private var previousSoftwareOnly = false
    var paused = false
    var background = false
    private var count = 0
    private var order = emptyList<Int>()
    private var priority = 0
    private var sourcesTried = 1
    private var retries = 0
    private var rebuilt = false
    private var failures = 0

    val blocked: Phase?
        get() = when {
            count == 0 -> Phase.IDLE
            paused -> Phase.PAUSED
            background -> Phase.SUSPENDED
            else -> null
        }

    fun open(index: Int, count: Int, sameRoom: Boolean = false, change: QualityChange = QualityChange.NONE,
             sourceOrder: List<Int> = emptyList()) {
        require(index in 0 until count)
        require(sourceOrder.isEmpty() || (sourceOrder.size == count && sourceOrder.first() == index &&
            sourceOrder.toSet().size == count && sourceOrder.all { it in 0 until count }))
        require(change == QualityChange.NONE || sameRoom)
        val previous = recovery
        if (!sameRoom || session == 0L) {
            session++
            attempt = 0
            paused = false
        }
        if (change == QualityChange.TRIAL && !trial) {
            previousCompatible = compatible
            previousSoftwareOnly = softwareOnly
        }
        this.index = index
        this.count = count
        order = sourceOrder.toList()
        restart()
        trial = change == QualityChange.TRIAL
        if (change == QualityChange.RESTORE) {
            // 旧画质可能只有兼容后端或经用户许可的软解才能出画。
            compatible = previousCompatible
            softwareOnly = previousSoftwareOnly
            // 原画质只试一次。正常稳定播放后才恢复预算。
            failures = ATTEMPT_LIMIT - 1
            recovery = previous.copy(automaticRetries = previous.automaticRetries + 1, qualityRestored = true)
        }
    }

    fun presented() { trial = false }

    fun begin(): Attempt {
        check(blocked == null)
        canLowerQuality = false
        canRestoreQuality = false
        return Attempt(session, ++attempt)
    }

    fun current(key: Attempt) =
        key.session == session && key.attempt == attempt && blocked == null

    fun stop() {
        count = 0
        order = emptyList()
        paused = false
        trial = false
        canRestoreQuality = false
        canLowerQuality = false
        recovery = PlaybackRecovery()
    }

    fun restart() {
        trial = false
        compatible = false
        softwareOnly = false
        recovery = PlaybackRecovery(sourceOrder = order)
        stable()
    }

    private fun resetSources() {
        priority = order.indexOf(index).coerceAtLeast(0)
        retries = 0
        rebuilt = false
        sourcesTried = 1
    }

    fun stable() {
        canLowerQuality = false
        canRestoreQuality = false
        resetSources()
        failures = 0
    }

    /** 取票期间允许暂停或进入后台。交接后仍由 blocked 决定何时启动，不回到已关闭的旧票据。 */
    fun lowerQuality(after: PlaybackFailure, sourceCount: Int): Boolean {
        if (!canLowerQuality || after != recovery.lastFailure || after.session != session ||
            after.attempt != attempt || sourceCount <= 0) return false
        canLowerQuality = false
        index = 0
        count = sourceCount
        order = emptyList()
        resetSources()
        compatible = true
        softwareOnly = false
        recovery = recovery.copy(automaticRetries = recovery.automaticRetries + 1, qualityFallbacks = 1)
        return true
    }

    fun recover(issue: PlaybackIssue, backend: Backend, video: Boolean = true): Boolean {
        if (blocked != null) return false
        // recover 可能同步修改 index，失败必须记在原尝试、原线路和实际后端名下。
        val detail = safePlaybackDetail(backend, issue.stage, issue.reason, issue.detail)
        val failure = PlaybackFailure(session, attempt, index, backend, issue.reason, issue.stage, detail)
        // 三种后端共用同一个网络入口。重定向已被拒绝时，改用兼容后端也不能打开这条线路。
        val rejectedRedirect = issue.fault == Fault.FORMAT && detail?.startsWith("redirect_") == true &&
            (issue.reason == FailureReason.UNSUPPORTED || issue.reason == FailureReason.INVALID_INPUT)
        val retry = recover(issue.fault, custom = backend != Backend.MEDIA3 && !rejectedRedirect)
        // 换到已按封装排序的备线时，网络或单路解码故障不应锁定后续线路的后端。
        val tryPreferred = rejectedRedirect || issue.fault == Fault.NETWORK ||
            (backend == Backend.MEDIA3 && issue.reason == FailureReason.DECODING && issue.fault == Fault.FORMAT)
        if (retry && index != failure.sourceIndex && order.isNotEmpty() && tryPreferred) compatible = false
        recovery = PlaybackRecovery(
            failure,
            recovery.automaticRetries + if (retry) 1 else 0,
            recovery.sourceFallbacks + if (retry && index != failure.sourceIndex) 1 else 0,
            firstFailure = recovery.firstFailure ?: failure,
            qualityFallbacks = recovery.qualityFallbacks,
            qualityRestored = recovery.qualityRestored,
            sourceOrder = recovery.sourceOrder,
        )
        // 自研路径若先因网络重试耗尽了本线路预算，不能推断兼容后端也不支持。
        val incompatible = backend == Backend.MEDIA3 && issue.fault == Fault.FORMAT ||
            issue.fault == Fault.HEVC_UNAVAILABLE
        canRestoreQuality = trial && !retry && video && failures in 1 until ATTEMPT_LIMIT &&
            issue.fault in setOf(Fault.FORMAT, Fault.HEVC_UNAVAILABLE, Fault.HEVC_SOFTWARE,
                Fault.NETWORK, Fault.FROZEN)
        canLowerQuality = !canRestoreQuality && !retry && video && incompatible && issue.qualityIncompatible &&
            sourcesTried == count && failures in 1 until ATTEMPT_LIMIT && recovery.qualityFallbacks == 0
        return retry
    }

    fun recover(reason: Fault, custom: Boolean = false): Boolean {
        if (blocked != null) return false
        val retryHere = when (reason) {
            Fault.NETWORK -> true
            Fault.FORMAT -> custom
            Fault.HEVC_UNAVAILABLE -> false
            Fault.HEVC_SOFTWARE -> custom && !softwareOnly && !compatible
            Fault.FROZEN -> !rebuilt
            else -> return false
        }
        if (++failures >= (if (trial) ATTEMPT_LIMIT - 1 else ATTEMPT_LIMIT)) return false
        if (retryHere && retries < 2) {
            retries++
            if (reason == Fault.FROZEN) rebuilt = true
            if (reason == Fault.HEVC_SOFTWARE) softwareOnly = true
            else if (reason != Fault.NETWORK) compatible = true
            return true
        }
        if (sourcesTried == count) return false
        sourcesTried++
        retries = 0
        softwareOnly = false
        rebuilt = false
        // 备用线路的封装可能与原线路不同，由兼容后端探测。
        compatible = true
        priority = (priority + 1) % count
        index = order.getOrNull(priority) ?: (index + 1) % count
        return true
    }

    val backoffMs: Long get() = 450L shl (failures - 1).coerceIn(0, 2)
}
