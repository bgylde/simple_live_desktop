package org.simplelive.player

import androidx.media3.common.PlaybackException
import org.junit.Assert.*
import org.junit.Test
import uniffi.simple_live_ffi.LiveException
import java.io.IOException

class PlaybackRecoveryTest {
    private val unsupported = PlaybackIssue(FailureStage.DEMUX, FailureReason.UNSUPPORTED)
    private val denied = PlaybackIssue(FailureStage.READ, FailureReason.DENIED)
    private val disconnected = PlaybackIssue(FailureStage.READ, FailureReason.NETWORK)

    @Test fun hevcAudioFailureHasNoVideoFallbackOrAutomaticSourceChange() {
        for (reason in listOf(FailureReason.DECODER_INIT, FailureReason.FORMAT)) {
            val plan = PlaybackPlan()
            plan.open(0, 2)
            val key = plan.begin()
            val issue = PlaybackIssue(FailureStage.AUDIO_OUTPUT, reason).forStream(hevc = true)
            assertEquals(Fault.AUDIO_OUTPUT, issue.terminalFault)
            assertFalse(plan.recover(issue, Backend.RUST_FLV))
            assertFalse(plan.compatible)
            assertFalse(plan.softwareOnly)
            assertEquals(0, plan.index)
            assertEquals(PlaybackRecovery(PlaybackFailure(key.session, key.attempt, 0, Backend.RUST_FLV,
                reason, FailureStage.AUDIO_OUTPUT)), plan.recovery)
        }
    }

