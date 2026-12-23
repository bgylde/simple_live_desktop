package org.simplelive.player

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.ColorInfo
import androidx.media3.common.DataReader
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.util.UnstableApi
import uniffi.simple_live_ffi.FlvDemuxer
import uniffi.simple_live_ffi.FlvEvent
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.uniffiEnsureInitialized

internal const val FLV_CHUNK_SIZE = 64 * 1024

/** 单线程顺序消费。每块只保证在下次读取前有效，空流用 null 表示。 */
internal fun interface FlvChunkSource {
    fun nextChunk(): ByteArray?
}

@OptIn(UnstableApi::class)
internal fun DataReader.flvChunks(): FlvChunkSource {
    if (this is FlvChunkSource) return this
    // AssetDataSource 等输入仅支持写入调用方给出的缓冲区。
    val bytes = ByteArray(FLV_CHUNK_SIZE)
    return FlvChunkSource {
        val n = read(bytes, 0, bytes.size)
        if (n == C.RESULT_END_OF_INPUT) return@FlvChunkSource null
        require(n in 1..bytes.size)
        if (n == bytes.size) bytes else bytes.copyOf(n)
    }
}

/** 仅在读流线程上交换压缩数据。控制线程只发取消信号，不释放读线程持有的句柄。 */
@OptIn(UnstableApi::class)
internal class RustFlvInput(private val input: FlvInput, private val metrics: Metrics) {
    private var active: FlvDemuxer? = null
    @Volatile private var cancelled = false
    private var video: Format? = null
    private var audio: Format? = null
    private var videoId = 0L
    private var audioId = 0L

    @Synchronized fun cancel() {
        cancelled = true
        active?.cancel()
    }

    fun read(data: DataReader): Boolean {
        uniffiEnsureInitialized()
        val parser = FlvDemuxer()
        try {
            synchronized(this) {
                if (cancelled) return false
                active = parser
            }
            val chunks = data.flvChunks()
            while (!cancelled) {
                val chunk = chunks.nextChunk()
                if (chunk == null) {
                    parser.finish()
                    return !cancelled
                }
                if (cancelled) return false
                var batch = parser.push(chunk)
                while (true) {
                    for (event in batch.events) if (cancelled || !accept(event)) return false
                    if (!batch.more) break
                    batch = parser.drain()
                }
            }
            return false
        } catch (error: LiveException) {
            // 读取线程在关闭解析器前取分类。诊断不可用时仍沿用原有异常映射。
            val issue = error.mediaIssue(PlaybackIssue(FailureStage.DEMUX, FailureReason.FORMAT))
            val detail = try {
                safePlaybackDetail(Backend.RUST_FLV, issue.stage, issue.reason, parser.failureDetail())
            } catch (_: Exception) {
                null
            }
            throw StreamFailure(issue.copy(detail = detail))
        } finally {
            synchronized(this) { active = null }
            parser.close()
        }
    }

    private fun accept(event: FlvEvent): Boolean {
        when (event) {
            is FlvEvent.Header -> input.acceptHeader(event.audio, event.video)
            is FlvEvent.AvcConfig -> {
                // 解码器只配置一次。新参数或时间轴不能交给旧解码器和 AudioTrack。
                require(video == null)
                videoId = event.id
                video = Format.Builder().setSampleMimeType(MimeTypes.VIDEO_H264)
                    .setWidth(event.width).setHeight(event.height)
                    .setInitializationData(listOf(event.sps, event.pps)).build()
            }
            is FlvEvent.HevcConfig -> {
                require(video == null)
                val stream = HevcStream(event.width, event.height, event.bitDepth)
                val csd = stream.csd(event.vps, event.sps, event.pps)
                videoId = event.id
                video = Format.Builder().setSampleMimeType(MimeTypes.VIDEO_H265)
                    .setWidth(stream.width).setHeight(stream.height)
                    .setColorInfo(ColorInfo.Builder().setLumaBitdepth(stream.depth)
                        .setChromaBitdepth(stream.depth).build())
                    .setInitializationData(listOf(csd)).build()
                metrics.hevc = stream
            }
            is FlvEvent.AacConfig -> {
                require(audio == null)
                audioId = event.id
                audio = Format.Builder().setSampleMimeType(MimeTypes.AUDIO_AAC)
                    .setSampleRate(event.sampleRate).setChannelCount(event.channels)
                    .setInitializationData(listOf(event.asc)).build()
            }
            is FlvEvent.Sample -> {
                if (event.video) metrics.videoPacket(event.ptsUs, event.keyframe)
                require(event.timeline == 0L)
                require(event.configId == if (event.video) videoId else audioId)
                input.observeSample(event.video)
                val queue = if (event.video) input.video else input.audio
                if (!queue.disabled) {
                    val format = checkNotNull(if (event.video) video else audio)
                    queue.put(Sample(event.ptsUs, format, event.data), event.keyframe)
                }
            }
            FlvEvent.VideoEnd -> Unit // 后面可能还有音频，流结束由 finish 确认。
        }
        return true
    }
}
