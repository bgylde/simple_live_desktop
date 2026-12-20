package org.simplelive.player

import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.util.UnstableApi
import androidx.media3.container.NalUnitUtil
import androidx.media3.datasource.AssetDataSource
import androidx.media3.datasource.BaseDataSource
import androidx.media3.datasource.DataSource
import androidx.media3.datasource.DataSpec
import androidx.media3.datasource.TransferListener
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader
import java.io.IOException
import java.util.concurrent.atomic.AtomicLong

internal sealed interface Input {
    class Room(val ticket: PlaybackTicket, val formats: SourceFormats, val selection: SourceSelection? = null) : Input
    class Demo(val asset: String) : Input {
        // 仅播放器控制线程读写，切台时随输入对象一起丢弃。
        var held = false
    }
}

/** 仅包含运行时计数和媒体类型，不记录房间、聊天内容或请求信息。 */
@OptIn(UnstableApi::class)
internal class Metrics(val custom: Boolean, rustFlv: Boolean = false) : TransferListener {
    val backend = when {
        rustFlv -> Backend.RUST_FLV
        custom -> Backend.MEDIA_CODEC
        else -> Backend.MEDIA3
    }
    private val startMs = SystemClock.elapsedRealtime()
    private val startNs = System.nanoTime()
    val startup = StartupTracker { (System.nanoTime() - startNs) / 1_000_000 }
    @Volatile private var openedMs = -1L
    @Volatile private var packetMs = -1L
    @Volatile var container = ""
    @Volatile var keyframeMs = -1L
    @Volatile private var firstVideoPtsUs = C.TIME_UNSET
    var processedVideoPtsUs = C.TIME_UNSET
    @Volatile private var missingAudio = false
    private val timing = PacketTiming()
    @Volatile var hevc: HevcStream? = null
    val hevcRate = HevcRate()
    var hevcDecoder: HevcDecoderKind? = null
    private var formats = MediaDiagnostics(backend = backend)
    val frames = FrameTracker(preferRendered = custom && Build.VERSION.SDK_INT >= 34)
    val receivedBytes = AtomicLong()
    var video = ""
    var audio = ""
    var audioOnlySource = false
    var aspect = 0f
    var drops: Long? = null
    var bufferedMs = 0L
    var skewMs: Long? = null

    fun noAudio() { missingAudio = true }

    fun videoPacket(ptsUs: Long, keyframe: Boolean) {
        if (keyframe && keyframeMs < 0) keyframeMs = inputTimeMs()
        if (ptsUs != C.TIME_UNSET) {
            if (custom && firstVideoPtsUs == C.TIME_UNSET) firstVideoPtsUs = ptsUs
            timing.video(ptsUs)
            if (hevc != null) hevcRate.packet(ptsUs)
        }
    }

    // FLV 的 Format 常只携带 SPS。按 Annex B 起始码定位 SPS，解析失败时保留未知值。
    // 诊断不更改格式，也不根据 AVC profile、HDR 标志或设备能力臆测位深。
    private fun spsDepth(format: Format): Pair<Int, Int>? {
        val hevc = when (format.sampleMimeType) {
            "video/avc" -> false
            "video/hevc" -> true
            else -> return null
        }
        for (bytes in format.initializationData) {
            if (bytes.size !in 6..65_536) continue
            // HEVC 的 VPS、SPS 和 PPS 通常拼在同一块初始化数据里。
            val prefixFlags = BooleanArray(3)
            var start = NalUnitUtil.findNalUnit(bytes, 0, bytes.size, prefixFlags)
            while (start + 4 < bytes.size) {
                val offset = start + 3
                start = NalUnitUtil.findNalUnit(bytes, offset, bytes.size, prefixFlags)
                val header = bytes[offset].toInt()
                val isSps = if (hevc) ((header shr 1) and 63) == 33 else (header and 31) == 7
                if (!isSps) continue
                val depth = try {
                    if (hevc) {
                        val sps = NalUnitUtil.parseH265SpsNalUnit(bytes, offset, start, null)
                        sps.bitDepthLumaMinus8 to sps.bitDepthChromaMinus8
                    } else {
                        val sps = NalUnitUtil.parseSpsNalUnit(bytes, offset, start)
                        sps.bitDepthLumaMinus8 to sps.bitDepthChromaMinus8
                    }
                } catch (_: RuntimeException) {
                    return null
                }
                if (depth.first in 0..6 && depth.second in 0..6) {
                    return depth.first + 8 to depth.second + 8
                }
            }
        }
        return null
    }

    fun videoFormat(format: Format) {
        val color = format.colorInfo
        val depth = if (color != null && color.isBitdepthValid) {
            color.lumaBitdepth to color.chromaBitdepth
        } else spsDepth(format)
        formats = formats.copy(
            videoMime = format.sampleMimeType,
            width = format.width.takeIf { it > 0 },
            height = format.height.takeIf { it > 0 },
            formatFps = format.frameRate.takeIf { it.isFinite() && it > 0 },
            lumaBitDepth = depth?.first,
            chromaBitDepth = depth?.second,
        )
    }

