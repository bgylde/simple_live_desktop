package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test

class BufferProfileTest {
    @Test fun onlyTheFirstFrameAfterAudioStartsCanBeQueuedOneAacBlockAhead() {
        val start = AudioStart()
        start.videoReady = true
        assertFalse(start.canScheduleVideo(21_000))
        assertTrue(start.canScheduleVideo(15_000))
        assertTrue(start.shouldPlay(50, true))
        assertTrue(start.canScheduleVideo(21_000))
        assertTrue(start.canScheduleVideo(23_220))
        assertTrue(start.canScheduleVideo(25_000))
        assertFalse(start.canScheduleVideo(25_001))
        start.videoSubmitted(21_000, 21_000)
        assertFalse(start.canScheduleVideo(15_001))
        assertTrue(start.canScheduleVideo(15_000))
        assertTrue(start.canScheduleVideo(-90_001)) // 迟到丢帧仍交给解码器的原有分支。
    }

    @Test fun lateAudioDoesNotReopenFirstFrameScheduling() {
        val start = AudioStart()
        start.videoReady = true
        start.videoSubmitted(10_000, 0)
        assertTrue(start.shouldPlay(500, true))
        assertFalse(start.canScheduleVideo(21_000))
    }

    @Test fun firstVideoOutputStartsAudioOnceWithoutWaitingForPresentation() {
        val start = AudioStart()
        assertFalse(start.shouldPlay(20, true))
        start.videoReady = true
        assertTrue(start.shouldPlay(40, true))
        assertFalse(start.shouldPlay(45, true))
    }

    @Test fun delayedVideoCannotBlockAudioOrListeningIndefinitely() {
        val start = AudioStart()
        assertFalse(start.shouldPlay(30, true))
        assertFalse(start.shouldPlay(379, true))
        assertTrue(start.shouldPlay(380, true))
        assertTrue(AudioStart().shouldPlay(10, false))
        val changing = AudioStart()
        assertFalse(changing.shouldPlay(0, true))
        assertTrue(changing.shouldPlay(5, false))
    }

    @Test fun slowVideoCanShowAtMostOneBoundedLateFrameWhileCatchingUp() {
        val start = AudioStart()
        assertFalse(start.shouldPlay(20, true))
        assertTrue(start.shouldDropVideo(-90_001))
        assertTrue(start.shouldPlay(370, true))
        start.videoReady = true
        assertTrue(start.shouldDropVideo(-250_001))
        assertFalse(start.shouldDropVideo(-250_000))
        assertFalse(start.shouldDropVideo(-90_001))
        start.videoSubmitted(0, -250_000)
        assertFalse(start.confirmsPlayback(0))
        repeat(50) { assertTrue(start.shouldDropVideo(-90_001)) }
        assertFalse(start.confirmsPlayback(0))
        assertFalse(start.shouldDropVideo(-90_000))
        start.videoSubmitted(200_000, -90_000)
        assertFalse(start.confirmsPlayback(0)) // 迟到画面回调晚于同步帧提交。
        assertTrue(start.confirmsPlayback(200_000))
        assertTrue(start.shouldDropVideo(-90_001))
    }

    @Test fun timelyVideoStillRequiresASubmissionAndItsRealRenderCallback() {
        val start = AudioStart()
        start.videoReady = true
        assertTrue(start.shouldPlay(10, true))
        assertTrue(start.shouldDropVideo(-90_001))
        assertFalse(start.confirmsPlayback(0))
        start.videoSubmitted(0, -90_000)
        assertTrue(start.confirmsPlayback(0))
    }

    @Test fun listeningNeverReopensTheStartupWindowOrReusesPreviewCallbacks() {
        for (showPreview in listOf(true, false)) {
            val start = AudioStart()
            assertFalse(start.shouldPlay(0, true))
            assertTrue(start.shouldPlay(350, true))
            if (showPreview) start.videoSubmitted(500, -100_000)
            start.videoDetached()
            start.videoReady = true
            assertFalse(start.shouldPlay(1_000, true))
            assertFalse(start.canScheduleVideo(15_001))
            assertTrue(start.shouldDropVideo(-90_001))
            assertFalse(start.confirmsPlayback(500))
            start.videoSubmitted(500, 0)
            assertTrue(start.confirmsPlayback(500))
        }
    }

    @Test fun independentWatermarksAndCapacity() {
        for (profile in BufferProfile.entries) {
            assertTrue(profile.startupMs in 1 until profile.resumeMs)
            assertTrue(profile.resumeMs < profile.capacityMs)
            val gate = BufferGate(profile)
            assertFalse(gate.ready(0, 0, false, false, false))
            val start = profile.startupMs * 1_000L
            assertFalse(gate.ready(10_000, start - 1, true, false, false))
            assertTrue(gate.ready(10_001, start, true, false, false))
            assertTrue(gate.ready(10_005, 0, false, false, false))
            gate.depleted()
            val resume = profile.resumeMs * 1_000L
            assertFalse(gate.ready(12_000, resume - 1, true, false, false))
            assertTrue(gate.ready(12_001, resume, true, false, false))
            assertFalse(gate.filling)
        }
    }

    @Test fun byteLimitAndEofNeverDeadlockTheReader() {
        val gate = BufferGate(BufferProfile.STABLE)
        assertTrue(gate.ready(0, 0, true, true, false))
        gate.depleted()
        assertTrue(gate.ready(20, 0, false, false, true))
    }

    @Test fun sparsePacketsStartAndRecoverWithBoundedWaits() {
        val gate = BufferGate(BufferProfile.BALANCED)
        assertFalse(gate.ready(20, 0, true, false, false))
        assertTrue(gate.ready(260, 0, true, false, false))
        gate.depleted()
        assertFalse(gate.ready(900, 0, false, false, false))
        assertFalse(gate.ready(8_000, 0, true, false, false))
        assertFalse(gate.ready(8_719, 0, true, false, false))
        assertTrue(gate.ready(8_720, 0, true, false, false))
    }
}
