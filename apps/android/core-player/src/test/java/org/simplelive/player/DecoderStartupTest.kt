package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test

class DecoderStartupTest {
    @Test fun retainsAnImmutableFirstAttemptTimelineWhenSurfaceIsReattached() {
        var tick = 0L
        val tracker = StartupTracker { tick++ }
        assertEquals(DecoderStartup(), tracker.times)
        fun play() = with(tracker) {
            gateReady()
            audioStarted()
            requested()
            creating()
            created()
            configured()
            started()
            input()
            pcm()
            output()
            skew(21_000)
            audioPlay()
            released(2)
        }
        play()
        val first = tracker.times
        tracker.videoDetached()
        assertSame(first, tracker.times)
        assertEquals(
            DecoderStartup(
                gateReadyMs = 0, audioStartedMs = 1, videoRequestedMs = 2, creatingMs = 3,
                createdMs = 4, configuredMs = 5, startedMs = 6, firstInputMs = 7,
                firstPcmMs = 8, firstOutputMs = 9, firstSkewUs = 21_000, audioPlayMs = 10,
                firstReleaseMs = 11, droppedBeforeSubmit = 2,
            ),
            first,
        )
        play()
        tracker.output()
        tracker.skew(-100_000)
        tracker.released(50)
        assertSame(first, tracker.times)
        assertEquals(12L, tick)
        assertEquals(DecoderStartup(), StartupTracker { tick }.times)
    }

    @Test fun listeningBeforeFirstSubmissionDiscardsOnlyPartialVideoTimes() {
        var tick = 100L
        val tracker = StartupTracker { tick++ }
        tracker.gateReady()
        tracker.audioStarted()
        tracker.requested()
        tracker.input()
        tracker.pcm()
        tracker.output()
        tracker.skew(21_000)
        tracker.audioPlay()
        tracker.videoDetached()
        assertEquals(DecoderStartup(gateReadyMs = 100, audioStartedMs = 101, firstPcmMs = 104, audioPlayMs = 106),
            tracker.times)
        tick = 120_000
        tracker.requested()
        tracker.input()
        tracker.output()
        tracker.skew(4_000)
        assertEquals(120_001L, tracker.times.firstInputMs)
        assertEquals(120_002L, tracker.times.firstOutputMs)
        assertEquals(4_000L, tracker.times.firstSkewUs)
    }

    @Test fun missingAudioAndPartlyConfiguredDecodersStayDistinguishable() {
        val tracker = StartupTracker { 150 }
        tracker.requested()
        tracker.creating()
        val before = tracker.times
        tracker.created()
        tracker.configured()
        tracker.started()
        tracker.input()
        tracker.output()
        tracker.skew(null)
        tracker.skew(0)
        val ready = tracker.times
        assertNull(before.createdMs)
        assertEquals(150L, ready.firstOutputMs)
        assertNull(ready.firstPcmMs)
        assertNull(ready.firstSkewUs)
        assertNull(ready.audioPlayMs)
        assertNull(ready.droppedBeforeSubmit)
        assertNull(ready.firstReleaseMs)
        tracker.released(0)
        assertEquals(0L, tracker.times.droppedBeforeSubmit)
        assertNull(MediaDiagnostics().decoderStartup)
    }
}
