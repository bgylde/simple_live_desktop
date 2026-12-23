package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test
import uniffi.simple_live_ffi.LiveException

class ChatStatusTest {
    @Test fun reconnectAndRecoveryDoNotRequireMessages() {
        val status = ChatStatus()
        assertTrue(status.canSubscribe)
        repeat(3) { status.update(ChatIssue.RECONNECTING) }
        assertEquals(ChatIssue.RECONNECTING, status.issue)
        status.update(null)
        assertNull(status.issue)
        status.update(ChatIssue.RECONNECTING)
        status.pause()
        assertNull(status.issue)
        assertNull(LiveException.Cancelled().chatIssue())
    }

    @Test fun onlyExplicitEnableCanRestartExhaustedNetworkRetry() {
        for (error in listOf(LiveException.Network(), LiveException.Timeout())) {
            val status = ChatStatus()
            status.update(ChatIssue.RECONNECTING)
            status.update(error.chatIssue())
            status.pause()
            status.update(null)
            assertFalse(status.canSubscribe)
            assertEquals(ChatIssue.INTERRUPTED, status.issue)
            status.enable()
            assertTrue(status.canSubscribe)
            assertNull(status.issue)
        }
    }

    @Test fun denialAndProtocolErrorsDoNotRetryOnTheSameFeed() {
        for ((error, expected) in listOf(
            LiveException.Forbidden() to ChatIssue.DENIED,
            LiveException.RateLimited() to ChatIssue.DENIED,
            LiveException.VerificationRequired() to ChatIssue.DENIED,
            LiveException.Unsupported() to ChatIssue.UNSUPPORTED,
            LiveException.Malformed() to ChatIssue.UNAVAILABLE,
        )) {
            val status = ChatStatus()
            status.update(error.chatIssue())
            repeat(4) {
                status.pause()
                status.enable()
                status.update(ChatIssue.RECONNECTING)
            }
            assertEquals(expected, status.issue)
            assertFalse(status.canSubscribe)
        }
    }
}
