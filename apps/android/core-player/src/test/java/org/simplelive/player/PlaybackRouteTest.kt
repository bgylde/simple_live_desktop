package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test
import org.simplelive.player.AudioMonitor.Signal

class PlaybackRouteTest {
    @Test fun optInHandlesSurfaceLossBeforeTheActivityStops() {
        val route = PlaybackRoute()
        route.keepOnSurfaceLoss = true
        assertFalse(route.update(surfaceReady = true, active = true))
        assertTrue(route.update(surfaceReady = false, active = true))
        route.requested = true
        assertFalse(route.update(surfaceReady = false, active = true))
        route.requested = false
        assertTrue(route.update(surfaceReady = true, active = true))
        assertFalse(route.audioOnly)
        route.stop()
        assertFalse(route.keepOnSurfaceLoss)
        assertFalse(route.update(surfaceReady = false, active = true))
    }

    @Test fun onlyAnExplicitRequestCanKeepAudioWithoutASurface() {
        val route = PlaybackRoute()
        assertFalse(route.update(surfaceReady = false, active = true))
        assertFalse(route.audioOnly)
        route.requested = true
        assertTrue(route.update(surfaceReady = true, active = true))
        assertTrue(route.audioOnly)
        assertFalse(route.update(surfaceReady = false, active = true))
        route.requested = false
        assertFalse(route.update(surfaceReady = false, active = true))
        assertTrue(route.audioOnly)
        assertTrue(route.update(surfaceReady = true, active = true))
        assertFalse(route.audioOnly)
    }

    @Test fun stoppedOrInterruptedAudioDoesNotImplicitlyRestart() {
        val route = PlaybackRoute()
        route.requested = true
        assertTrue(route.update(surfaceReady = false, active = false))
        route.requested = false
        assertTrue(route.update(surfaceReady = false, active = false))
        assertFalse(route.audioOnly)
        route.requested = true
        route.update(surfaceReady = false, active = true)
        route.stop()
        assertFalse(route.requested)
        assertFalse(route.audioOnly)
    }

    @Test fun listeningRequiresAudioMovementAndDetectsStalledPlayback() {
        val monitor = AudioMonitor()
        assertEquals(Signal.NONE, monitor.sample(1_000, null))
        assertEquals(Signal.NONE, monitor.sample(2_000, 7_000))
        assertEquals(Signal.PLAYING, monitor.sample(3_000, 8_000))
        assertEquals(Signal.NONE, monitor.sample(4_000, 8_000))
        assertEquals(Signal.NONE, monitor.sample(5_000, 8_000))
        assertEquals(Signal.BUFFERING, monitor.sample(6_000, 8_000))
        assertEquals(Signal.PLAYING, monitor.sample(7_000, 9_000))
        assertEquals(Signal.NONE, monitor.sample(8_000, 0))
        assertEquals(Signal.NONE, monitor.sample(9_000, 25_000))
        assertEquals(Signal.NONE, monitor.sample(20_000, 36_000))
        for (i in 1..29) {
            assertEquals(Signal.PLAYING, monitor.sample(20_000 + i * 1_000L, 36_000 + i * 1_000L))
        }
        assertEquals(Signal.STABLE, monitor.sample(50_000, 66_000))
    }

    @Test fun restoringVideoStartsANewObservationWindowInTheSameAttempt() {
        val frames = FrameTracker()
        for (i in 1..5) frames.submitted(i * 40_000L)
        frames.rendered(55_000, 80_000)
        frames.rendered(95_000, 120_000)
        assertNotNull(frames.progress())
        frames.resetWindow()
        assertNull(frames.progress())
        frames.submitted(12_000_000)
        val times = frames.snapshot()
        assertEquals(6L, times.submittedFrames)
        assertEquals(40L, times.firstSubmittedMs)
        assertEquals(55L, times.firstRenderedMs)
        assertNull(times.lastIntervalUs)
    }
}
