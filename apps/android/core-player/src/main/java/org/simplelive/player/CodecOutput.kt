package org.simplelive.player

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Handler
import android.os.SystemClock
import android.view.Surface
import androidx.annotation.OptIn
import androidx.media3.common.Format
import androidx.media3.common.util.UnstableApi
import java.nio.ByteBuffer

// 继续处理未写完的音频或等待呈现的视频。格式事件可能紧邻首帧，仅再查一次，
// 驱动持续报告格式变化时也要把控制权交还给消息循环。
internal inline fun pollDecoderOutput(pending: Int, dequeue: () -> Int, onFormat: () -> Unit): Int {
    if (pending >= 0) return pending
    repeat(2) {
        val index = dequeue()
        if (index != MediaCodec.INFO_OUTPUT_FORMAT_CHANGED) return index
        onFormat()
    }
    return MediaCodec.INFO_TRY_AGAIN_LATER
}

/** 仅重试系统明确标记为临时故障的音频出队操作。等待下一轮 pump，避免在控制线程忙等。 */
internal class AudioOutputPoll {
    private var retries = 0

    inline fun dequeue(poll: () -> Int, transient: (IllegalStateException) -> Boolean): Int {
        val index = try {
            poll()
        } catch (failure: IllegalStateException) {
            if (retries >= 2 || !transient(failure)) throw failure
            retries++
            return MediaCodec.INFO_TRY_AGAIN_LATER
        }
        // 格式通知和空轮询都不能证明解码器恢复了输出。
        if (index >= 0) retries = 0
        return index
    }
}

/** 旧解码器可能先通知 AAC 初值，再通知实际输出格式。只在非空 PCM 到达时建轨或复核。 */
internal class PcmTrack<T : Any> {
    var current: T? = null
        private set
    private var pending = true

    fun formatChanged() { pending = true }

    inline fun forPcm(prepare: () -> T): T {
        if (pending) {
            current = prepare()
            pending = false
        }
        return checkNotNull(current)
    }
}

/**
 * 实验性 FLV 路径。读流线程只生产压缩包，控制线程独占两个解码器及 AudioTrack。
 * 所有队列和设备操作均为非阻塞，控制命令不必等网络读满或设备播完。
 */
