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
import java.io.IOException

/**
 * FLV 的 AAC 通常只有一段，AVC 常由 4 字节 Annex B 起始码和一个 NAL 组成。
 * 这两种情况下直接把填好的数组交给队列。多 NAL 才需要扩容，已入队的数组永不复用。
 */
internal class FlvSampleBuffer {
    private val prefix = ByteArray(4)
    private var data = prefix
    private var size = 0
    private var skipped = false

    fun append(bytes: ByteArray, offset: Int, length: Int, disabled: Boolean = false) {
        val limit = 4 * 1024 * 1024
        require(length in 0..limit - size && offset in 0..bytes.size - length)
        // 仅听音频时仍要校验长度。即使中途恢复画面，也不能提交缺少头部的半个包。
        if (disabled || skipped) {
            skipped = true
            size += length
            return
        }
        val needed = size + length
        if (needed > data.size) {
            val capacity = if (data === prefix) needed else maxOf(needed, minOf(limit, data.size * 2))
            data = ByteArray(capacity).also { data.copyInto(it, endIndex = size) }
        }
        bytes.copyInto(data, size, offset, offset + length)
        size = needed
    }

    fun take(expected: Int): ByteArray? {
        require(expected == size)
        val sample = when {
            skipped -> null
            data !== prefix && data.size == size -> data
            else -> data.copyOf(size)
        }
        data = prefix
        size = 0
        skipped = false
        return sample
    }
}

/** Media3 仅为文件头声明的轨道创建读取器。直播有时漏标 AAC，保留真实声明供无音轨判断。 */
@OptIn(UnstableApi::class)
internal class FlvHeaderReader(private val source: DataReader) : DataReader {
    private var remaining = 5
    var originalFlags = 0
        private set

    override fun read(buffer: ByteArray, offset: Int, length: Int): Int {
        val count = source.read(buffer, offset, length)
        if (remaining > 0 && count > 0) {
            if (remaining <= count) {
                val index = offset + remaining - 1
                originalFlags = buffer[index].toInt()
                if (originalFlags == 1) buffer[index] = 5
            }
            remaining -= count
        }
        return count
    }
}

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
    private var audioProbe = 0

    fun cancel() { rust?.cancel() }

    fun acceptHeader(hasAudio: Boolean, hasVideo: Boolean) {
        require(hasVideo)
        if (hasAudio) return
        // 有画面时沿用无声视频的提示，解码器配置成功后由实际音轨覆盖。
        // 从听直播起播时先等一小段视频，不能单凭头部标记拒绝真实音轨。
        if (video.disabled) audioProbe = 32 else metrics.noAudio()
    }

    fun observeSample(isVideo: Boolean) {
        if (audioProbe == 0) return
        if (!isVideo) {
            audioProbe = 0
        } else if (--audioProbe == 0) {
            metrics.noAudio()
            if (video.disabled) throw StreamFailure(PlaybackIssue(FailureStage.DEMUX, FailureReason.NO_AUDIO))
        }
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
            val reader = FlvHeaderReader(data)
            val input = DefaultExtractorInput(reader, 0L, length)
            val header = ByteArray(9)
            input.peekFully(header, 0, header.size)
            require(header.decodeToString(0, 3) == "FLV")
            val flags = reader.originalFlags
            acceptHeader(flags and 4 != 0, flags and 1 != 0)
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
        private val buffer = FlvSampleBuffer()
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
            require(length <= data.bytesLeft())
            buffer.append(data.data, data.position, length, isVideo && video.disabled)
            data.skipBytes(length)
        }

        override fun sampleMetadata(timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?) {
            require(offset == 0 && cryptoData == null)
            val bytes = buffer.take(size)
            observeSample(isVideo)
            val keyframe = isVideo && flags and C.BUFFER_FLAG_KEY_FRAME != 0
            if (isVideo) metrics.videoPacket(timeUs, keyframe)
            val queue = if (isVideo) video else audio
            if (bytes != null && !queue.disabled) queue.put(Sample(timeUs, format, bytes), keyframe)
        }
    }
}
