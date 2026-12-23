package org.simplelive.player

import androidx.media3.common.PlaybackException
import org.junit.Assert.*
import org.junit.Test

class QualityFallbackTest {
    private val container = PlaybackIssue(FailureStage.DEMUX, FailureReason.UNSUPPORTED)

    @Test fun manualTrialReservesOneAttemptAndNeverLoopsOnTheOldQuality() {
        val plan = PlaybackPlan()
        plan.open(0, 1)
        val start = plan.begin()
        plan.open(0, 5, sameRoom = true, change = QualityChange.TRIAL)
        val redirect = PlaybackIssue(FailureStage.OPEN, FailureReason.UNSUPPORTED, detail = "redirect_origin")
        repeat(3) {
            assertEquals(Attempt(start.session, it + 2), plan.begin())
            assertEquals(it < 2, plan.recover(redirect, Backend.MEDIA_CODEC))
            assertEquals(it == 2, plan.canRestoreQuality)
            assertFalse(plan.canLowerQuality)
        }
        plan.open(1, 2, sameRoom = true, change = QualityChange.RESTORE)
        assertEquals(Attempt(start.session, 5), plan.begin())
        assertEquals(3, plan.recovery.automaticRetries)
        assertTrue(plan.recovery.qualityRestored)
        assertFalse(plan.recover(redirect, Backend.RUST_FLV))
        assertFalse(plan.canRestoreQuality)
        assertFalse(plan.canLowerQuality)
    }

    @Test fun trialDoesNotRestoreAfterFirstPictureOrAnAccessRestriction() {
        for (reason in listOf(FailureReason.DENIED, FailureReason.LIMITED, FailureReason.OFFLINE,
                FailureReason.CANCELLED, FailureReason.EXPIRED, FailureReason.UNSUPPORTED)) {
            val plan = PlaybackPlan()
            plan.open(0, 1, sameRoom = true, change = QualityChange.TRIAL)
            plan.begin()
            if (reason == FailureReason.UNSUPPORTED) plan.presented()
            assertFalse(plan.recover(PlaybackIssue(FailureStage.OPEN, reason), Backend.MEDIA3))
            assertFalse(plan.canRestoreQuality)
        }
    }

    @Test fun restoredQualityReturnsToTheBackendThatActuallyPresented() {
        val plan = PlaybackPlan()
        plan.open(0, 1)
        plan.begin()
        assertTrue(plan.recover(container, Backend.RUST_FLV))
        plan.begin()
        plan.presented()
        assertTrue(plan.compatible)
        plan.open(0, 1, true, QualityChange.TRIAL)
        plan.begin()
        assertFalse(plan.compatible)
        // 尚未出画即再次选档，仍需回到最初成功的兼容路径。
        plan.open(0, 1, true, QualityChange.TRIAL)
        plan.begin()
        val rejected = PlaybackIssue(FailureStage.OPEN, FailureReason.UNSUPPORTED, detail = "redirect_origin")
        assertFalse(plan.recover(rejected, Backend.RUST_FLV))
        assertTrue(plan.canRestoreQuality)
        plan.open(0, 1, true, QualityChange.RESTORE)
        assertTrue(plan.compatible)
        plan.begin()
        plan.presented()
        plan.stable()
        assertTrue(plan.recover(PlaybackIssue(FailureStage.READ, FailureReason.NETWORK), Backend.MEDIA3))
    }

