package org.simplelive.player

import android.media.MediaFormat
import org.junit.Assert.*
import org.junit.Test
import uniffi.simple_live_ffi.SourceVideoCodec.*

class SourcePriorityTest {
    private var time = 0L
    private val priority = SourcePriority({ it == MediaFormat.MIMETYPE_VIDEO_AVC }, { time })
    private val sources = listOf(HEVC, AVC, UNKNOWN, AVC)
    private val flags = listOf(false, true, false, false)
    private fun choose(manual: Boolean = false, group: String = "room/quality") =
        priority.order(SourceSelection(group, sources, manual), flags, Backend.RUST_FLV, 0)

    @Test fun respectsHardwareAndTransportAndDoesNotChangeManualSelection() {
        assertEquals(listOf(3, 2, 1, 0), choose())
        assertEquals(listOf(0, 3, 2, 1), choose(true))
        val hevc = SourcePriority({ true }, { time })
        val choice = SourceSelection("a", sources, false)
        assertEquals(listOf(0, 3, 2, 1), hevc.order(choice, flags, Backend.RUST_FLV, 0))
        assertEquals(listOf(3, 2, 1, 0), hevc.order(choice, flags, Backend.MEDIA_CODEC, 0))
        assertEquals(listOf(1, 3, 2, 0), hevc.order(choice, flags, Backend.MEDIA3, 0))
    }

    @Test fun failureExpiresAndDoesNotAffectOtherRoomsOrQuality() {
        val first = choose()
        priority.failed(3, PlaybackIssue(FailureStage.OPEN, FailureReason.DENIED))
        assertEquals(first, choose())
        priority.failed(3, PlaybackIssue(FailureStage.OPEN, FailureReason.UNSUPPORTED, detail = "redirect_domain"))
        assertEquals(listOf(2, 1, 0, 3), choose())
        assertEquals(first, choose(group = "other"))
        time += 90_000
        assertEquals(first, choose())
        priority.failed(3, PlaybackIssue(FailureStage.READ, FailureReason.TIMEOUT))
        priority.presented(3)
        assertEquals(first, choose())
    }

    @Test fun backendChangeRechecksTheContainerWithoutReusingAnotherBackendsFailures() {
        val capable = SourcePriority({ true }, { time })
        val options = SourceSelection("one", listOf(HEVC, HEVC), false)
        val mixed = listOf(false, true)
        assertEquals(listOf(0, 1), capable.order(options, mixed, Backend.RUST_FLV, 0))
        assertEquals(listOf(1, 0), capable.order(options, mixed, Backend.MEDIA_CODEC, 0))
        capable.failed(1, PlaybackIssue(FailureStage.OPEN, FailureReason.NETWORK))
        assertEquals(listOf(0, 1), capable.order(options, mixed, Backend.MEDIA_CODEC, 0))
        assertEquals(listOf(1, 0), capable.order(options, mixed, Backend.MEDIA3, 0))
        assertEquals(listOf(1, 0), priority.order(options, mixed, Backend.RUST_FLV, 0))
    }

    @Test fun rankedPlanPreservesSourceIndicesAndPreferredBackendOnRejectedRedirect() {
        val order = choose()
        val plan = PlaybackPlan()
        plan.open(3, 4, sourceOrder = order)
        repeat(4) { i ->
            plan.begin()
            assertEquals(order[i], plan.index)
            assertFalse(plan.compatible)
            val issue = PlaybackIssue(FailureStage.OPEN, FailureReason.UNSUPPORTED, detail = "redirect_origin")
            assertEquals(i < 3, plan.recover(issue, Backend.RUST_FLV))
            assertEquals(order, plan.recovery.sourceOrder)
        }
        assertEquals(3, plan.recovery.sourceFallbacks)
        plan.open(1, 2)
        assertTrue(plan.recovery.sourceOrder.isEmpty())
    }
}
