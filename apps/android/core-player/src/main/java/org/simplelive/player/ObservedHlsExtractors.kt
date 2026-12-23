package org.simplelive.player

import android.net.Uri
import androidx.annotation.OptIn
import androidx.media3.common.Format
import androidx.media3.common.util.TimestampAdjuster
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.analytics.PlayerId
import androidx.media3.exoplayer.hls.DefaultHlsExtractorFactory
import androidx.media3.exoplayer.hls.HlsExtractorFactory
import androidx.media3.exoplayer.hls.HlsMediaChunkExtractor
import androidx.media3.extractor.ExtractorInput
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.text.SubtitleParser
import java.io.IOException

/** 本地 HLS 清单由 Media3 负责分片选择、时间戳调整和探测，只观察下游样本元数据。 */
@OptIn(UnstableApi::class)
internal class ObservedHlsExtractors(
    private val observer: VideoPacketObserver,
) : HlsExtractorFactory {
    private val factory = DefaultHlsExtractorFactory()

    override fun setSubtitleParserFactory(subtitleParserFactory: SubtitleParser.Factory) = apply {
        factory.setSubtitleParserFactory(subtitleParserFactory)
    }

    override fun experimentalParseSubtitlesDuringExtraction(parseSubtitlesDuringExtraction: Boolean) = apply {
        factory.experimentalParseSubtitlesDuringExtraction(parseSubtitlesDuringExtraction)
    }

    override fun experimentalSetCodecsToParseWithinGopSampleDependencies(codecs: Int) = apply {
        factory.experimentalSetCodecsToParseWithinGopSampleDependencies(codecs)
    }

    override fun getOutputTextFormat(sourceFormat: Format): Format = factory.getOutputTextFormat(sourceFormat)

    @Throws(IOException::class)
    override fun createExtractor(
        uri: Uri,
        format: Format,
        muxedCaptionFormats: List<Format>?,
        timestampAdjuster: TimestampAdjuster,
        responseHeaders: Map<String, List<String>>,
        sniffingExtractorInput: ExtractorInput,
        playerId: PlayerId,
    ): HlsMediaChunkExtractor = ObservedHlsChunk(
        factory.createExtractor(uri, format, muxedCaptionFormats, timestampAdjuster, responseHeaders,
            sniffingExtractorInput, playerId),
        observer,
    )
}

/** TS 与 fMP4 可复用同一实例。重建时只包装新实例，截断后的 seek 仍交给原解封装器。 */
@OptIn(UnstableApi::class)
internal class ObservedHlsChunk(
    private val chunk: HlsMediaChunkExtractor,
    private val observer: VideoPacketObserver,
) : HlsMediaChunkExtractor by chunk {
    override fun init(output: ExtractorOutput) = chunk.init(ObservedExtractorOutput(output, observer))

    override fun recreate(): HlsMediaChunkExtractor = ObservedHlsChunk(chunk.recreate(), observer)
}
