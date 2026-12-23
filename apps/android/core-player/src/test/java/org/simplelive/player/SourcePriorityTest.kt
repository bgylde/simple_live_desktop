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

    @Test fun rejectedRedirectOnlyFollowsBackendSwitchForTheSameTicket() {
        val lines = listOf(false, false, true)
        fun ticket() = SourceSelection("room/q", listOf(AVC, AVC, AVC), false)
        val current = ticket()
        fun order(backend: Backend, options: SourceSelection = current) =
            priority.order(options, lines, backend, 0)
        val denied = PlaybackIssue(FailureStage.OPEN, FailureReason.UNSUPPORTED, detail = "redirect_domain")
        val original = listOf(0, 1, 2)
        assertEquals(original, order(Backend.MEDIA_CODEC))
        priority.failed(0, denied)
        assertEquals(listOf(1, 2, 0), order(Backend.RUST_FLV))
        assertEquals(original, order(Backend.RUST_FLV, ticket()))
        order(Backend.MEDIA_CODEC)
        priority.failed(0, denied)
        assertEquals(listOf(1, 2, 0), order(Backend.RUST_FLV))
        priority.presented(0)
        assertEquals(original, order(Backend.MEDIA_CODEC))
        priority.failed(0, denied.copy(stage = FailureStage.DEMUX))
        assertEquals(original, order(Backend.RUST_FLV))
        priority.failed(0, denied)
        time += 90_000
        assertEquals(original, order(Backend.MEDIA_CODEC))
    }

    @Test fun newRankedSourceGetsPreferredBackendAfterNetworkOrCompatibilityDecoderFailure() {
        for (issue in listOf(PlaybackIssue(FailureStage.READ, FailureReason.NETWORK),
                PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.DECODING))) {
            val plan = PlaybackPlan()
            plan.open(0, 2, sourceOrder = listOf(0, 1))
            plan.begin()
            assertTrue(plan.recover(PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT), Backend.MEDIA_CODEC))
            assertTrue(plan.compatible)
            do {
                plan.begin()
                assertTrue(plan.recover(issue, Backend.MEDIA3))
            } while (plan.index == 0)
            assertEquals(1, plan.index)
            assertFalse(plan.compatible)
            assertEquals(1, plan.recovery.sourceFallbacks)
        }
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
