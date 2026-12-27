package org.simplelive.player

/** 只输出预定义的分类和计数。不能从这些值还原房间、请求、响应或异常原文。 */
enum class FailureStage(internal val label: String) {
    OPEN("打开输入"),
    READ("读取"),
    DEMUX("解封装"),
    DECODER("解码器"),
    VIDEO_OUTPUT("视频输出"),
    AUDIO_OUTPUT("音频输出"),
    OUTPUT_START("启动输出"),
    OUTPUT("播放输出"),
    WATCHDOG("进度检测"),
    END_OF_INPUT("输入结束"),
    DEMO("本地测试"),
}

enum class FailureReason(internal val fault: Fault, internal val label: String) {
    NETWORK(Fault.NETWORK, "网络中断"),
    TIMEOUT(Fault.NETWORK, "超时"),
    END_OF_INPUT(Fault.NETWORK, "直播流结束"),
    UNSEEKABLE(Fault.NETWORK, "无法回读"),
    FORMAT(Fault.FORMAT, "格式异常"),
    UNSUPPORTED(Fault.FORMAT, "不支持"),
    MALFORMED(Fault.FORMAT, "数据损坏"),
    INVALID_INPUT(Fault.FORMAT, "输入无效"),
    DECODER_INIT(Fault.FORMAT, "初始化失败"),
    DECODING(Fault.FORMAT, "解码失败"),
    HEVC_UNAVAILABLE(Fault.HEVC_UNAVAILABLE, "HEVC 不可用"),
    FROZEN(Fault.FROZEN, "画面停滞"),
    NO_AUDIO(Fault.NO_AUDIO, "无音频"),
    EXPIRED(Fault.EXPIRED, "地址过期"),
    DENIED(Fault.DENIED, "访问受限"),
    LIMITED(Fault.LIMITED, "请求过频"),
    OFFLINE(Fault.OFFLINE, "未开播"),
    CANCELLED(Fault.CANCELLED, "已取消"),
}

data class PlaybackFailure(
    val session: Long,
    val attempt: Int,
    val sourceIndex: Int,
    val backend: Backend,
    val reason: FailureReason,
    val stage: FailureStage,
    /** 读取句柄和 Rust 解封装器的固定分类。未提供或未识别时为空。 */
    val detail: String? = null,
) {
    /** 经白名单核对后的固定分类，供日志和播放信息摘要复用。 */
    val safeDetail: String?
        get() = safePlaybackDetail(backend, stage, reason, detail)
}

private val inputDetails = Regex(
    "redirect_(format|protocol|origin|domain|port|path|limit)|http_[1-5][0-9]{2}|" +
        "invalid_input|unsupported_codec|tls|network|timeout|expired",
)

/** 整串匹配，不从异常或响应文本截取子串。 */
internal fun safeFailureDetail(value: String?): String? = value?.takeIf(inputDetails::matches)

private val audioFailures = setOf(
    "audio_decode", "audio_input", "audio_enqueue", "audio_output", "audio_oversize",
    "audio_dequeue", "audio_buffer", "audio_release",
    "audio_track", "audio_changed", "audio_write", "audio_play",
)

private val malformedFlv = setOf(
    "flv_truncated", "flv_invalid_header", "flv_invalid_tag", "flv_previous_size", "flv_size_limit",
    "flv_invalid_config", "flv_missing_config", "flv_invalid_sample", "flv_invalid_keyframe", "flv_timestamp_overflow",
)

/** 限定细分的来源，不能让解封装错误伪装成输入重定向，反之亦然。 */
internal fun safePlaybackDetail(backend: Backend, stage: FailureStage, reason: FailureReason, value: String?): String? {
    if (stage == FailureStage.OPEN || stage == FailureStage.READ) return safeFailureDetail(value)
    if (stage == FailureStage.AUDIO_OUTPUT && backend != Backend.MEDIA3 && reason == FailureReason.FORMAT)
        return value?.takeIf { it in audioFailures }
    if (stage != FailureStage.DEMUX || backend != Backend.RUST_FLV || value == null) return null
    return when (reason) {
        FailureReason.MALFORMED -> value.takeIf { it in malformedFlv }
        FailureReason.UNSUPPORTED -> value.takeIf { it == "flv_unsupported_codec" || it == "flv_unsupported_config" }
        else -> null
    }
}

