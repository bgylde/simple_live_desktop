package org.simplelive.player

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.extractor.DefaultExtractorsFactory
import androidx.media3.extractor.Extractor
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.ExtractorsFactory
import androidx.media3.extractor.ForwardingExtractor
import androidx.media3.extractor.ForwardingExtractorOutput
import androidx.media3.extractor.ForwardingTrackOutput
import androidx.media3.extractor.TrackOutput

/** 观察连续输入中首条视频轨的解封装时间。保留 Media3 探测顺序，不复制样本数据。 */
@OptIn(UnstableApi::class)
internal class ObservedExtractors(
    private val metrics: Metrics,
    private val factory: ExtractorsFactory = DefaultExtractorsFactory(),
) : ExtractorsFactory by factory {
    override fun createExtractors() = observe(factory.createExtractors())

    override fun createExtractors(uri: Uri, responseHeaders: Map<String, List<String>>) =
        observe(factory.createExtractors(uri, responseHeaders))

    private fun observe(original: Array<Extractor>): Array<Extractor> = Array(original.size) { index ->
        object : ForwardingExtractor(original[index]) {
            override fun init(output: ExtractorOutput) {
                super.init(ObservedExtractorOutput(output, metrics::videoPacket))
            }
        }
    }
}

internal fun interface VideoPacketObserver {
    fun sample(timeUs: Long, keyframe: Boolean)
}

/** 每个解封装器在 init 时独立选择首条视频轨。只有本次播放尝试的计时器跨分片保留。 */
@OptIn(UnstableApi::class)
internal class ObservedExtractorOutput(
    output: ExtractorOutput,
    private val observer: VideoPacketObserver,
) : ForwardingExtractorOutput(output) {
    private var videoId: Int? = null

    override fun track(id: Int, type: Int): TrackOutput {
        val track = super.track(id, type)
        if (type != C.TRACK_TYPE_VIDEO || (videoId != null && videoId != id)) return track
        videoId = id
        return object : ForwardingTrackOutput(track) {
            override fun sampleMetadata(
                timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?,
            ) {
                if (size > 0) observer.sample(timeUs, flags and C.BUFFER_FLAG_KEY_FRAME != 0)
                super.sampleMetadata(timeUs, flags, size, offset, cryptoData)
            }
        }
    }
}
