package org.simplelive.player

import android.content.Context
import android.os.Build
import android.os.SystemClock
import android.view.Surface
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.Format
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.common.Tracks
import androidx.media3.common.VideoSize
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.DecoderCounters
import androidx.media3.exoplayer.DecoderReuseEvaluation
import androidx.media3.exoplayer.DefaultLoadControl
import androidx.media3.exoplayer.DefaultRenderersFactory
import androidx.media3.exoplayer.ExoPlaybackException
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.analytics.AnalyticsListener
import androidx.media3.exoplayer.analytics.AnalyticsListener.EventTime
import androidx.media3.exoplayer.hls.HlsMediaSource
import androidx.media3.exoplayer.mediacodec.MediaCodecAdapter
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector
import androidx.media3.exoplayer.source.ProgressiveMediaSource
import androidx.media3.exoplayer.upstream.DefaultLoadErrorHandlingPolicy
import androidx.media3.exoplayer.upstream.LoadErrorHandlingPolicy
import androidx.media3.exoplayer.video.VideoFrameMetadataListener
import java.io.IOException

internal interface Output : AutoCloseable {
    fun start(surface: Surface?)
    /** null 保留同一输入和音频时钟，只关闭视频轨。 */
    fun videoSurface(surface: Surface?)
    /** 更新诊断，并返回有音频输出证据的播放位置。 */
    fun sample(): Long?
    fun firstFrameStalled(): Boolean = false
    fun videoFailure(reason: Fault): Fault = reason
}

internal interface OutputEvents {
    fun playing()
    fun buffering()
    fun failed(issue: PlaybackIssue)
    fun ended()
}

/** 保留数据源包装的 OPEN / READ。其余按 Media3 的公开错误类别归类，不解析异常文本。 */
internal fun media3Issue(code: Int, local: Boolean, rendererMime: String? = null): PlaybackIssue {
    val decoderStage = when {
        rendererMime?.startsWith("video/") == true -> FailureStage.VIDEO_OUTPUT
        rendererMime?.startsWith("audio/") == true -> FailureStage.AUDIO_OUTPUT
        else -> FailureStage.DECODER
    }
    return when (code) {
        PlaybackException.ERROR_CODE_TIMEOUT -> PlaybackIssue(FailureStage.OUTPUT, FailureReason.TIMEOUT)
        PlaybackException.ERROR_CODE_PARSING_CONTAINER_MALFORMED,
        PlaybackException.ERROR_CODE_PARSING_MANIFEST_MALFORMED ->
            PlaybackIssue(FailureStage.DEMUX, FailureReason.MALFORMED)
        PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED,
        PlaybackException.ERROR_CODE_PARSING_MANIFEST_UNSUPPORTED ->
            PlaybackIssue(FailureStage.DEMUX, FailureReason.UNSUPPORTED)
        PlaybackException.ERROR_CODE_DECODER_INIT_FAILED,
        PlaybackException.ERROR_CODE_DECODER_QUERY_FAILED ->
            PlaybackIssue(decoderStage, FailureReason.DECODER_INIT)
        PlaybackException.ERROR_CODE_DECODING_FORMAT_EXCEEDS_CAPABILITIES,
        PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED ->
            PlaybackIssue(decoderStage, FailureReason.UNSUPPORTED)
        in 2000..2999 -> PlaybackIssue(FailureStage.READ, if (local) FailureReason.FORMAT else FailureReason.NETWORK)
        in 3000..3999 -> PlaybackIssue(FailureStage.DEMUX, FailureReason.FORMAT)
        in 4000..4999 -> PlaybackIssue(decoderStage, FailureReason.DECODING)
        in 5000..5999 -> PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT)
        else -> PlaybackIssue(FailureStage.OUTPUT, FailureReason.FORMAT)
    }
}

/** release 消息在播放线程上排队时，正在初始化的渲染器仍可能依次尝试已选好的解码器。 */
@OptIn(UnstableApi::class)
internal class Media3CodecFactory(private val delegate: MediaCodecAdapter.Factory) : MediaCodecAdapter.Factory {
    @Volatile private var retiring = false

    fun retire() { retiring = true }

    override fun createAdapter(configuration: MediaCodecAdapter.Configuration): MediaCodecAdapter {
        // 只阻止后续创建。不持锁等待驱动，也不干预已进入驱动的调用和 Media3 自己的清理。
        if (retiring) throw IOException("播放输出已关闭")
        return delegate.createAdapter(configuration)
    }
}

@OptIn(UnstableApi::class)
private class LiveRenderers(context: Context) : DefaultRenderersFactory(context) {
    val codecs = Media3CodecFactory(super.getCodecAdapterFactory())
    override fun getCodecAdapterFactory(): MediaCodecAdapter.Factory = codecs
}

