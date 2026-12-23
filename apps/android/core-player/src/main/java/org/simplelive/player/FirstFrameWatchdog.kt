package org.simplelive.player

/** 当前媒体尝试的起播证据。正常出画后的卡顿由 VideoMonitor 检查。 */
internal class FirstFrameWatchdog {
    private var sinceMs = -1L
    private var lastMs = -1L

    fun reset() {
        sinceMs = -1L
        lastMs = -1L
    }

    /** 每秒及超时到点时取样，只有持续就绪且完全没有视频提交才判定首帧输出停滞。 */
    fun sample(
        nowMs: Long,
        keyframeSeen: Boolean,
        videoReady: Boolean,
        audioReady: Boolean,
        bufferedMs: Long,
        frames: FrameTimes,
    ): Boolean {
        if (!keyframeSeen || !videoReady || !audioReady || bufferedMs < MEDIA3_MIN_BUFFER_MS ||
            frames.submittedFrames != 0L || frames.firstCallbackMs != null
        ) {
            reset()
            return false
        }
        // 首包或解码器刚刚到位、控制线程长时间没有采样，均不能用整个起播等待时间作为证据。
        if (lastMs < 0 || nowMs - lastMs !in 0..2_500L) sinceMs = nowMs
        lastMs = nowMs
        return nowMs - sinceMs >= 3_000
    }

    companion object {
        const val MEDIA3_MIN_BUFFER_MS = 1_200
    }
}

/** 仅在既有超时到点时决策。未确认视频路径就绪时保持原恢复策略。 */
internal fun watchdogIssue(
    phase: Phase,
    backend: Backend,
    audioOnly: Boolean,
    keyframeSeen: Boolean,
    output: Output,
): PlaybackIssue {
    if (!audioOnly && keyframeSeen) {
        if (backend != Backend.MEDIA3) {
            // 自研路径仍由输出根据硬件能力、用户软解授权及温控状态选择回退动作。
            return PlaybackIssue(FailureStage.WATCHDOG, FailureReason.TIMEOUT, output.videoFailure(Fault.FORMAT))
        }
        if (phase == Phase.PREPARING && output.firstFrameStalled()) {
            return PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.TIMEOUT, Fault.FROZEN)
        }
    }
    return PlaybackIssue(FailureStage.WATCHDOG, FailureReason.TIMEOUT)
}
