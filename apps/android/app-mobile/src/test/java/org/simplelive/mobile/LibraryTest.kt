package org.simplelive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class LibraryTest {
    @Test fun liveDurationIgnoresInvalidStartsAndRoundsDownToMinutes() {
        listOf(null, -1L, 0L, 10_001L).forEach { assertNull(liveDuration(it, 10_000L)) }
        assertEquals("开播了不足1分钟", liveDuration(1000, 1059))
        assertEquals("开播了1分钟", liveDuration(1000, 1060))
        assertEquals("开播了1小时", liveDuration(1000, 4600))
        assertEquals("开播了1小时5分钟", liveDuration(1000, 4959))
    }

    @Test fun concurrencyIsBoundedInAutomaticAndManualModes() {
        assertEquals(1, followWorkerLimit(0, 0))
        assertEquals(2, followWorkerLimit(0, 2))
        assertEquals(4, followWorkerLimit(0, 32))
        assertEquals(4, followWorkerLimit(21, 16))
        assertEquals(2, followWorkerLimit(-1, 2))
        for (count in 1..20) assertEquals(count, followWorkerLimit(count, 8))
    }

    @Test fun historyOmitsOnlyTheMatchingDayOrYear() {
        val today = "2026-12-20"
        assertEquals("12:33", historyLabel("2026-12-20T12:33:59", today))
        assertEquals("12-19 23:59", historyLabel("2026-12-19 23:59:59.999", today))
        assertEquals("2025-12-20 12:33", historyLabel("2025-12-20T12:33:00", today))
    }

    @Test fun followAutoUpdateIntervalRespectsSwitchAndBoundsMinutes() {
        assertNull(followAutoUpdateIntervalMs(enabled = false, minutes = 10))
        assertEquals(60_000L, followAutoUpdateIntervalMs(enabled = true, minutes = 0))
        assertEquals(600_000L, followAutoUpdateIntervalMs(enabled = true, minutes = 10))
        assertEquals(1439 * 60_000L, followAutoUpdateIntervalMs(enabled = true, minutes = 2000))
    }

    @Test fun followStatusReuseFollowsAutoUpdateSettingInsteadOfFixedOneMinute() {
        val intervalMs = 10 * 60_000L
        assertTrue(shouldReuseFollowStatus(updatedAtMs = 1_000L, nowMs = 999_999_999L, autoUpdateIntervalMs = null))
        assertTrue(shouldReuseFollowStatus(updatedAtMs = 10_000L, nowMs = 130_000L, autoUpdateIntervalMs = intervalMs))
        assertTrue(shouldReuseFollowStatus(updatedAtMs = 10_000L, nowMs = 10_000L + intervalMs - 1, autoUpdateIntervalMs = intervalMs))
        assertFalse(shouldReuseFollowStatus(updatedAtMs = 10_000L, nowMs = 10_000L + intervalMs, autoUpdateIntervalMs = intervalMs))
        assertFalse(shouldReuseFollowStatus(updatedAtMs = 10_000L, nowMs = 9_999L, autoUpdateIntervalMs = intervalMs))
    }

    @Test fun followAutoUpdateDelayUsesRemainingTimeAndMinimumFloor() {
        val intervalMs = 10 * 60_000L
        assertEquals(intervalMs, nextFollowAutoUpdateDelayMs(null, nowMs = 120_000L, intervalMs = intervalMs))
        assertEquals(8 * 60_000L, nextFollowAutoUpdateDelayMs(10_000L, nowMs = 130_000L, intervalMs = intervalMs))
        assertEquals(1_000L, nextFollowAutoUpdateDelayMs(10_000L, nowMs = 10_000L + intervalMs - 200L, intervalMs = intervalMs))
        assertEquals(1_000L, nextFollowAutoUpdateDelayMs(10_000L, nowMs = 10_000L + intervalMs + 30_000L, intervalMs = intervalMs))
        assertEquals(intervalMs, nextFollowAutoUpdateDelayMs(50_000L, nowMs = 10_000L, intervalMs = intervalMs))
    }

    @Test fun expiredFollowStatusWaitsForRateLimitBeforeAutoRefresh() {
        assertEquals(45_000L, nextFollowAutoUpdateDelayMs(0L, 75_000L, 60_000L, limitedUntilMs = 120_000L))
        assertEquals(1_000L, nextFollowAutoUpdateDelayMs(0L, 120_000L, 60_000L, limitedUntilMs = 120_000L))
    }
}
