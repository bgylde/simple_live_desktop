package org.simplelive.player

import java.util.Locale

/** 仅描述这一次播放尝试。null 表示当前输入或后端没有提供可用测量。 */
data class MediaDiagnostics(
    val backend: Backend? = null,
    val container: String? = null,
    val videoMime: String? = null,
    val width: Int? = null,
    val height: Int? = null,
    val formatFps: Float? = null,
    /** 连续且递增的压缩视频包 PTS 测得的速率。与屏幕刷新率、实际呈现帧率不同。 */
    val packetFps: Float? = null,
    val lumaBitDepth: Int? = null,
    val chromaBitDepth: Int? = null,
    val hasAudio: Boolean? = null,
    val audioMime: String? = null,
    val sampleRateHz: Int? = null,
    val channels: Int? = null,
    val videoDecoder: String? = null,
    val audioDecoder: String? = null,
    val firstKeyframeMs: Long? = null,
    /** Media3 使用 DecoderCounters，MediaCodec 路径只统计因迟到主动丢弃的帧。 */
    val droppedFrames: Long? = null,
    val timestampJumps: Long = 0,
    /** 解码后的视频 PTS 减去调度时的音频播放头位置。无音频时钟时为 null。 */
    val skewMs: Long? = null,
    /** 仅 Rust HEVC 的系统解码器枚举结果。旧 API 不从组件名猜测。 */
    val hevcDecoder: HevcDecoderKind? = null,
    val openedMs: Long? = null,
    val firstPacketMs: Long? = null,
    /** 只有直接管理 MediaCodec 的后端可以分段观测。 */
    val decoderStartup: DecoderStartup? = null,
    /** 自研输出最近一次提交或迟到丢弃的视频帧，按首个视频包对齐的媒体时间。 */
    val processedVideoPtsUs: Long? = null,
) {
    internal val label: String get() = when (backend) {
        Backend.MEDIA3 -> "Media3"
        Backend.MEDIA_CODEC -> "MediaCodec"
        Backend.RUST_FLV -> "RustFLV"
        null -> "未知"
    }

    private fun codec(mime: String?) = when (mime) {
        "video/avc" -> "AVC"
        "video/hevc" -> "HEVC"
        "audio/mp4a-latm" -> "AAC"
        else -> mime ?: "未知"
    }

    private fun rate(value: Float?) = if (value == null) "未知" else String.format(Locale.ROOT, "%.2f", value)

    internal fun tracks() = buildString {
        append("视频 ${codec(videoMime)} ")
        when (hevcDecoder) {
            HevcDecoderKind.HARDWARE -> append("硬解 ")
            HevcDecoderKind.SOFTWARE -> append("软解 ")
            HevcDecoderKind.UNVERIFIED -> append("软硬件未知 ")
            null -> Unit
        }
        append(if (width != null && height != null) "$width×$height" else "尺寸未知")
        append("   位深 ")
        append(when {
            lumaBitDepth == null || chromaBitDepth == null -> "未知"
            lumaBitDepth == chromaBitDepth -> "$lumaBitDepth bit"
            else -> "Y $lumaBitDepth bit / C $chromaBitDepth bit"
        })
        append("   格式帧率 ${rate(formatFps)}   PTS 包速 ${rate(packetFps)}/s")
        if (timestampJumps > 0) append("   跳变 $timestampJumps")
        append("\n音频 ")
        if (hasAudio == false) {
            append("无音轨")
        } else {
            append(codec(audioMime))
            append("   ${sampleRateHz?.let { "$it Hz" } ?: "采样率未知"}")
            append("   ${channels?.let { "$it 声道" } ?: "声道未知"}")
        }
    }
}

/** 由解封装线程写入。只在单调的媒体时间段上测量，不用读取速度或解码回调频率推算。 */
internal class PacketTiming {
    @Volatile var fps: Float? = null
        private set
    @Volatile var jumps = 0L
        private set
    private var previous = Long.MIN_VALUE
    private var start = 0L
    private var intervals = 0

    fun video(ptsUs: Long) {
        val prior = previous
        previous = ptsUs
        val delta = ptsUs - prior
        if (prior == Long.MIN_VALUE || delta !in 1..1_000_000L) {
            // 和 MediaBuffer 一样容忍小幅的 B 帧重排，但不跨过重排统计包速。
            if (prior != Long.MIN_VALUE && delta !in -500_000L..5_000_000L) jumps++
            fps = null
            intervals = 0
            start = ptsUs
            return
        }
        intervals++
        val span = ptsUs - start
        if (span >= 1_000_000L) {
            fps = intervals * 1_000_000f / span
            intervals = 0
            start = ptsUs
        }
    }
}

/** 每次启用 Media3 视频渲染器会获得一个独立的累计计数，跨听直播切换保留尝试总数。 */
internal class DropTotal {
    var count = 0L
        private set
    private var previous = 0

    fun begin() { previous = 0 }

    fun sample(current: Int) {
        if (current < previous) return
        count += (current - previous).toLong()
        previous = current
    }
}
