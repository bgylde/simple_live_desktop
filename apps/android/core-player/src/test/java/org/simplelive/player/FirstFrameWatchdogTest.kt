package org.simplelive.player

import android.view.Surface
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class FirstFrameWatchdogTest {
    private class Engine(val fallback: Fault = Fault.FORMAT) : Output {
        var polls = 0
        var stalled = true
        var failures = 0
        override fun start(surface: Surface?) = Unit
        override fun videoSurface(surface: Surface?) = Unit
        override fun sample(): Long? = null
        override fun close() = Unit
        override fun firstFrameStalled() = stalled.also { polls++ }
        override fun videoFailure(reason: Fault): Fault {
            assertEquals(Fault.FORMAT, reason)
            failures++
            return fallback
        }
    }

    private fun FirstFrameWatchdog.poll(
        ms: Long,
        keyframe: Boolean = true,
        video: Boolean = true,
        audio: Boolean = true,
        buffer: Long = 12_202,
        frames: FrameTimes = FrameTimes(),
    ) = sample(ms, keyframe, video, audio, buffer, frames)

    private val waiting = PlaybackIssue(FailureStage.WATCHDOG, FailureReason.TIMEOUT)
    private val stalled = PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.TIMEOUT, Fault.FROZEN)

    @Test fun lateKeyframeAndSchedulingGapsCannotBorrowEarlierWaitTime() {
        val tracker = FirstFrameWatchdog()
        for (second in 1L..11) assertFalse(tracker.poll(second * 1_000, keyframe = false))
        for (second in 12L..14) assertFalse(tracker.poll(second * 1_000))
        assertTrue(tracker.poll(15_000))
        assertFalse(tracker.poll(18_000))
        assertFalse(tracker.poll(20_000))
        assertTrue(tracker.poll(21_000))
        tracker.reset() // 更换 Surface、解码器或从听直播恢复。
        assertFalse(tracker.poll(22_000))
    }

    @Test fun missingEvidenceRestartsTheObservationWindow() {
        val interruptions = listOf<FirstFrameWatchdog.() -> Boolean>(
            { poll(4_000, keyframe = false) },
            { poll(4_000, video = false) },
            { poll(4_000, audio = false) },
            { poll(4_000, buffer = 0) },
            { poll(4_000, buffer = 250) },
            { poll(4_000, buffer = 1_199) },
            { poll(4_000, frames = FrameTimes(submittedFrames = 1)) },
            { poll(4_000, frames = FrameTimes(firstCallbackMs = 38)) },
        )
        for (interrupt in interruptions) {
            val tracker = FirstFrameWatchdog()
            for (second in 1L..3) assertFalse(tracker.poll(second * 1_000))
            assertFalse(tracker.interrupt())
            assertFalse(tracker.poll(5_000))
            assertFalse(tracker.poll(7_000))
            assertTrue(tracker.poll(8_000, buffer = 1_200))
        }
    }

    @Test fun noKeyframeAudioOnlyAndRebufferDoNotProbeVideo() {
        val engine = Engine()
        assertEquals(waiting, watchdogIssue(Phase.PREPARING, Backend.MEDIA3, false, false, engine))
        assertEquals(waiting, watchdogIssue(Phase.BUFFERING, Backend.MEDIA3, false, true, engine))
        for (backend in Backend.entries) {
            assertEquals(waiting, watchdogIssue(Phase.PREPARING, backend, true, true, engine))
        }
        assertEquals(0, engine.polls)
        assertEquals(0, engine.failures)
        engine.stalled = false
        assertEquals(waiting, watchdogIssue(Phase.PREPARING, Backend.MEDIA3, false, true, engine))
        assertEquals(1, engine.polls)
    }

    @Test fun customOutputStillOwnsHevcFallbackPolicy() {
        for (backend in listOf(Backend.MEDIA_CODEC, Backend.RUST_FLV)) {
            for (fault in listOf(Fault.FORMAT, Fault.HEVC_UNAVAILABLE, Fault.HEVC_SOFTWARE)) {
                val engine = Engine(fault)
                assertEquals(waiting, watchdogIssue(Phase.PREPARING, backend, false, false, engine))
                assertEquals(waiting.copy(fault = fault), watchdogIssue(Phase.PREPARING, backend, false, true, engine))
                assertEquals(0, engine.polls)
                assertEquals(1, engine.failures)
            }
        }
    }

    @Test fun media3TimeoutRebuildsOncePerSourceWithinTheRoundBudget() {
        val engine = Engine()
        for (sources in 1..3) {
            val plan = PlaybackPlan()
            plan.open(0, sources)
            val attempts = minOf(4, sources * 2)
            repeat(attempts) { index ->
                plan.begin()
                assertEquals(index / 2, plan.index)
                val issue = watchdogIssue(Phase.PREPARING, Backend.MEDIA3, false, true, engine)
                assertEquals(stalled, issue)
                assertEquals(index + 1 < attempts, plan.recover(issue, Backend.MEDIA3))
                assertFalse(plan.softwareOnly)
                val failure = requireNotNull(plan.recovery.lastFailure)
                assertEquals(index / 2, failure.sourceIndex)
                assertEquals(Backend.MEDIA3, failure.backend)
                assertEquals(FailureStage.VIDEO_OUTPUT, failure.stage)
                assertEquals(FailureReason.TIMEOUT, failure.reason)
            }
            assertEquals(0, plan.recovery.firstFailure?.sourceIndex)
            assertEquals(attempts - 1, plan.recovery.automaticRetries)
            assertEquals(if (sources == 1) 0 else 1, plan.recovery.sourceFallbacks)
        }
        assertEquals(0, engine.failures)
    }
}
