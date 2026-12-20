package org.simplelive.player

import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.hls.HlsMediaChunkExtractor
import androidx.media3.extractor.DefaultExtractorInput
import androidx.media3.extractor.DiscardingTrackOutput
import androidx.media3.extractor.ExtractorInput
import androidx.media3.extractor.ExtractorOutput
import androidx.media3.extractor.ForwardingTrackOutput
import androidx.media3.extractor.SeekMap
import androidx.media3.extractor.TrackOutput
import org.junit.Assert.*
import org.junit.Test
import java.io.IOException

@OptIn(UnstableApi::class)
class ObservedHlsExtractorsTest {
    private class Chunk(val reuse: Boolean = false, val packed: Boolean = false) : HlsMediaChunkExtractor {
        lateinit var output: ExtractorOutput
        var next: Chunk? = null
        var truncated = 0
        var reads = 0
        val failure = IOException()

        override fun init(output: ExtractorOutput) { this.output = output }
        override fun isReusable() = reuse
        override fun isPackedAudioExtractor() = packed
        override fun recreate() = checkNotNull(next)
        override fun onTruncatedSegmentParsed() { truncated++ }
        override fun read(input: ExtractorInput): Boolean {
            if (++reads == 1) return false
            throw failure
        }
    }

    private class Sink : ExtractorOutput {
        var ended = false
        var map: SeekMap? = null
        val samples = mutableListOf<Long>()
        val track = object : ForwardingTrackOutput(DiscardingTrackOutput()) {
            override fun sampleMetadata(
                timeUs: Long, flags: Int, size: Int, offset: Int, cryptoData: TrackOutput.CryptoData?,
            ) {
                samples.add(timeUs)
                assertEquals(7, offset)
            }
        }
        override fun track(id: Int, type: Int): TrackOutput = track
        override fun seekMap(seekMap: SeekMap) { map = seekMap }
        override fun endTracks() { ended = true }
    }

    @Test fun observesOnlyNonEmptySamplesOfTheFirstVideoTrackAndForwardsEverySample() {
        val sink = Sink()
        val chunk = Chunk(reuse = true)
        val seen = mutableListOf<Pair<Long, Boolean>>()
        ObservedHlsChunk(chunk) { pts, key -> seen.add(pts to key) }.init(sink)
        val output = chunk.output
        assertSame(sink.track, output.track(1, C.TRACK_TYPE_AUDIO))
        assertSame(sink.track, output.track(2, C.TRACK_TYPE_TEXT))
        val video = output.track(3, C.TRACK_TYPE_VIDEO)
        assertSame(sink.track, output.track(4, C.TRACK_TYPE_VIDEO))
        video.sampleMetadata(0, C.BUFFER_FLAG_KEY_FRAME, 0, 7, null)
        video.sampleMetadata(10, C.BUFFER_FLAG_KEY_FRAME, 4, 7, null)
        output.track(3, C.TRACK_TYPE_VIDEO).sampleMetadata(20, 0, 4, 7, null)
        assertEquals(listOf(10L to true, 20L to false), seen)
        assertEquals(listOf(0L, 10L, 20L), sink.samples)
        val map = SeekMap.Unseekable(1_000_000)
        output.seekMap(map)
        output.endTracks()
        assertSame(map, sink.map)
        assertTrue(sink.ended)
    }

    @Test fun recreatedChunkSelectsItsOwnVideoIdAndContinuesTheSamePtsWindow() {
        val timing = PacketTiming()
        val first = Chunk()
        val second = Chunk(reuse = true)
        first.next = second
        val observed = ObservedHlsChunk(first) { pts, _ -> timing.video(pts) }
        assertFalse(observed.isReusable())
        val sink = Sink()
        observed.init(sink)
        val video = first.output.track(9, C.TRACK_TYPE_VIDEO)
        repeat(13) { video.sampleMetadata(it * 40_000L, 0, 5, 7, null) }
        assertNull(timing.fps)
        val recreated = observed.recreate()
        assertTrue(recreated.isReusable())
        assertFalse(recreated.isPackedAudioExtractor())
        recreated.init(sink)
        val next = second.output.track(12, C.TRACK_TYPE_VIDEO)
        repeat(13) { next.sampleMetadata((it + 13) * 40_000L, 0, 5, 7, null) }
        assertEquals(25f, checkNotNull(timing.fps), 0.001f)
        assertEquals(26, sink.samples.size)
        recreated.onTruncatedSegmentParsed()
        assertEquals(0, first.truncated)
        assertEquals(1, second.truncated)
    }

    @Test fun eofAndReadFailureAreDelegatedExactlyOnce() {
        val chunk = Chunk(packed = true)
        val observed = ObservedHlsChunk(chunk) { _, _ -> error("无视频样本") }
        assertTrue(observed.isPackedAudioExtractor())
        val input = DefaultExtractorInput({ _, _, _ -> error("额外读取") }, 0L, 0L)
        assertFalse(observed.read(input))
        assertSame(chunk.failure, assertThrows(IOException::class.java) { observed.read(input) })
        assertEquals(2, chunk.reads)
    }
}