    fun audioFormat(format: Format) {
        formats = formats.copy(
            hasAudio = true, audioMime = format.sampleMimeType,
            sampleRateHz = format.sampleRate.takeIf { it > 0 },
            channels = format.channelCount.takeIf { it > 0 },
        )
    }

    private fun relativeOutputPts(): Long? {
        val first = firstVideoPtsUs
        val last = processedVideoPtsUs
        if (first == C.TIME_UNSET || last == C.TIME_UNSET || last < first) return null
        return (last - first).takeIf { it >= 0 }
    }

    fun snapshot() = formats.copy(
        container = container.ifEmpty { null },
        videoDecoder = video.ifEmpty { null },
        audioDecoder = audio.ifEmpty { null },
        hasAudio = formats.hasAudio ?: if (missingAudio) false else null,
        packetFps = timing.fps, timestampJumps = timing.jumps,
        firstKeyframeMs = keyframeMs.takeIf { it >= 0 },
        droppedFrames = drops, skewMs = skewMs,
        hevcDecoder = hevcDecoder,
        openedMs = openedMs.takeIf { it >= 0 },
        firstPacketMs = packetMs.takeIf { it >= 0 },
        decoderStartup = if (custom) startup.times else null,
        processedVideoPtsUs = if (custom) relativeOutputPts() else null,
    )

    fun elapsedMs() = SystemClock.elapsedRealtime() - startMs
    private fun inputTimeMs() = if (custom) (System.nanoTime() - startNs) / 1_000_000 else elapsedMs()
    fun submitted(nowNs: Long = System.nanoTime()) = frames.submitted((nowNs - startNs) / 1_000)
    fun renderedAtNs(timeNs: Long) =
        frames.rendered((timeNs - startNs) / 1_000, (System.nanoTime() - startNs) / 1_000)
    fun renderedAtMs(timeMs: Long) =
        frames.rendered((timeMs - startMs) * 1_000, elapsedMs() * 1_000)
    override fun onTransferInitializing(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) {}
    override fun onTransferStart(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) {
        if (openedMs < 0) openedMs = inputTimeMs()
    }
    override fun onBytesTransferred(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean, bytesTransferred: Int) {
        receivedBytes.addAndGet(bytesTransferred.toLong())
        if (packetMs < 0 && bytesTransferred > 0) packetMs = inputTimeMs()
    }
    override fun onTransferEnd(source: DataSource, dataSpec: DataSpec, isNetwork: Boolean) {}

    private fun ms(value: Long) = if (value < 0) "—" else "${value}ms"

    fun describe(timing: FrameTimes, audioOnly: Boolean, received: Long, media: MediaDiagnostics) = buildString {
        append(media.label)
        append(" $container   ${if (audioOnly) "仅音频" else video}   $audio\n")
        append(media.tracks())
        append('\n')
        if (audioOnly) append("混合流仍可能下载视频   已读 ${received}B   已提交视频 ${timing.submittedFrames} 帧\n")
        append("连接 ${ms(media.openedMs ?: -1)}   首包 ${ms(media.firstPacketMs ?: -1)}   关键帧 ${ms(media.firstKeyframeMs ?: -1)}\n")
        media.decoderStartup?.takeIf { it.videoRequestedMs != null }?.let {
            append("视频解码启动 ${ms(it.startedMs ?: -1)}   首次送入 ${ms(it.firstInputMs ?: -1)}   首次输出 ${ms(it.firstOutputMs ?: -1)}\n")
        }
        append("首帧提交 ${ms(timing.firstSubmittedMs ?: -1)}   呈现 ${ms(timing.firstRenderedMs ?: -1)}")
        append("   回调 ${ms(timing.firstCallbackMs ?: -1)}\n")
        append(if (timing.intervalFromRender) "呈现间隔 " else "提交间隔 ")
        append("${ms(timing.lastIntervalUs?.div(1_000) ?: -1)}   ")
        append("缓冲 ${ms(bufferedMs)}   提交 ${timing.submittedFrames}   ")
        append(if (custom) "迟到丢帧 " else "解码器丢帧 ")
        append(media.droppedFrames ?: "未知")
        append("   音画调度差 ${media.skewMs?.let { "${it}ms" } ?: "未知"}")
    }
}

/**
 * 一个尝试独占一个管道。DataSource 仅处理匿名顺序字节流。
 * Rust 控制重定向、请求头作用域、HLS 分片和地址有效期。
 */
