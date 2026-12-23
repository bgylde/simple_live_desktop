package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test
import org.simplelive.player.VideoMonitor.Signal

class FrameTimesTest {
    @Test fun actualRenderTimestampsAreIndependentOfCallbackBatching() {
        val tracker = FrameTracker()
        tracker.submitted(21_000)
        tracker.submitted(61_000)
        tracker.rendered(32_000, 160_000)
        tracker.rendered(72_500, 160_000)
        tracker.rendered(60_000, 160_000)
        tracker.rendered(200_000, 160_000)
        assertEquals(FrameTimes(21, 32, 160, 2, 40_500, true), tracker.snapshot())
    }

    @Test fun rejectsInvalidFirstTimestampAndLabelsSubmissionIntervals() {
        val tracker = FrameTracker()
        tracker.submitted(1_000)
        tracker.rendered(-1, 30_000)
        tracker.submitted(43_000)
        assertEquals(FrameTimes(1, null, 30, 2, 42_000, false), tracker.snapshot())
        assertNull(tracker.progress())
        tracker.submitted(2_043_000)
        assertNull(tracker.progress())
    }

    @Test fun renderingAndSubmissionCanStopIndependently() {
        for (preferRendered in listOf(true, false)) {
            val tracker = FrameTracker(preferRendered)
            repeat(10) { frame ->
                val time = frame * 40_000L
                tracker.submitted(time)
                tracker.rendered(time + 5_000, time + 10_000)
            }
            val initial = checkNotNull(tracker.progress())
            tracker.submitted(400_000)
            assertEquals(preferRendered, initial == tracker.progress())
            tracker.rendered(405_000, 412_000)
            assertNotEquals(initial, tracker.progress())
        }
    }

    @Test fun requiresBothSixSecondsWithoutVideoAndFiveSecondsOfAudio() {
        for (playing in listOf(true, false)) {
            val monitor = VideoMonitor()
            for (i in 0..6) {
                assertEquals(Signal.NONE, monitor.sample(i * 1_000L, 7, i * 800L, playing))
            }
            assertEquals(Signal.FROZEN, monitor.sample(7_000, 7, 5_600, playing))
        }
    }

    @Test fun missingAudioSilenceSeeksSleepAndNewVideoInterruptTheEvidence() {
        for (disruption in listOf("missing", "paused", "backward", "seek", "sleep", "frame", "cover")) {
            val monitor = VideoMonitor()
            for (i in 0..5) {
                assertEquals(Signal.NONE, monitor.sample(i * 1_000L, 7, i * 1_000L, true))
            }
            val time = if (disruption == "sleep") 20_000L else 6_000L
            val audio = when (disruption) {
                "missing" -> null
                "paused" -> 5_000L
                "backward" -> 3_000L
                "seek" -> 60_000L
                else -> 6_000L
            }
            val video = when (disruption) {
                "frame" -> 8L
                "cover" -> null
                else -> 7L
            }
            assertEquals(disruption, Signal.NONE, monitor.sample(time, video, audio, true))
            for (i in 1..5) {
                assertEquals(disruption, Signal.NONE,
                    monitor.sample(time + i * 1_000L, 8L, 7_000L + i * 1_000L, true))
            }
        }
    }

    @Test fun budgetResetsOnlyAfterContinuousVideo() {
        val monitor = VideoMonitor()
        for (i in 0..29) assertEquals(Signal.NONE, monitor.sample(i * 1_000L, i.toLong(), null, true))
        monitor.buffering()
        for (i in 30..58) assertEquals(Signal.NONE, monitor.sample(i * 1_000L, i.toLong(), null, true))
        assertEquals(Signal.NONE, monitor.sample(59_000, 58, null, true))
        for (i in 60..88) assertEquals(Signal.NONE, monitor.sample(i * 1_000L, i.toLong(), null, true))
        assertEquals(Signal.STABLE, monitor.sample(89_000, 89, null, true))
    }
}
