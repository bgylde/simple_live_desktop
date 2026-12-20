package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test

class MediaDiagnosticsTest {
    @Test fun packetRateUsesMediaTimeAndResetsAcrossReorderAndLargeGaps() {
        val timing = PacketTiming()
        for (i in 0 until 30) timing.video(21_000L + i * 1_000_000L / 30)
        assertNull(timing.fps)
        timing.video(1_021_000L)
        assertEquals(30f, checkNotNull(timing.fps), 0.001f)
        timing.video(1_000_000L)
        assertNull(timing.fps)
        assertEquals(0L, timing.jumps)
        timing.video(8_000_000L)
        assertNull(timing.fps)
        assertEquals(1L, timing.jumps)
        for (i in 1..60) timing.video(8_000_000L + i * 1_000_000L / 60)
        assertEquals(60f, checkNotNull(timing.fps), 0.001f)
        timing.video(0L)
        assertNull(timing.fps)
        assertEquals(2L, timing.jumps)
    }

    @Test fun timestampThresholdsMatchTheQueueIncludingBoundaryValues() {
        val timing = PacketTiming()
        for (pts in listOf(0L, 5_000_000L, 4_500_000L, 4_500_000L)) timing.video(pts)
        assertEquals(0L, timing.jumps)
        timing.video(3_999_999L)
        timing.video(9_000_000L)
        assertEquals(2L, timing.jumps)
        assertNull(timing.fps)
    }

    @Test fun droppedBufferCountIsCumulativeEvenAcrossRendererReenable() {
        val total = DropTotal()
        total.begin()
        for (sample in listOf(0, 3, 3, 7, 1, 7)) total.sample(sample)
        assertEquals(7L, total.count)
        total.begin()
        for (sample in listOf(1, 4, 4)) total.sample(sample)
        assertEquals(11L, total.count)
    }

    @Test fun missingFormatsAndMissingTracksAreDistinct() {
        val unknown = MediaDiagnostics()
        assertTrue(unknown.tracks().contains("音频 未知"))
        assertTrue(unknown.tracks().contains("位深 未知"))
        assertTrue(unknown.tracks().contains("格式帧率 未知"))
        assertTrue(unknown.copy(hasAudio = false).tracks().contains("无音轨"))
        val present = unknown.copy(
            videoMime = "video/hevc", width = 1920, height = 1080, formatFps = 59.94f,
            lumaBitDepth = 10, chromaBitDepth = 10,
            hasAudio = true, audioMime = "audio/mp4a-latm", sampleRateHz = 48_000, channels = 2,
        ).tracks()
        for (text in listOf("HEVC", "1920×1080", "10 bit", "59.94", "AAC", "48000 Hz", "2 声道")) {
            assertTrue(text, text in present)
        }
    }
}