    @Test fun avcAudioFailureKeepsOnlyOneSameSourceCompatibilityRetry() {
        for (backend in listOf(Backend.RUST_FLV, Backend.MEDIA_CODEC)) {
            val plan = PlaybackPlan()
            plan.open(0, 1)
            plan.begin()
            val issue = PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT).forStream(hevc = false)
            assertTrue(plan.recover(issue, backend))
            assertTrue(plan.compatible)
            assertFalse(plan.softwareOnly)
            plan.begin()
            assertFalse(plan.recover(issue, Backend.MEDIA3))
            assertEquals(Fault.AUDIO_OUTPUT, issue.terminalFault)
            assertEquals(1, plan.recovery.automaticRetries)
            assertEquals(0, plan.recovery.sourceFallbacks)
            assertEquals(backend, plan.recovery.firstFailure?.backend)
            assertEquals(Backend.MEDIA3, plan.recovery.lastFailure?.backend)
        }
    }

    @Test fun hevcVideoFallbackAndExplicitAudioErrorsKeepTheirActions() {
        val video = PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.DECODER_INIT)
        assertEquals(Fault.HEVC_UNAVAILABLE, video.forStream(hevc = true).fault)
        val software = video.copy(fault = Fault.HEVC_SOFTWARE)
        assertSame(software, software.forStream(hevc = true))
        val plan = PlaybackPlan()
        plan.open(0, 2)
        plan.begin()
        assertTrue(plan.recover(software, Backend.RUST_FLV))
        plan.begin()
        val audio = PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT).forStream(hevc = true)
        assertFalse(plan.recover(audio, Backend.RUST_FLV))
        assertEquals(1, plan.recovery.automaticRetries)
        assertEquals(0, plan.recovery.sourceFallbacks)
        val silent = PlaybackIssue(FailureStage.AUDIO_OUTPUT, FailureReason.NO_AUDIO)
        assertEquals(Fault.NO_AUDIO, silent.forStream(hevc = true).terminalFault)
    }

    @Test fun routingUsesCurrentSourceWithoutAllowingImplicitHevcFallback() {
        val flags = mutableListOf(false, true, true)
        val flvFirst = SourceFormats(0, false, flags)
        val hlsFirst = SourceFormats(1, true, flags)
        flags.clear()
        assertTrue(flvFirst.hls(1))
        assertFalse(flvFirst.hlsOnly(1))
        assertFalse(hlsFirst.hls(0))
        assertFalse(hlsFirst.hlsOnly(0))
        assertTrue(hlsFirst.hlsOnly(1))
        assertTrue(hlsFirst.hlsOnly(2))
        val legacy = SourceFormats(1, true, emptyList())
        assertTrue(legacy.hls(0))
        assertFalse(legacy.hlsOnly(0))
        assertTrue(legacy.hlsOnly(1))
    }

    @Test fun switchCapturesTheFailingAttemptAndKeepsCountsAfterStablePlayback() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        val first = plan.begin()
        assertTrue(plan.recover(unsupported, Backend.MEDIA3))
        val original = PlaybackRecovery(
            PlaybackFailure(first.session, first.attempt, 0, Backend.MEDIA3, FailureReason.UNSUPPORTED, FailureStage.DEMUX),
            automaticRetries = 1, sourceFallbacks = 1,
        )
        val snapshot = plan.recovery
        assertEquals(original, snapshot)
        assertEquals(1, plan.index)
        val second = plan.begin()
        plan.stable()
        assertEquals(original, plan.recovery)
        assertFalse(plan.recover(denied, Backend.MEDIA3))
        val failure = PlaybackFailure(second.session, second.attempt, 1, Backend.MEDIA3, FailureReason.DENIED, FailureStage.READ)
        assertEquals(original.copy(lastFailure = failure), plan.recovery)
        assertEquals(original, snapshot)
    }

    @Test fun backendFallbackAndSourceFallbackAreCountedSeparately() {
        for (backend in listOf(Backend.MEDIA_CODEC, Backend.RUST_FLV)) {
            val plan = PlaybackPlan()
            plan.open(1, 2)
            plan.begin()
            assertTrue(plan.recover(unsupported, backend))
            assertEquals(1, plan.recovery.automaticRetries)
            assertEquals(0, plan.recovery.sourceFallbacks)
            assertEquals(backend, plan.recovery.lastFailure?.backend)
            plan.begin()
            assertTrue(plan.recover(unsupported, Backend.MEDIA3))
            assertEquals(0, plan.index)
            assertEquals(2, plan.recovery.automaticRetries)
            assertEquals(1, plan.recovery.sourceFallbacks)
            assertEquals(1, plan.recovery.lastFailure?.sourceIndex)
            assertEquals(2, plan.recovery.lastFailure?.attempt)
            assertEquals(Backend.MEDIA3, plan.recovery.lastFailure?.backend)
        }
    }

    @Test fun rejectedRedirectSkipsSameSourceEvenOnCustomBackends() {
        val issues = listOf(
            PlaybackIssue(FailureStage.OPEN, FailureReason.INVALID_INPUT, detail = "redirect_domain"),
            PlaybackIssue(FailureStage.READ, FailureReason.UNSUPPORTED, detail = "redirect_protocol"),
        )
        for (backend in Backend.entries) for (issue in issues) for (count in 1..2) {
            val plan = PlaybackPlan()
            plan.open(count - 1, count)
            val key = plan.begin()
            val failure = PlaybackFailure(key.session, key.attempt, count - 1, backend,
                issue.reason, issue.stage, issue.detail)
            assertEquals(count == 2, plan.recover(issue, backend))
            assertEquals(0, plan.index)
            assertEquals(count == 2, plan.compatible)
            assertEquals(PlaybackRecovery(failure, automaticRetries = count - 1, sourceFallbacks = count - 1),
                plan.recovery)
        }
    }

    @Test fun rejectedRedirectsShareTheFourFailureBudgetAcrossSources() {
        val plan = PlaybackPlan()
        plan.open(0, 5)
        val issue = PlaybackIssue(FailureStage.READ, FailureReason.INVALID_INPUT, detail = "redirect_limit")
        repeat(4) { source ->
            assertEquals(source, plan.index)
            val key = plan.begin()
            val backend = if (source == 0) Backend.RUST_FLV else Backend.MEDIA3
            assertEquals(source < 3, plan.recover(issue, backend))
            assertEquals(PlaybackFailure(key.session, source + 1, source, backend,
                issue.reason, issue.stage, issue.detail), plan.recovery.lastFailure)
        }
        assertEquals(3, plan.index)
        assertEquals(3, plan.recovery.automaticRetries)
        assertEquals(3, plan.recovery.sourceFallbacks)
        assertEquals(Backend.RUST_FLV, plan.recovery.firstFailure?.backend)
    }

    @Test fun unrecognizedRedirectsAndDemuxFailuresKeepCompatibilityFallback() {
        val issues = listOf(
            PlaybackIssue(FailureStage.OPEN, FailureReason.INVALID_INPUT, detail = "redirect_domain?synthetic"),
            PlaybackIssue(FailureStage.OPEN, FailureReason.INVALID_INPUT, detail = "invalid_input"),
            PlaybackIssue(FailureStage.READ, FailureReason.UNSUPPORTED),
            PlaybackIssue(FailureStage.READ, FailureReason.MALFORMED, detail = "redirect_path"),
            unsupported.copy(detail = "redirect_domain"),
        )
        for (issue in issues) {
            val plan = PlaybackPlan()
            plan.open(0, 2)
            plan.begin()
            assertTrue(plan.recover(issue, Backend.MEDIA_CODEC))
            assertTrue(plan.compatible)
            assertEquals(0, plan.index)
            assertEquals(1, plan.recovery.automaticRetries)
            assertEquals(0, plan.recovery.sourceFallbacks)
        }
    }

    @Test fun redirectDetailNeverBypassesDenialOrRateLimit() {
        for (reason in listOf(FailureReason.DENIED, FailureReason.LIMITED)) {
            val plan = PlaybackPlan()
            plan.open(0, 2)
            plan.begin()
            assertFalse(plan.recover(PlaybackIssue(FailureStage.OPEN, reason, detail = "redirect_origin"),
                Backend.RUST_FLV))
            assertEquals(0, plan.index)
            assertEquals(0, plan.recovery.automaticRetries)
            assertEquals(0, plan.recovery.sourceFallbacks)
        }
    }

    @Test fun timeoutsOnTheNextSourceCannotMaskTheFirstOpenFailure() {
        val plan = PlaybackPlan()
        plan.open(1, 3)
        val start = plan.begin()
        val invalid = PlaybackIssue(FailureStage.OPEN, FailureReason.INVALID_INPUT, detail = "redirect_domain")
        assertTrue(plan.recover(invalid, Backend.MEDIA3))
        val first = PlaybackFailure(start.session, 1, 1, Backend.MEDIA3, invalid.reason, invalid.stage, invalid.detail)
        assertEquals(first, plan.recovery.firstFailure)
        assertEquals(first, plan.recovery.lastFailure)
        val timeout = PlaybackIssue(FailureStage.READ, FailureReason.TIMEOUT, detail = "timeout")
        repeat(3) { retry ->
            val attempt = plan.begin()
            assertEquals(2, plan.index)
            assertEquals(retry < 2, plan.recover(timeout, Backend.MEDIA3))
            assertEquals(first, plan.recovery.firstFailure)
            assertEquals(PlaybackFailure(start.session, attempt.attempt, 2, Backend.MEDIA3,
                timeout.reason, timeout.stage, timeout.detail), plan.recovery.lastFailure)
        }
        assertEquals(3, plan.recovery.automaticRetries)
        assertEquals(1, plan.recovery.sourceFallbacks)
        plan.restart()
        assertEquals(PlaybackRecovery(), plan.recovery)
        val manual = plan.begin()
        assertTrue(plan.recover(timeout, Backend.MEDIA3))
        assertEquals(manual.attempt, plan.recovery.firstFailure?.attempt)
        assertEquals(2, plan.recovery.firstFailure?.sourceIndex)
        assertEquals(plan.recovery.lastFailure, plan.recovery.firstFailure)
    }

    @Test fun manualSelectionRetryNewRoomAndStopStartWithNoPreviousRecovery() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        val old = plan.begin()
        assertTrue(plan.recover(unsupported, Backend.MEDIA3))
        plan.open(0, 2, sameRoom = true)
        assertEquals(PlaybackRecovery(), plan.recovery)
        assertEquals(Attempt(old.session, old.attempt + 1), plan.begin())
        assertFalse(plan.current(old))
        assertTrue(plan.recover(disconnected, Backend.MEDIA3))
        plan.restart()
        assertEquals(PlaybackRecovery(), plan.recovery)
        plan.begin()
        assertTrue(plan.recover(disconnected, Backend.MEDIA3))
        plan.open(1, 2)
        assertEquals(PlaybackRecovery(), plan.recovery)
        assertEquals(Attempt(old.session + 1, 1), plan.begin())
        assertFalse(plan.recover(denied, Backend.MEDIA3))
        plan.stop()
        assertFalse(plan.recover(disconnected, Backend.MEDIA3))
        assertEquals(PlaybackRecovery(), plan.recovery)
    }

    @Test fun timeoutAndDecoderActionsKeepTheObservedReason() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        plan.begin()
        val timeout = PlaybackIssue(FailureStage.WATCHDOG, FailureReason.TIMEOUT, Fault.HEVC_SOFTWARE)
        assertTrue(plan.recover(timeout, Backend.RUST_FLV))
        assertTrue(plan.softwareOnly)
        assertEquals(0, plan.recovery.sourceFallbacks)
        assertEquals(FailureReason.TIMEOUT, plan.recovery.lastFailure?.reason)
        assertEquals(FailureStage.WATCHDOG, plan.recovery.lastFailure?.stage)
        plan.begin()
        val frozen = PlaybackIssue(FailureStage.WATCHDOG, FailureReason.FROZEN, Fault.HEVC_UNAVAILABLE)
        assertTrue(plan.recover(frozen, Backend.RUST_FLV))
        assertEquals(FailureReason.FROZEN, plan.recovery.lastFailure?.reason)
        assertEquals(1, plan.recovery.sourceFallbacks)
    }

    @Test fun inputDetailAllowlistRejectsInjectionsAndUnknownCodes() {
        val allowed = listOf(
            "redirect_format", "redirect_protocol", "redirect_origin", "redirect_domain", "redirect_port",
            "redirect_path", "redirect_limit", "http_100", "http_400", "http_599", "invalid_input",
            "unsupported_codec", "tls", "network", "timeout", "expired",
        )
        for (value in allowed) assertEquals(value, safeFailureDetail(value))
        for (value in listOf(null, "", "redirect_host", "HTTP_400", "http_099", "http_600", "http_4000",
            "http_4０0", "redirect_domain?synthetic_marker", "network\n", "http_400 timeout", " tls", "other")
        ) assertNull(safeFailureDetail(value))
    }

    @Test fun onlyAllowKnownCustomAudioOutputFailures() {
        for (code in listOf("audio_decode", "audio_input", "audio_enqueue", "audio_output", "audio_oversize",
                "audio_dequeue", "audio_buffer", "audio_release",
                "audio_track", "audio_changed", "audio_write", "audio_play")) {
            fun detail(backend: Backend, text: String) = safePlaybackDetail(
                backend, FailureStage.AUDIO_OUTPUT, FailureReason.FORMAT, text)
            assertEquals(code, detail(Backend.RUST_FLV, code))
            assertEquals(code, detail(Backend.MEDIA_CODEC, code))
            assertNull(detail(Backend.MEDIA3, code))
            assertNull(safePlaybackDetail(Backend.RUST_FLV, FailureStage.VIDEO_OUTPUT, FailureReason.FORMAT, code))
            assertNull(safePlaybackDetail(Backend.MEDIA_CODEC, FailureStage.AUDIO_OUTPUT, FailureReason.DECODER_INIT, code))
            assertNull(detail(Backend.RUST_FLV, "$code?synthetic"))
            assertNull(safeFailureDetail(code))
        }
    }

    @Test fun demuxDetailsRequireTheRightBackendStageAndReason() {
        val codes = listOf(
            "flv_truncated", "flv_invalid_header", "flv_invalid_tag", "flv_previous_size", "flv_size_limit",
            "flv_invalid_config", "flv_missing_config", "flv_invalid_sample", "flv_invalid_keyframe",
            "flv_timestamp_overflow", "flv_unsupported_config", "flv_unsupported_codec",
        )
        for (code in codes) {
            val malformed = FailureReason.MALFORMED
            val unsupported = FailureReason.UNSUPPORTED
            val reason = if (code.startsWith("flv_unsupported")) unsupported else malformed
            val first = PlaybackFailure(1, 1, 0, Backend.RUST_FLV, reason, FailureStage.DEMUX, code)
            fun report(failure: PlaybackFailure) = PlaybackRecovery(failure).appendDiagnostics("原报告", true)
            assertTrue(report(first).contains(code))
            assertFalse(report(first.copy(backend = Backend.MEDIA3)).contains(code))
            assertFalse(report(first.copy(backend = Backend.MEDIA_CODEC)).contains(code))
            assertFalse(report(first.copy(stage = FailureStage.READ)).contains(code))
            assertFalse(report(first.copy(reason = if (reason == malformed) unsupported else malformed)).contains(code))
            assertFalse(report(first.copy(detail = "$code?synthetic_marker")).contains(code))
            assertNull(safeFailureDetail(code))
        }
        val plan = PlaybackPlan()
        plan.open(0, 2)
        plan.begin()
        assertTrue(plan.recover(unsupported.copy(detail = "redirect_domain"), Backend.RUST_FLV))
        assertNull(plan.recovery.firstFailure?.detail)
        assertEquals(0, plan.index)
    }

    @Test fun closedPanelOrNoFailuresPreserveTheWholeReport() {
        val base = "会话 1 · 尝试 1   Media3 flv\n首帧提交 93ms   呈现 —   回调 147ms"
        val failure = PlaybackFailure(1, 1, 0, Backend.MEDIA3, FailureReason.NETWORK, FailureStage.READ)
        assertSame(base, PlaybackRecovery().appendDiagnostics(base, true))
        assertSame(base, PlaybackRecovery(failure).appendDiagnostics(base, false))
        val summary = PlaybackRecovery(failure).appendDiagnostics(base, true)
        assertEquals("$base\n首次失败  尝试 1  线路 1  读取 · 网络中断\n自动重试 0  其中换线 0", summary)
    }

    @Test fun reportDistinguishesFirstAndLastAndDisplaysOneBasedSourceNumbers() {
        val initial = PlaybackFailure(1, 1, 1, Backend.MEDIA3, FailureReason.INVALID_INPUT, FailureStage.OPEN,
            "redirect_domain")
        val latest = PlaybackFailure(1, 4, 2, Backend.MEDIA3, FailureReason.TIMEOUT, FailureStage.READ, "timeout")
        val recovery = PlaybackRecovery(latest, 3, 1, initial)
        val base = "会话 1 · 尝试 4   Media3"
        assertEquals(listOf(
            base,
            "首次失败  尝试 1  线路 2  打开输入 · 输入无效  redirect_domain",
            "最近失败  尝试 4  线路 3  读取 · 超时  timeout",
            "自动重试 3  其中换线 1",
        ), recovery.appendDiagnostics(base, true).lines())
    }

    @Test fun reportFiltersBothDetailFieldsAgainBeforeDisplayAndExport() {
        val first = PlaybackFailure(1, 1, 0, Backend.MEDIA_CODEC, FailureReason.DENIED, FailureStage.OPEN,
            "http_400\nsynthetic_marker")
        val last = first.copy(attempt = 2, detail = "redirect_path?synthetic_marker")
        val report = PlaybackRecovery(last, 1, 0, first).appendDiagnostics("原报告", true)
        assertEquals(4, report.lines().size)
        assertFalse(report.contains("http_"))
        assertFalse(report.contains("redirect_"))
        assertFalse(report.contains("synthetic_marker"))
        assertFalse(report.contains('?'))
    }

    @Test fun bridgeCausesTakePriorityOverWrapperAndDoNotStoreMessages() {
        val fallback = PlaybackIssue(FailureStage.OPEN, FailureReason.NETWORK)
        val known = listOf(
            LiveException.Timeout() to FailureReason.TIMEOUT,
            LiveException.Expired() to FailureReason.EXPIRED,
            LiveException.Forbidden() to FailureReason.DENIED,
            LiveException.VerificationRequired() to FailureReason.DENIED,
            LiveException.RateLimited() to FailureReason.LIMITED,
            LiveException.NotFound() to FailureReason.OFFLINE,
            LiveException.Offline() to FailureReason.OFFLINE,
            LiveException.Network() to FailureReason.NETWORK,
            LiveException.Cancelled() to FailureReason.CANCELLED,
            LiveException.InvalidInput() to FailureReason.INVALID_INPUT,
            LiveException.Unsupported() to FailureReason.UNSUPPORTED,
            LiveException.Malformed() to FailureReason.MALFORMED,
        )
        for ((error, reason) in known) {
            val issue = error.mediaIssue(fallback)
            val wrapper = IOException("synthetic_marker", IOException(StreamFailure(issue)))
            val actual = wrapper.mediaIssue(disconnected)
            assertEquals(PlaybackIssue(FailureStage.OPEN, reason), actual)
            assertFalse(actual.toString().contains("synthetic_marker"))
        }
        assertEquals(disconnected, IOException("synthetic_marker").mediaIssue(disconnected))
    }

    @Test fun media3DistinguishesSourceParsingDecoderAndAudioOutput() {
        fun classify(code: Int) = media3Issue(code, local = false)
        assertEquals(disconnected, classify(PlaybackException.ERROR_CODE_IO_UNSPECIFIED))
        assertEquals(FailureReason.FORMAT, media3Issue(PlaybackException.ERROR_CODE_IO_UNSPECIFIED, true).reason)
        assertEquals(unsupported, classify(PlaybackException.ERROR_CODE_PARSING_CONTAINER_UNSUPPORTED))
        assertEquals(PlaybackIssue(FailureStage.DEMUX, FailureReason.MALFORMED),
            classify(PlaybackException.ERROR_CODE_PARSING_MANIFEST_MALFORMED))
        assertEquals(PlaybackIssue(FailureStage.DECODER, FailureReason.DECODER_INIT),
            classify(PlaybackException.ERROR_CODE_DECODER_INIT_FAILED))
        assertEquals(PlaybackIssue(FailureStage.DECODER, FailureReason.DECODING),
            classify(PlaybackException.ERROR_CODE_DECODING_FAILED))
        assertEquals(FailureStage.AUDIO_OUTPUT, classify(PlaybackException.ERROR_CODE_AUDIO_TRACK_WRITE_FAILED).stage)
    }

    @Test fun rejectedRedirectUsesRouteRejectedTerminalFaultAndSafeDetail() {
        for (stage in listOf(FailureStage.OPEN, FailureStage.READ)) {
            for (reason in listOf(FailureReason.UNSUPPORTED, FailureReason.INVALID_INPUT)) {
                val issue = PlaybackIssue(stage, reason, detail = "redirect_domain")
                assertEquals(Fault.ROUTE_REJECTED, issue.terminalFault)
                val failure = PlaybackFailure(1, 1, 0, Backend.MEDIA3, reason, stage, "redirect_domain")
                assertEquals("redirect_domain", failure.safeDetail)
            }
        }
        assertEquals(Fault.FORMAT, unsupported.terminalFault)
        assertEquals(Fault.FORMAT, PlaybackIssue(FailureStage.VIDEO_OUTPUT, FailureReason.UNSUPPORTED).terminalFault)
        assertEquals(Fault.FORMAT, PlaybackIssue(FailureStage.OPEN, FailureReason.INVALID_INPUT,
            detail = "redirect_domain?synthetic").terminalFault)
        val unsafe = PlaybackFailure(1, 1, 0, Backend.MEDIA3, FailureReason.INVALID_INPUT,
            FailureStage.OPEN, "redirect_domain?synthetic")
        assertNull(unsafe.safeDetail)
    }
}
