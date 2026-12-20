package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test

class PlaybackTest {
    @Test fun staleAttemptCannotSpendNewBudget() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        val first = plan.begin()
        plan.open(1, 2, sameRoom = true)
        val second = plan.begin()
        assertEquals(first.session, second.session)
        assertNotEquals(first.attempt, second.attempt)
        assertFalse(plan.current(first))
        assertTrue(plan.current(second))
        plan.open(0, 1)
        val third = plan.begin()
        assertFalse(plan.current(second))
        assertNotEquals(second.session, third.session)
        assertEquals(1, third.attempt)
    }

    @Test fun failuresHavePerSourceAndTotalLimits() {
        val plan = PlaybackPlan()
        plan.open(1, 2)
        for (index in listOf(1, 1, 1, 0)) {
            plan.begin()
            assertEquals(index, plan.index)
            val next = plan.recover(Fault.NETWORK)
            assertEquals(index == 1, next)
        }
        plan.stable()
        assertTrue(plan.recover(Fault.NETWORK))
        assertEquals(0, plan.index)
    }

    @Test fun unsupportedSkipsToAlternateAndNeverLoops() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        plan.begin()
        assertTrue(plan.recover(Fault.FORMAT))
        assertEquals(1, plan.index)
        assertTrue(plan.compatible)
        plan.begin()
        assertFalse(plan.recover(Fault.FORMAT))
    }

    @Test fun codecFallbackDoesNotReplaceSource() {
        val plan = PlaybackPlan()
        plan.open(1, 3)
        plan.begin()
        assertTrue(plan.recover(Fault.FORMAT, custom = true))
        assertTrue(plan.compatible)
        assertEquals(1, plan.index)
        plan.begin()
        assertTrue(plan.recover(Fault.FORMAT))
        assertEquals(2, plan.index)
        plan.restart()
        assertFalse(plan.compatible)
        assertEquals(2, plan.index)
    }

    @Test fun frozenOutputRebuildsOncePerSourceThenStops() {
        val plan = PlaybackPlan()
        plan.open(0, 3)
        for ((attempt, source) in listOf(0, 0, 1, 1).withIndex()) {
            val key = plan.begin()
            assertEquals(attempt + 1, key.attempt)
            assertEquals(source, plan.index)
            assertEquals(attempt != 0, plan.compatible)
            assertEquals(attempt < 3, plan.recover(Fault.FROZEN, custom = attempt == 0))
        }
    }

    @Test fun outputAndNetworkRestartsShareTheSameBudget() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        plan.begin()
        assertTrue(plan.recover(Fault.NETWORK))
        plan.begin()
        assertTrue(plan.recover(Fault.FROZEN))
        assertEquals(0, plan.index)
        plan.begin()
        assertTrue(plan.recover(Fault.NETWORK))
        assertEquals(1, plan.index)
        plan.begin()
        assertFalse(plan.recover(Fault.FROZEN))
    }

    @Test fun recoveryOfFrozenOutputRequiresAnActiveSession() {
        val plan = PlaybackPlan()
        plan.open(0, 1)
        plan.begin()
        assertTrue(plan.recover(Fault.FROZEN))
        plan.begin()
        plan.background = true
        assertFalse(plan.recover(Fault.FROZEN))
        plan.background = false
        plan.paused = true
        assertFalse(plan.recover(Fault.FROZEN))
        plan.paused = false
        assertFalse(plan.recover(Fault.FROZEN))
        plan.stable()
        assertTrue(plan.recover(Fault.FROZEN))
        plan.stop()
        assertFalse(plan.recover(Fault.FROZEN))
    }

    @Test fun noAutomaticRetryForRestrictionsOrUserCancellation() {
        for (failure in listOf(Fault.DENIED, Fault.EXPIRED, Fault.CANCELLED, Fault.LIMITED, Fault.OFFLINE)) {
            val plan = PlaybackPlan()
            plan.open(0, 4)
            plan.begin()
            assertFalse(plan.recover(failure, custom = true))
        }
    }

    @Test fun sleepDoesNotLosePauseIntentOrRestartStoppedSessions() {
        val plan = PlaybackPlan()
        repeat(100) {
            plan.open(0, 1)
            val attempt = plan.begin()
            plan.paused = true
            plan.background = true
            assertFalse(plan.current(attempt))
            plan.background = false
            assertEquals(Phase.PAUSED, plan.blocked)
            plan.paused = false
            assertNull(plan.blocked)
            val resumed = plan.begin()
            assertFalse(plan.current(attempt))
            assertTrue(plan.current(resumed))
            plan.stop()
            plan.stop()
            assertFalse(plan.current(resumed))
            assertEquals(Phase.IDLE, plan.blocked)
        }
    }
}