    @Test fun exhaustsCompatibilityAndSourcesBeforeSpendingTheLastAttemptOnQuality() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        val key = plan.begin()
        assertTrue(plan.recover(container, Backend.RUST_FLV))
        assertTrue(plan.compatible)
        assertFalse(plan.canLowerQuality)
        assertEquals(0, plan.index)
        val first = checkNotNull(plan.recovery.firstFailure)
        plan.begin()
        assertTrue(plan.recover(container, Backend.MEDIA3))
        assertEquals(1, plan.index)
        assertFalse(plan.canLowerQuality)
        plan.begin()
        assertFalse(plan.recover(container, Backend.MEDIA3))
        val last = checkNotNull(plan.recovery.lastFailure)
        assertTrue(plan.canLowerQuality)
        assertFalse(plan.lowerQuality(first, 1))
        assertFalse(plan.lowerQuality(last.copy(session = last.session + 1), 1))
        assertFalse(plan.lowerQuality(last.copy(sourceIndex = 0), 1))
        assertEquals(PlaybackRecovery(last, 2, 1, first), plan.recovery)
        assertTrue(plan.lowerQuality(last, 2))
        assertFalse(plan.lowerQuality(last, 2))
        assertEquals(0, plan.index)
        assertTrue(plan.compatible)
        assertFalse(plan.softwareOnly)
        assertEquals(PlaybackRecovery(last, 3, 1, first, 1), plan.recovery)
        assertTrue(plan.recovery.appendDiagnostics("", true).endsWith("自动重试 3  其中换线 1  降档 1"))
        assertEquals(Attempt(key.session, 4), plan.begin())
        assertFalse(plan.recover(container, Backend.MEDIA3))
        assertFalse(plan.canLowerQuality)
        assertEquals(0, plan.index)
        assertEquals(3, plan.recovery.automaticRetries)
        assertEquals(1, plan.recovery.qualityFallbacks)
        plan.restart()
        assertEquals(PlaybackRecovery(), plan.recovery)
        assertFalse(plan.compatible)
    }

    @Test fun lowerQualityKeepsPauseAndCountersThroughRetriesSwitchesAndStablePlayback() {
        val plan = PlaybackPlan()
        plan.open(0, 1)
        plan.begin()
        assertFalse(plan.recover(container, Backend.MEDIA3))
        val first = checkNotNull(plan.recovery.lastFailure)
        plan.paused = true
        plan.background = true
        assertTrue(plan.lowerQuality(first, 2))
        assertEquals(Phase.PAUSED, plan.blocked)
        plan.paused = false
        assertEquals(Phase.SUSPENDED, plan.blocked)
        plan.background = false
        plan.begin()
        assertTrue(plan.recover(PlaybackIssue(FailureStage.READ, FailureReason.NETWORK), Backend.MEDIA3))
        plan.begin()
        assertTrue(plan.recover(container, Backend.MEDIA3))
        assertEquals(1, plan.index)
        assertEquals(3, plan.recovery.automaticRetries)
        assertEquals(1, plan.recovery.sourceFallbacks)
        assertEquals(1, plan.recovery.qualityFallbacks)
        plan.begin()
        plan.stable()
        assertTrue(plan.recover(container, Backend.MEDIA3))
        plan.begin()
        assertFalse(plan.recover(container, Backend.MEDIA3))
        assertFalse(plan.canLowerQuality)
        assertEquals(first, plan.recovery.firstFailure)
        assertEquals(1, plan.recovery.qualityFallbacks)
        plan.open(0, 1, sameRoom = true)
        assertEquals(PlaybackRecovery(), plan.recovery)
        assertFalse(plan.lowerQuality(first, 1))
    }

    @Test fun media3NeedsVideoEvidenceForDecoderFailures() {
        for (code in listOf(PlaybackException.ERROR_CODE_DECODER_INIT_FAILED,
            PlaybackException.ERROR_CODE_DECODING_FORMAT_UNSUPPORTED,
            PlaybackException.ERROR_CODE_DECODING_FORMAT_EXCEEDS_CAPABILITIES)) {
            for ((mime, stage) in listOf(null to FailureStage.DECODER, "audio/mp4a-latm" to FailureStage.AUDIO_OUTPUT,
                "video/avc" to FailureStage.VIDEO_OUTPUT)) {
                val issue = media3Issue(code, local = false, rendererMime = mime)
                assertEquals(stage, issue.stage)
                assertEquals(stage == FailureStage.VIDEO_OUTPUT, issue.qualityIncompatible)
            }
        }
        assertTrue(PlaybackIssue(FailureStage.DECODER, FailureReason.HEVC_UNAVAILABLE).qualityIncompatible)
        assertFalse(media3Issue(PlaybackException.ERROR_CODE_DECODING_FAILED, false, "video/avc").qualityIncompatible)
    }

    @Test fun fourthIncompatibleSourceCannotStartAnotherQuality() {
        val plan = PlaybackPlan()
        plan.open(0, 4)
        repeat(4) { source ->
            plan.begin()
            assertEquals(source, plan.index)
            assertEquals(source < 3, plan.recover(container, Backend.MEDIA3))
            assertFalse(plan.canLowerQuality)
        }
        assertFalse(plan.lowerQuality(checkNotNull(plan.recovery.lastFailure), 1))
        assertEquals(0, plan.recovery.qualityFallbacks)
    }

    @Test fun hevcFailureAllowsOneCompatibleQualityWithoutEnablingSoftware() {
        val plan = PlaybackPlan()
        plan.open(0, 1)
        plan.begin()
        val unavailable = PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.HEVC_UNAVAILABLE)
        assertFalse(plan.recover(unavailable, Backend.RUST_FLV))
        assertTrue(plan.lowerQuality(checkNotNull(plan.recovery.lastFailure), 1))
        assertTrue(plan.compatible)
        assertFalse(plan.softwareOnly)
        plan.begin()
        assertFalse(plan.recover(container, Backend.MEDIA3))
        assertFalse(plan.canLowerQuality)
    }

    @Test fun noQualityRequestForListeningOrUnrelatedFailures() {
        val issues = listOf(
            PlaybackIssue(FailureStage.OPEN, FailureReason.UNSUPPORTED, detail = "redirect_protocol"),
            PlaybackIssue(FailureStage.READ, FailureReason.INVALID_INPUT, detail = "redirect_domain"),
            PlaybackIssue(FailureStage.READ, FailureReason.NETWORK),
            PlaybackIssue(FailureStage.READ, FailureReason.DENIED),
            PlaybackIssue(FailureStage.OPEN, FailureReason.LIMITED),
            PlaybackIssue(FailureStage.OPEN, FailureReason.EXPIRED),
            PlaybackIssue(FailureStage.DEMUX, FailureReason.MALFORMED),
            PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.DECODER_INIT),
            PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.TIMEOUT, Fault.FROZEN),
            PlaybackIssue(FailureStage.WATCHDOG, FailureReason.TIMEOUT, Fault.HEVC_UNAVAILABLE),
            container,
        )
        for (issue in issues) {
            val plan = PlaybackPlan()
            plan.open(0, 1)
            for (attempt in 1..4) {
                plan.begin()
                val retry = plan.recover(issue, Backend.MEDIA3, video = issue != container)
                assertFalse(issue.toString(), plan.canLowerQuality)
                assertFalse(plan.lowerQuality(checkNotNull(plan.recovery.lastFailure), 1))
                if (!retry) break
                assertTrue(attempt < 4)
            }
        }
    }
}