@OptIn(UnstableApi::class)
internal class CodecOutput(
    private val control: Handler,
    source: AttemptInput,
    private val metrics: Metrics,
    private val events: OutputEvents,
    rustFlv: Boolean,
    profile: BufferProfile,
    private val hevcPlatform: HevcPlatform,
    private val allowHevcSoftware: Boolean,
    private val softwareOnly: Boolean,
    private val legacyDemo: Boolean,
    private val muted: Boolean = false,
) : Output, Runnable {
    private val input = FlvInput(source, metrics, events, rustFlv, profile)
    private val gate = BufferGate(profile)
    private val audioStart = AudioStart()
    private val audioPoll = AudioOutputPoll()
    private val reader = Thread(input::read, "SimpleLive-FLV")
    private var surface: Surface? = null
    private var video = Decoder(true, input.video)
    private val audio = Decoder(false, input.audio)
    private var policy: HevcPolicy? = null
    private var selected: HevcDecoder? = null
    private val pcmTrack = PcmTrack<AudioTrack>()
    private val track get() = pcmTrack.current
    private var clock: AudioClock? = null
    private var monotonicOffsetUs: Long? = null
    private var lastFrameMs = 0L
    private var stalled = false
    private var closed = false

    override fun start(surface: Surface?) {
        videoSurface(surface)
        reader.start()
        control.post(this)
    }

    override fun videoSurface(surface: Surface?) {
        this.surface = surface
        input.video.setVideoEnabled(surface != null)
        if (surface == null) {
            releaseDevice { video.release() }
            metrics.startup.videoDetached()
            audioStart.videoDetached()
            policy = null
            selected = null
            video = Decoder(true, input.video)
        }
        lastFrameMs = 0L
        monotonicOffsetUs = null
        metrics.skewMs = null
        stalled = false
        metrics.frames.resetWindow()
    }

    override fun run() {
        if (closed) return
        try {
            if (gate.filling && !gate.ready(
                    SystemClock.elapsedRealtime(),
                    maxOf(input.video.durationUs, input.audio.durationUs),
                    input.audio.peek() != null || input.video.peek() != null,
                    input.audio.blocked || input.video.blocked,
                    input.ended,
                )
            ) {
                control.postDelayed(this, 12)
                return
            }
            metrics.startup.gateReady()
            try {
                audio.pump()
            } catch (failure: Exception) {
                if (failure is AudioOutputFailure) throw failure
                val reason = if (audio.started) FailureReason.FORMAT else FailureReason.DECODER_INIT
                val detail = when {
                    !audio.started -> null
                    failure is java.nio.BufferOverflowException -> "audio_oversize"
                    else -> audio.operation
                }
                events.failed(PlaybackIssue(FailureStage.AUDIO_OUTPUT, reason, detail = detail))
                return
            }
            if (surface != null) {
                try {
                    video.pump()
                } catch (failure: Exception) {
                    if (failure is AudioOutputFailure) throw failure
                    val fault = videoFailure(Fault.FORMAT)
                    val reason = when {
                        fault == Fault.HEVC_UNAVAILABLE -> FailureReason.HEVC_UNAVAILABLE
                        video.started -> FailureReason.DECODING
                        else -> FailureReason.DECODER_INIT
                    }
                    events.failed(PlaybackIssue(FailureStage.VIDEO_OUTPUT, reason, fault))
                    return
                }
            }
            startAudioIfReady()
            if (input.ended && video.finished && audio.finished) {
                events.ended()
                return
            }
            if (lastFrameMs != 0L && !stalled && SystemClock.elapsedRealtime() - lastFrameMs > 1_500) {
                stalled = true
                if (!input.ended && input.audio.peek() == null && input.video.peek() == null) {
                    gate.depleted()
                    monotonicOffsetUs = null
                }
                events.buffering()
            }
            control.postDelayed(this, 6)
        } catch (failure: AudioOutputFailure) {
            events.failed(PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT, detail = failure.detail))
        } catch (_: Exception) {
            events.failed(PlaybackIssue(FailureStage.OUTPUT, FailureReason.FORMAT))
        }
    }

    private class AudioOutputFailure(val detail: String) : Exception()

    // 视频调度也会启动音轨、读播放头。音频设备故障不可触发视频解码回退。
    private inline fun <T> audioOutput(detail: String = "audio_play", block: () -> T): T = try {
        block()
    } catch (_: RuntimeException) {
        throw AudioOutputFailure(detail)
    }

    private fun startAudioIfReady() {
        if (clock == null || audioStart.started ||
            !audioStart.shouldPlay(SystemClock.elapsedRealtime(), surface != null)
        ) return
        audioOutput {
            val output = checkNotNull(track)
            if (muted) check(output.setVolume(0f) == AudioTrack.SUCCESS)
            output.play()
        }
        metrics.startup.audioPlay()
    }

    private fun rendered(ptsUs: Long, timeNs: Long) {
        if (closed) return
        metrics.renderedAtNs(timeNs)
        if (audioStart.confirmsPlayback(ptsUs)) videoProgress(lastFrameMs == 0L)
    }

    private fun videoProgress(first: Boolean = false) {
        lastFrameMs = SystemClock.elapsedRealtime()
        if (first || stalled) {
            stalled = false
            events.playing()
        }
    }

    private fun positionUs(firstVideoUs: Long): Long {
        val output = track
        if (output != null) clock?.let { return it.positionUs(audioOutput { output.playbackHeadPosition }) }
        val now = System.nanoTime() / 1_000
        if (monotonicOffsetUs == null) monotonicOffsetUs = now - firstVideoUs
        return now - checkNotNull(monotonicOffsetUs)
    }

    private fun prepareTrack(format: MediaFormat): AudioTrack {
        val rate = format.getInteger(MediaFormat.KEY_SAMPLE_RATE)
        val channels = format.getInteger(MediaFormat.KEY_CHANNEL_COUNT)
        require(rate in 8_000..96_000 && channels in 1..2)
        val mask = if (channels == 1) AudioFormat.CHANNEL_OUT_MONO else AudioFormat.CHANNEL_OUT_STEREO
        val pcm = AudioFormat.ENCODING_PCM_16BIT
        if (format.containsKey(MediaFormat.KEY_PCM_ENCODING)) {
            val encoding = format.getInteger(MediaFormat.KEY_PCM_ENCODING)
            require(encoding == pcm || encoding == AudioFormat.ENCODING_DEFAULT)
        }
        // 解码器可能重复通知同一输出格式。保留未播放的 PCM 和现有播放头。
        track?.let {
            if (it.sampleRate != rate || it.channelCount != channels) throw AudioOutputFailure("audio_changed")
            return it
        }
        val minBytes = AudioTrack.getMinBufferSize(rate, mask, pcm)
        require(minBytes > 0)
        return AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build())
            .setAudioFormat(AudioFormat.Builder()
                .setEncoding(pcm).setSampleRate(rate).setChannelMask(mask).build())
            .setBufferSizeInBytes(minBytes * 2)
            .build()
    }

    private fun thermalSafe() = legacyDemo || hevcPlatform.thermalSafe()

    override fun videoFailure(reason: Fault): Fault {
        if (metrics.hevc == null) return reason
        return if (selected?.kind == HevcDecoderKind.HARDWARE && policy?.fallback != null &&
            !metrics.hevcRate.exceeded && thermalSafe()
        ) Fault.HEVC_SOFTWARE else Fault.HEVC_UNAVAILABLE
    }

    private fun hevcDecoder(): HevcDecoder? {
        val stream = checkNotNull(metrics.hevc)
        val options = policy ?: HevcPolicy(
            stream, hevcPlatform.candidates(stream), allowHevcSoftware, softwareOnly,
        ).also { policy = it }
        val rate = metrics.hevcRate
        val decision = options.choose(
            SystemClock.elapsedRealtime(), rate, input.video.blocked || input.audio.blocked || input.ended,
            // 仅在准备启用软解时查询温控，避免等待 PTS 期间每轮轮询系统服务。
            ::thermalSafe,
        )
        val candidate = when (decision) {
            HevcPolicy.Decision.HARDWARE -> checkNotNull(options.hardware)
            HevcPolicy.Decision.SOFTWARE -> checkNotNull(options.fallback)
            HevcPolicy.Decision.WAIT -> return null
            HevcPolicy.Decision.REJECT -> error("HEVC unavailable")
        }
        selected = candidate
        return candidate
    }

    private inner class Decoder(private val video: Boolean, private val queue: MediaBuffer<Format>) {
        private var codec: MediaCodec? = null
        var started = false
            private set
        var operation = "audio_decode"
            private set
        private var inputEnded = false
        private var outputEnded = false
        private var catchingUp = false
        private var pending = -1
        private var pcm: ByteBuffer? = null
        private val info = MediaCodec.BufferInfo()
        val finished get() = outputEnded || (codec == null && queue.peek() == null)

        private fun configure(format: Format): MediaCodec? {
            if (video) metrics.startup.requested()
            val mime = checkNotNull(format.sampleMimeType)
            val hevc = video && mime == MediaFormat.MIMETYPE_VIDEO_HEVC
            if (hevc && policy == null) metrics.videoFormat(format)
            val ready = if (hevc) hevcDecoder() ?: return null else null
            val media = if (video) {
                require(format.width in 1..4096 && format.height in 1..4096)
                metrics.aspect = format.width * format.pixelWidthHeightRatio / format.height
                MediaFormat.createVideoFormat(mime, format.width, format.height)
            } else {
                MediaFormat.createAudioFormat(mime, format.sampleRate, format.channelCount)
            }
            format.initializationData.forEachIndexed { index, bytes ->
                media.setByteBuffer("csd-$index", ByteBuffer.wrap(bytes))
            }
            if (video) metrics.startup.creating()
            val decoder = when {
                ready != null -> hevcPlatform.create(ready)
                video -> preferredAvcDecoder(format)?.let { MediaCodec.createByCodecName(it) }
                    ?: MediaCodec.createDecoderByType(mime)
                else -> MediaCodec.createDecoderByType(mime)
            }
            codec = decoder
            if (video) metrics.startup.created()
            decoder.configure(media, if (video) surface else null, null, 0)
            if (video) {
                metrics.startup.configured()
                metrics.video = decoder.name
                if (hevc) metrics.hevcDecoder = selected?.kind else metrics.videoFormat(format)
                if (metrics.drops == null) metrics.drops = 0L
                decoder.setOnFrameRenderedListener({ source, ptsUs, timeNs ->
                    if (source === codec && surface != null) rendered(ptsUs, timeNs)
                }, control)
            } else {
                metrics.audio = decoder.name
                metrics.audioFormat(format)
            }
            decoder.start()
            if (video) metrics.startup.started() else metrics.startup.audioStarted()
            started = true
            return decoder
        }

        private fun pollOutput(decoder: MediaCodec): Boolean {
            pending = pollDecoderOutput(pending, {
                if (video) decoder.dequeueOutputBuffer(info, 0) else {
                    operation = "audio_dequeue"
                    audioPoll.dequeue({ decoder.dequeueOutputBuffer(info, 0) }) {
                        it is MediaCodec.CodecException && it.isTransient
                    }
                }
            }) {
                if (!video) pcmTrack.formatChanged()
            }
            return pending >= 0
        }

        private fun releaseWithoutRendering(decoder: MediaCodec) {
            if (!video) operation = "audio_release"
            decoder.releaseOutputBuffer(pending, false)
        }

        fun pump() {
            if (outputEnded) return
            val decoder = codec ?: configure(queue.peek()?.format ?: return) ?: return
            // 首次出画前避免连续送入多包压缩视频，给音轨、输出与回调留出调度机会。
            // 解码器可能需要多个输入才有输出，未就绪时下轮仍继续送包。
            val budget = when {
                video && !inputEnded && !audioStart.videoReady && pollOutput(decoder) -> 0
                // 首帧迟到或听直播回切时音频仍在推进，立即放开限制追赶音频。
                video && lastFrameMs == 0L && !catchingUp -> 2
                else -> 4
            }
            for (i in 0 until budget) {
                if (inputEnded) break
                val sample = queue.peek()
                if (sample == null && !input.ended) break
                if (!video) operation = "audio_input"
                val slot = decoder.dequeueInputBuffer(0)
                if (slot < 0) break
                if (sample == null) {
                    decoder.queueInputBuffer(slot, 0, 0, 0L, MediaCodec.BUFFER_FLAG_END_OF_STREAM)
                    inputEnded = true
                } else {
                    checkNotNull(decoder.getInputBuffer(slot)).put(sample.bytes)
                    if (!video) operation = "audio_enqueue"
                    decoder.queueInputBuffer(slot, 0, sample.bytes.size, sample.timeUs, 0)
                    if (video) metrics.startup.input()
                    queue.remove()
                }
            }
            for (i in 0 until 4) {
                if (!pollOutput(decoder)) break
                if (info.size == 0 || (!video && info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0)) {
                    releaseWithoutRendering(decoder)
                } else if (video) {
                    val initial = !audioStart.videoReady
                    if (initial) {
                        // 先记录解码输出，音轨启动和读播放头的耗时属于后续调度。
                        metrics.startup.output()
                        audioStart.videoReady = true
                        startAudioIfReady()
                    }
                    val skewUs = info.presentationTimeUs - positionUs(info.presentationTimeUs)
                    if (initial) metrics.startup.skew(if (clock != null && track != null) skewUs else null)
                    if (!audioStart.canScheduleVideo(skewUs)) break
                    // 无音轨时 positionUs 退回单调时钟，该差值不能代表音画同步。
                    metrics.skewMs = if (clock != null && track != null) skewUs / 1_000 else null
                    if (skewUs < -90_000) catchingUp = true
                    if (audioStart.shouldDropVideo(skewUs)) {
                        decoder.releaseOutputBuffer(pending, false)
                        metrics.processedVideoPtsUs = info.presentationTimeUs
                        metrics.drops = (metrics.drops ?: 0L) + 1L
                    } else {
                        val submitNs = System.nanoTime()
                        decoder.releaseOutputBuffer(pending, submitNs + maxOf(0L, skewUs) * 1_000L)
                        metrics.processedVideoPtsUs = info.presentationTimeUs
                        audioStart.videoSubmitted(info.presentationTimeUs, skewUs)
                        metrics.startup.released(metrics.drops)
                        metrics.submitted(submitNs)
                        // 老设备可能合并或漏报渲染回调。首帧必须等回调，之后也参考成功提交。
                        if (lastFrameMs != 0L) videoProgress()
                    }
                } else {
                    operation = "audio_output"
                    val output = pcmTrack.forPcm {
                        audioOutput("audio_track") { prepareTrack(decoder.outputFormat) }
                    }
                    operation = "audio_buffer"
                    val bytes = pcm ?: checkNotNull(decoder.getOutputBuffer(pending)).also { pcm = it }
                    operation = "audio_output"
                    val written = audioOutput("audio_write") {
                        output.write(bytes, bytes.remaining(), AudioTrack.WRITE_NON_BLOCKING).also { check(it >= 0) }
                    }
                    if (written > 0 && clock == null) {
                        metrics.startup.pcm()
                        clock = AudioClock(info.presentationTimeUs, output.sampleRate)
                    }
                    if (bytes.hasRemaining()) break
                    pcm = null
                    releaseWithoutRendering(decoder)
                }
                pending = -1
                if (info.flags and MediaCodec.BUFFER_FLAG_END_OF_STREAM != 0) {
                    outputEnded = true
                    break
                }
            }
        }

        fun release() {
            // 即使驱动在释放时抛错，旧实例的迟到回调也不能标记新 Surface 已出画。
            val old = codec
            codec = null
            old?.release()
        }
    }

    override fun sample(): Long? {
        if (selected != null && selected?.kind != HevcDecoderKind.HARDWARE &&
            (!metrics.hevcRate.accepted || !thermalSafe())
        ) {
            events.failed(PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.HEVC_UNAVAILABLE))
            return null
        }
        metrics.bufferedMs = (if (surface == null) input.audio else input.video).durationUs / 1_000L
        val output = track ?: return null
        return try {
            if (output.playState != AudioTrack.PLAYSTATE_PLAYING) return null
            clock?.positionUs(output.playbackHeadPosition)?.div(1_000)
        } catch (_: RuntimeException) {
            events.failed(PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT, detail = "audio_play"))
            null
        }
    }

    private inline fun releaseDevice(block: () -> Unit) {
        try {
            block()
        } catch (_: IllegalStateException) {
            // 设备可能刚被系统回收，单个驱动异常不能阻止其他资源的释放。
        }
    }

    override fun close() {
        if (closed) return
        closed = true
        control.removeCallbacks(this)
        releaseDevice { track?.pause() }
        releaseDevice { track?.flush() }
        releaseDevice { track?.release() }
        releaseDevice { input.cancel() }
        reader.interrupt()
        releaseDevice { audio.release() }
        releaseDevice { video.release() }
    }
}