/** Media3 保留自己的渲染时钟，所有重试由 LivePlayer 串行处理。 */
@OptIn(UnstableApi::class)
internal class Media3Output(
    context: Context,
    private val source: AttemptInput,
    private val metrics: Metrics,
    private val events: OutputEvents,
    private val releases: OutputReleases,
    private val blockHevc: Boolean = false,
    private val hardwareHevcOnly: Boolean = false,
    private val muted: Boolean = false,
) : Output, AnalyticsListener {
    @Volatile private var target: Surface? = null
    private var videoReady = false
    private val frameListener = VideoFrameMetadataListener { _, _, _, _ ->
        if (target != null) metrics.submitted()
    }
    private var audioBuffers = 0
    private var videoCounters: DecoderCounters? = null
    private val drops = DropTotal()
    private val startup = FirstFrameWatchdog()
    private val renderers = LiveRenderers(context).apply {
        setEnableDecoderFallback(true)
        // Rust FLV 失败后只让兼容后端尝试其他编码，不能绕过用户的 HEVC 软解限制。
        if (blockHevc || hardwareHevcOnly) setMediaCodecSelector { mime, secure, tunneled ->
            // 自动降档也不能授予 HEVC 软件解码权限。旧 API 无法证实硬解能力。
            when {
                mime != MimeTypes.VIDEO_H265 -> MediaCodecSelector.DEFAULT.getDecoderInfos(mime, secure, tunneled)
                blockHevc || Build.VERSION.SDK_INT < 29 -> emptyList()
                else -> MediaCodecSelector.DEFAULT.getDecoderInfos(mime, secure, tunneled)
                    .filter { it.hardwareAccelerated && !it.softwareOnly }
            }
        }
    }
    private val player = ExoPlayer.Builder(context, renderers)
        .setLoadControl(
            DefaultLoadControl.Builder()
                .setBufferDurationsMs(FirstFrameWatchdog.MEDIA3_MIN_BUFFER_MS, 4_000, 250, 700)
                // 保留当前位置之前最近的关键帧。重新启用视频轨时可在现有压缩队列内
                // 定位，避免 ProgressiveMediaPeriod 回到流起点并再次打开直播读取句柄。
                .setBackBuffer(0, true)
                .setTargetBufferBytes(12 * 1024 * 1024)
                .build()
        )
        .build()

    private object NoRetry : DefaultLoadErrorHandlingPolicy(0) {
        override fun getRetryDelayMsFor(loadErrorInfo: LoadErrorHandlingPolicy.LoadErrorInfo) = C.TIME_UNSET
    }

    override fun start(surface: Surface?) {
        if (muted) player.volume = 0f
        player.addAnalyticsListener(this)
        player.setVideoFrameMetadataListener(frameListener)
        videoSurface(surface)
        val item = MediaItem.fromUri(source.uri)
        val media = if (source.playlist) {
            metrics.container = "HLS"
            HlsMediaSource.Factory(source)
                .setExtractorFactory(ObservedHlsExtractors(metrics::videoPacket))
                .setLoadErrorHandlingPolicy(NoRetry)
                .createMediaSource(item)
        } else {
            if (source.demo) metrics.container = "FLV"
            ProgressiveMediaSource.Factory(source, ObservedExtractors(metrics))
                .setLoadErrorHandlingPolicy(NoRetry).createMediaSource(item)
        }
        if (source.demo) player.repeatMode = Player.REPEAT_MODE_ONE
        player.setMediaSource(media)
        player.prepare()
        player.play()
    }

    override fun videoSurface(surface: Surface?) {
        startup.reset()
        target = surface
        videoReady = false
        metrics.frames.resetWindow()
        if (surface != null) player.setVideoSurface(surface)
        player.trackSelectionParameters = player.trackSelectionParameters.buildUpon()
            .setTrackTypeDisabled(C.TRACK_TYPE_VIDEO, surface == null)
            .build()
        if (surface == null) player.clearVideoSurface()
    }

    override fun onPlaybackStateChanged(eventTime: EventTime, state: Int) {
        when (state) {
            Player.STATE_BUFFERING -> if (target != null) events.buffering()
            Player.STATE_READY -> if (videoReady) events.playing()
            Player.STATE_ENDED -> events.ended()
        }
    }

    override fun onRenderedFirstFrame(eventTime: EventTime, output: Any, renderTimeMs: Long) {
        if (output !== target) return
        videoReady = true
        readDrops()
        // 只报告首帧。再次进入 READY 也可能重复触发，不用两次首帧估算帧间隔。
        if (!metrics.frames.started()) metrics.renderedAtMs(renderTimeMs)
        events.playing()
    }

    override fun onVideoSizeChanged(eventTime: EventTime, videoSize: VideoSize) {
        if (videoSize.height > 0) {
            metrics.aspect = videoSize.width * videoSize.pixelWidthHeightRatio / videoSize.height
            if (player.isPlaying && videoReady) events.playing()
        }
    }

    override fun onTracksChanged(eventTime: EventTime, tracks: Tracks) {
        val video = tracks.groups.filter { it.type == C.TRACK_TYPE_VIDEO }
        val audio = tracks.containsType(C.TRACK_TYPE_AUDIO)
        if (video.isNotEmpty() || audio) metrics.audioOnlySource = video.isEmpty()
        // Media3 可在没有可用视频解码器时继续单独播放音频。仅当所有视频轨都明确
        // 不受支持时提前换线。未选中、加密限制和暂时没有视频轨均不能单独作为证据。
        if (target != null && video.isNotEmpty() && !tracks.isTypeSelected(C.TRACK_TYPE_VIDEO) &&
            video.all { group -> (0 until group.length).all { i ->
                when (group.getTrackSupport(i)) {
                    C.FORMAT_UNSUPPORTED_TYPE, C.FORMAT_UNSUPPORTED_SUBTYPE, C.FORMAT_EXCEEDS_CAPABILITIES -> true
                    else -> false
                }
            } }
        ) {
            val hevc = (blockHevc || hardwareHevcOnly) && video.any { group ->
                (0 until group.length).any { group.getTrackFormat(it).sampleMimeType == MimeTypes.VIDEO_H265 }
            }
            events.failed(if (hevc) PlaybackIssue(FailureStage.DECODER, FailureReason.HEVC_UNAVAILABLE)
                else PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.UNSUPPORTED))
            return
        }
        if (video.isNotEmpty() && !audio) metrics.noAudio()
    }

    override fun onVideoInputFormatChanged(eventTime: EventTime, format: Format, evaluation: DecoderReuseEvaluation?) {
        metrics.videoFormat(format)
    }

    override fun onAudioInputFormatChanged(eventTime: EventTime, format: Format, evaluation: DecoderReuseEvaluation?) {
        metrics.audioFormat(format)
    }

    override fun onVideoDecoderInitialized(eventTime: EventTime, decoderName: String, initializedTimestampMs: Long, initializationDurationMs: Long) {
        startup.reset()
        metrics.video = decoderName
    }

    override fun onAudioDecoderInitialized(eventTime: EventTime, decoderName: String, initializedTimestampMs: Long, initializationDurationMs: Long) {
        startup.reset()
        metrics.audio = decoderName
    }

    override fun onVideoEnabled(eventTime: EventTime, counters: DecoderCounters) {
        videoCounters = counters
        drops.begin()
        readDrops()
    }

    override fun onVideoDisabled(eventTime: EventTime, counters: DecoderCounters) {
        if (videoCounters === counters) {
            startup.reset()
            readDrops()
            videoCounters = null
        }
    }

    // onDroppedVideoFrames 会批量上报。直接读累计计数，避免最后一小批漏计或重复累加。
    private fun readDrops() {
        val counters = videoCounters ?: return
        counters.ensureUpdated()
        drops.sample(counters.droppedBufferCount)
        metrics.drops = drops.count
    }

    override fun onPlayerError(eventTime: EventTime, error: PlaybackException) {
        val mime = (error as? ExoPlaybackException)?.rendererFormat?.sampleMimeType
        events.failed(error.mediaIssue(media3Issue(error.errorCode, source.demo, mime)))
    }

    private fun DecoderCounters?.active(name: String): Boolean {
        if (this == null || name.isBlank()) return false
        ensureUpdated()
        return decoderInitCount > decoderReleaseCount
    }

    override fun firstFrameStalled(): Boolean {
        if (target?.isValid != true || videoReady) {
            startup.reset()
            return false
        }
        return try {
            val tracks = player.currentTracks
            startup.sample(
                metrics.elapsedMs(), metrics.keyframeMs >= 0,
                videoReady = tracks.isTypeSelected(C.TRACK_TYPE_VIDEO) && videoCounters.active(metrics.video),
                audioReady = !tracks.containsType(C.TRACK_TYPE_AUDIO) ||
                    (tracks.isTypeSelected(C.TRACK_TYPE_AUDIO) && player.audioDecoderCounters.active(metrics.audio)),
                bufferedMs = player.totalBufferedDuration,
                frames = metrics.frames.snapshot(),
            )
        } catch (_: IllegalStateException) {
            startup.reset()
            false
        }
    }

    override fun sample(): Long? {
        if (!videoReady && target != null) firstFrameStalled()
        readDrops()
        metrics.bufferedMs = player.totalBufferedDuration
        val audio = player.audioDecoderCounters ?: return null
        audio.ensureUpdated()
        val previous = audioBuffers
        audioBuffers = audio.renderedOutputBufferCount
        return if (player.isPlaying && audioBuffers > previous) player.currentPosition else null
    }

    override fun close() {
        renderers.codecs.retire()
        target = null
        val playback = player.playbackLooper.thread
        try {
            readDrops()
            player.removeAnalyticsListener(this)
            player.clearVideoFrameMetadataListener(frameListener)
            player.pause()
        } finally {
            // release 有自己的超时，返回时渲染器并不一定已销毁。
            try {
                player.release()
            } finally {
                releases.track(playback, SystemClock.uptimeMillis())
            }
        }
    }
}
