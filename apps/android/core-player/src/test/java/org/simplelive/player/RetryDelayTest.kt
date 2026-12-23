package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test

class RetryDelayTest {
    @Test fun offlineTimeAndRepeatedNotificationsDoNotSpendTheBudget() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        plan.begin()
        assertTrue(plan.recover(PlaybackIssue(FailureStage.READ, FailureReason.NETWORK), Backend.MEDIA3))
        val reserved = plan.recovery
        val delay = RetryDelay(plan.backoffMs)
        assertNull(delay.update(10, false))
        assertNull(delay.update(60_000, false))
        assertEquals(450L, delay.update(60_000, true))
        assertEquals(450L, delay.update(60_000, true))
        assertEquals(300L, delay.update(60_150, true))
        assertNull(delay.update(60_200, false))
        assertNull(delay.update(120_200, false))
        assertEquals(250L, delay.update(120_200, true))
        assertEquals(1L, delay.update(120_449, true))
        assertEquals(0L, delay.update(120_450, true))
        assertEquals(reserved, plan.recovery)
        assertEquals(1, plan.attempt)
        assertEquals(2, plan.begin().attempt)
    }

    @Test fun offlineAtDeadlineStillRequiresAnAvailableNetwork() {
        val delay = RetryDelay(50)
        assertEquals(50L, delay.update(5, true))
        assertNull(delay.update(55, false))
        assertNull(delay.update(1_000, false))
        assertEquals(0L, delay.update(5_000, true))
        val resume = RetryDelay(0)
        assertNull(resume.update(1, false))
        assertEquals(0L, resume.update(2, true))
    }
}