@OptIn(UnstableApi::class)
internal class AttemptInput(
    private val context: Context,
    private val input: Input,
    private val index: Int,
    private val metrics: Metrics,
) : DataSource.Factory {
    val uri: Uri = when (input) {
        is Input.Room -> Uri.parse("simplelive:///stream")
        is Input.Demo -> Uri.parse("asset:///${input.asset}")
    }
    val demo = input is Input.Demo
    val playlist = input is Input.Demo && input.asset.endsWith(".m3u8")
    private var closed = false
    private var reader: StreamReader? = null
    private var issued = false

    @Synchronized fun cancel() {
        closed = true
        reader?.cancel()
    }

    override fun createDataSource(): DataSource {
        val source = if (demo) AssetDataSource(context) else TicketSource()
        source.addTransferListener(metrics)
        return source
    }

    private inner class TicketSource : BaseDataSource(true), FlvChunkSource {
        private var stream: StreamReader? = null
        private var opened = false
        private var bytes = ByteArray(0)
        private var cursor = 0

        private inline fun <T> readFromRust(stage: FailureStage, block: () -> T): T = try {
            block()
        } catch (error: LiveException) {
            val issue = error.mediaIssue(PlaybackIssue(stage, FailureReason.NETWORK))
            // 仅在当前读取线程、句柄尚未关闭时取错误码。额外诊断失败不能改变原错误与重试策略。
            val detail = try {
                safeFailureDetail(stream?.failureDetail())
            } catch (_: Exception) {
                null
            }
            throw StreamFailure(issue.copy(detail = detail))
        } catch (_: IllegalStateException) {
            // 票据可能刚被页面释放。保留原先 IOException 对应的恢复策略。
            throw StreamFailure(PlaybackIssue(stage, FailureReason.CANCELLED, Fault.NETWORK))
        }

        override fun open(dataSpec: DataSpec): Long {
            if (dataSpec.position != 0L) throw StreamFailure(PlaybackIssue(FailureStage.OPEN, FailureReason.UNSEEKABLE))
            transferInitializing(dataSpec)
            synchronized(this@AttemptInput) {
                // 直播流不可回卷。底层若确实需要重新打开，必须交给控制器消耗重试预算。
                if (closed || issued) throw StreamFailure(PlaybackIssue(FailureStage.OPEN, FailureReason.UNSEEKABLE))
                issued = true
            }
            val value = readFromRust(FailureStage.OPEN) { (input as Input.Room).ticket.reader(index) }
            stream = value
            synchronized(this@AttemptInput) {
                if (closed) {
                    value.cancel()
                    throw StreamFailure(PlaybackIssue(FailureStage.OPEN, FailureReason.CANCELLED))
                }
                reader = value
            }
            metrics.container = readFromRust(FailureStage.OPEN) { value.open() }
            opened = true
            transferStarted(dataSpec)
            return C.LENGTH_UNSET.toLong()
        }

        override fun getUri() = if (opened) this@AttemptInput.uri else null

        private fun fetch() = readFromRust(FailureStage.READ) { checkNotNull(stream).read(FLV_CHUNK_SIZE) }

        // 票据的每次成功读取都返回独立数组。Rust FLV 消费整个块，不经过分段读取缓存。
        override fun nextChunk(): ByteArray? {
            check(cursor == bytes.size)
            val chunk = fetch()
            if (chunk.isEmpty()) return null
            require(chunk.size <= FLV_CHUNK_SIZE)
            bytesTransferred(chunk.size)
            return chunk
        }

        override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
            if (length == 0) return 0
            if (cursor == bytes.size) {
                bytes = fetch()
                cursor = 0
                if (bytes.isEmpty()) return C.RESULT_END_OF_INPUT
            }
            val n = minOf(length, bytes.size - cursor)
            bytes.copyInto(buffer, offset, cursor, cursor + n)
            cursor += n
            bytesTransferred(n)
            return n
        }

        override fun close() {
            val value = stream ?: return
            synchronized(this@AttemptInput) {
                if (reader === value) reader = null
            }
            stream = null
            bytes = ByteArray(0)
            cursor = 0
            value.close()
            if (opened) {
                opened = false
                transferEnded()
            }
        }
    }
}

/** 仅携带受控分类，供 Media3 及两条 FLV 路径从包装异常中恢复最早的已知出错阶段。 */
internal class StreamFailure(val issue: PlaybackIssue) : IOException("stream")

internal fun Throwable.mediaIssue(default: PlaybackIssue): PlaybackIssue {
    for (cause in generateSequence(this) { it.cause }.take(16)) {
        val reason = when (cause) {
            is StreamFailure -> return cause.issue
            is LiveException.Expired -> FailureReason.EXPIRED
            is LiveException.Forbidden, is LiveException.VerificationRequired -> FailureReason.DENIED
            is LiveException.RateLimited -> FailureReason.LIMITED
            is LiveException.Offline, is LiveException.NotFound -> FailureReason.OFFLINE
            is LiveException.Cancelled -> FailureReason.CANCELLED
            is LiveException.Unsupported -> FailureReason.UNSUPPORTED
            is LiveException.InvalidInput -> FailureReason.INVALID_INPUT
            is LiveException.Malformed -> FailureReason.MALFORMED
            is LiveException.Network -> FailureReason.NETWORK
            is LiveException.Timeout -> FailureReason.TIMEOUT
            else -> continue
        }
        return PlaybackIssue(default.stage, reason)
    }
    return default
}
