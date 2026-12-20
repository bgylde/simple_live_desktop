package org.simplelive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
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
}
