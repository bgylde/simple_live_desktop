package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class ReplayReportTest {
    @Test fun nearestRankIgnoresAnEmptyTailAndMarksOverflow() {
        val samples = Milliseconds()
        assertEquals("—", samples.p95())
        repeat(18) { samples.record(8) }
        samples.record(5000)
        samples.record(5001)
        assertEquals(20L, samples.count)
        assertEquals("5000ms", samples.p95())
        samples.record(80_000)
        assertEquals(">5000ms", samples.p95())
    }

    @Test fun reportSeparatesBatchTimingFromNonemptyFrameIntervals() {
        var checks = 0
        val report = ReplayReport(true) { checks++ }
        report.input(24, 4096)
        report.delivered(0)
        report.delivered(6)
        report.drawn(0, 3)
        report.drawn(34, 2)
        report.drawn(1000, 0)
        assertEquals(0, checks)
        report.input(36, 0)
        report.finished()
        assertEquals(1, checks)
        assertEquals(36L, report.total)
        assertEquals(3, report.visiblePeak)
        assertEquals(1L, report.frameIntervals)
        assertEquals(2L, report.deliveries)
        val summary = report.summary()
        assertTrue(summary.contains("输入 36"))
        assertTrue(summary.contains("可见峰值 3"))
        assertTrue(summary.contains("缓存峰值 4 KiB"))
        assertTrue(summary.contains("帧 P95 34ms (1)"))
        assertTrue(summary.contains("等待 P95 6ms (2)"))
    }

    @Test fun disabledReportStillSignalsFinalExit() {
        var checks = 0
        val report = ReplayReport(false) { checks++ }
        report.input(5, 1024)
        report.delivered(2)
        report.drawn(33, 1)
        report.finished()
        assertEquals(1, checks)
        report.drawn(33, 0)
        assertEquals(2, checks)
        assertEquals(0L, report.frameIntervals)
        assertEquals(0L, report.deliveries)
        assertEquals("", report.summary())
    }
}
