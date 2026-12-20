package org.simplelive.player

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.DataReader
import androidx.media3.common.Format
import androidx.media3.common.MimeTypes
import androidx.media3.common.ParserException
import androidx.media3.common.util.ParsableByteArray
import androidx.media3.common.util.UnstableApi
import androidx.media3.datasource.DataSpec
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.PositionHolder
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.TrackOutput
import androidx.media3.extractor.flv.FlvExtractor
import java.io.ByteArrayOutputStream
import java.io.IOException

/** 两种 FLV 解封装共用同一个输入、队列、取消路径与重试预算。 */
@OptIn(UnstableApi::class)
internal class FlvInput(
    private val source: AttemptInput,
    private val metrics: Metrics,
    private val events: OutputEvents,
    rustFlv: Boolean = false,
    profile: BufferProfile = BufferProfile.BALANCED,
) : ExtractorOutput {
    val audio = MediaBuffer<Format>(512 * 1024, profile.capacityMs * 1_000L)
    val video = MediaBuffer<Format>(8 * 1024 * 1024, profile.capacityMs * 1_000L)
    @Volatile var ended = false
        private set
    private val rust = if (rustFlv) RustFlvInput(this, metrics) else null

    fun cancel() { rust?.cancel() }

    fun acceptHeader(hasAudio: Boolean, hasVideo: Boolean): Boolean {
        require(hasVideo)
        if (hasAudio) return true
        metrics.noAudio()
        if (!video.disabled) return true
        events.failed(PlaybackIssue(FailureStage.DEMUX, FailureReason.NO_AUDIO))
        return false
    }

    fun read() {
        val data = source.createDataSource()
        var extractor: FlvExtractor? = null
        try {
            val length = data.open(DataSpec(source.uri))
            if (source.demo) metrics.container = "flv"
            if (metrics.container != "flv") {
                events.failed(PlaybackIssue(FailureStage.DEMUX, FailureReason.UNSUPPORTED))
                return
            }
            if (rust != null) {
                ended = rust.read(data)
                return
            }
            val input = DefaultExtractorInput(data, 0L, length)
            val header = ByteArray(9)
            input.peekFully(header, 0, header.size)
            require(header.decodeToString(0, 3) == "FLV")
            val flags = header[4].toInt()
            if (!acceptHeader(flags and 4 != 0, flags and 1 != 0)) return
            input.resetPeekPosition()
            extractor = FlvExtractor()
            extractor.init(this)
            val holder = PositionHolder()
            while (!Thread.currentThread().isInterrupted) {
                when (extractor.read(input, holder)) {
                    Extractor.RESULT_END_OF_INPUT -> {
                        ended = true
                        return
                    }
                    Extractor.RESULT_CONTINUE -> Unit
                    else -> error("unseekable")
                }
            }
        } catch (_: InterruptedException) {
            // 切台或退出，解除队列背压。
        } catch (error: ParserException) {
            val reason = if (error.contentIsMalformed) FailureReason.MALFORMED else FailureReason.UNSUPPORTED
            events.failed(error.mediaIssue(PlaybackIssue(FailureStage.DEMUX, reason)))
        } catch (error: Exception) {
            val fallback = if (error is IOException && !source.demo) {
                PlaybackIssue(FailureStage.READ, FailureReason.NETWORK)
            } else PlaybackIssue(FailureStage.DEMUX, FailureReason.FORMAT)
            events.failed(error.mediaIssue(fallback))
        } finally {
            extractor?.release()
            try {
                data.close()
            } catch (_: IOException) {
                // 关闭旧输入不会改变当前线路的故障分类。
            }
        }
    }

    override fun endTracks() {}
    override fun seekMap(seekMap: SeekMap) {}
    override fun track(id: Int, type: Int): TrackOutput = Track(type == C.TRACK_TYPE_VIDEO)

    private inner class Track(private val isVideo: Boolean) : TrackOutput {
        private val buffer = ByteArrayOutputStream()
        private lateinit var format: Format

        override fun format(format: Format) {
            require(format.sampleMimeType == if (isVideo) MimeTypes.VIDEO_H264 else MimeTypes.AUDIO_AAC)
            this.format = format
        }

        override fun sampleData(input: DataReader, length: Int, allowEndOfInput: Boolean, sampleDataPart: Int): Int {
            // FlvExtractor 将完整的 tag 经下方 ParsableByteArray 重载传入。
            throw UnsupportedOperationException()
        }

        override fun sampleData(data: ParsableByteArray, length: Int, sampleDataPart: Int) {
            require(length in 0..minOf(data.bytesLeft(), 4 * 1024 * 1024 - buffer.size()))
            buffer.write(data.data, data.position, length)
            data.skipBytes(length)
        }

        override fun sampleMetadata(timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?) {
            require(offset == 0 && cryptoData == null && buffer.size() == size)
            val keyframe = isVideo && flags and C.BUFFER_FLAG_KEY_FRAME != 0
            if (isVideo) metrics.videoPacket(timeUs, keyframe)
            val queue = if (isVideo) video else audio
            if (!queue.disabled) queue.put(Sample(timeUs, format, buffer.toByteArray()), keyframe)
            buffer.reset()
        }
    }
}