/** 自本次选择以来的恢复统计。自动恢复成功或恢复重试预算时保留，手选和主动重试时清空。 */
data class PlaybackRecovery(
    val lastFailure: PlaybackFailure? = null,
    /** 控制器已批准的自动恢复次数，包含同线路重试、后端回退、换线和降档。 */
    val automaticRetries: Int = 0,
    /** 其中更换线路的次数。 */
    val sourceFallbacks: Int = 0,
    /** 同一次选择中的首次失败，后续跨线路重试不会覆盖。 */
    val firstFailure: PlaybackFailure? = lastFailure,
    /** 同一次选择最多自动降低一档，换画质不计入换线。 */
    val qualityFallbacks: Int = 0,
    val qualityRestored: Boolean = false,
    /** 排序后的原始下标。空列表沿用原来顺序。恢复画质时保留失败档的顺序。 */
    val sourceOrder: List<Int> = emptyList(),
)

/** 只在面板开启时追加摘要。保留原报告的首行、计时等已有格式。 */
internal fun PlaybackRecovery.appendDiagnostics(report: String, enabled: Boolean): String {
    if (!enabled || lastFailure == null) return report
    return buildString {
        append(report)
        fun failure(title: String, value: PlaybackFailure) {
            append("\n$title  尝试 ${value.attempt}  线路 ${value.sourceIndex + 1}")
            append("  ${value.stage.label} · ${value.reason.label}")
            value.safeDetail?.let { append("  $it") }
        }
        if (firstFailure != null && firstFailure != lastFailure) {
            failure("首次失败", firstFailure)
            failure("最近失败", lastFailure)
        } else {
            failure("首次失败", lastFailure)
        }
        append("\n自动重试 $automaticRetries  其中换线 $sourceFallbacks")
        if (qualityFallbacks > 0) append("  降档 $qualityFallbacks")
        if (qualityRestored) append("  已尝试恢复原画质")
    }
}

/** 观测原因与恢复动作分开。首帧超时、画面冻结和解码失败可能触发不同的 HEVC 恢复动作。 */
internal data class PlaybackIssue(
    val stage: FailureStage,
    val reason: FailureReason,
    val fault: Fault = reason.fault,
    val detail: String? = null,
) {
    // 三种后端共用读取器。只有输入层的已知拒绝原因才可以跳过同一路的后端重试。
    val rejectedRedirect: Boolean
        get() = fault == Fault.FORMAT && (stage == FailureStage.OPEN || stage == FailureStage.READ) &&
            (reason == FailureReason.UNSUPPORTED || reason == FailureReason.INVALID_INPUT) &&
            safeFailureDetail(detail)?.startsWith("redirect_") == true

    // 无法确定轨道的解码异常、坏包和超时都不能作为换画质的证据。
    val qualityIncompatible: Boolean
        get() = when (stage) {
            FailureStage.DEMUX -> reason == FailureReason.UNSUPPORTED
            FailureStage.VIDEO_OUTPUT -> reason == FailureReason.UNSUPPORTED ||
                reason == FailureReason.DECODER_INIT || reason == FailureReason.HEVC_UNAVAILABLE
            FailureStage.DECODER -> reason == FailureReason.HEVC_UNAVAILABLE
            else -> false
        }

    /** AVC 仍可交给兼容后端。HEVC 的音频错误不能触发视频软解、兼容回退或自动切台。 */
    fun forStream(hevc: Boolean): PlaybackIssue {
        if (!hevc || fault != Fault.FORMAT) return this
        return copy(fault = if (stage == FailureStage.AUDIO_OUTPUT) Fault.AUDIO_OUTPUT else Fault.HEVC_UNAVAILABLE)
    }

    val terminalFault: Fault
        get() = when {
            stage == FailureStage.AUDIO_OUTPUT && fault == Fault.FORMAT -> Fault.AUDIO_OUTPUT
            rejectedRedirect -> Fault.ROUTE_REJECTED
            else -> fault
        }
}
