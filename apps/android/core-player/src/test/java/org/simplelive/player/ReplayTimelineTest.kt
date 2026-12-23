package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test

class ReplayTimelineTest {
    @Test fun displayOrderRemovesNonzeroOriginAndRetainsIrregularSpacing() {
        val pts = mutableListOf(915_000L, 900_000L, 971_000L, 949_500L)
        val timeline = ReplayTimeline(pts, 100)
        pts.clear()
        assertEquals(100L, timeline.cycleMs)
        assertEquals(4, timeline.framesPerCycle)
        assertEquals(0L, timeline.frameIndex(0))
        assertEquals(1L, timeline.frameIndex(15_000))
        assertEquals(2L, timeline.frameIndex(49_500))
        assertEquals(3L, timeline.frameIndex(71_000))
        for (invalid in listOf(Long.MIN_VALUE, -1L, 1L, 14_999L, 49_501L, 71_001L, 99_999L, 115_001L)) {
            assertThrows(IllegalArgumentException::class.java) { timeline.frameIndex(invalid) }
        }
    }

    @Test fun windowExcludesStartAndIncludesEndAcrossLoopPadding() {
        val timeline = ReplayTimeline(listOf(10_000L, 24_000L, 80_000L), 100)
        fun count(start: Long, end: Long) = timeline.frameIndex(end) - timeline.frameIndex(start)
        assertEquals(0L, count(14_000, 14_000))
        assertEquals(1L, count(70_000, 100_000))
        assertEquals(3L, count(14_000, 114_000))
        assertEquals(8L, count(70_000, 314_000))
        assertThrows(IllegalArgumentException::class.java) { timeline.frameIndex(299_999) }
    }

    @Test fun invalidCycleDuplicateAndOutOfRangeSamplesAreRejected() {
        for (cycle in listOf(-1L, 0L, Long.MAX_VALUE / 1_000L + 1, Long.MAX_VALUE)) {
            assertThrows(IllegalArgumentException::class.java) { ReplayTimeline(listOf(0L), cycle) }
        }
        for (pts in listOf(emptyList(), listOf(-1L), listOf(Long.MIN_VALUE, Long.MAX_VALUE),
            listOf(5L, 8L, 5L), listOf(42L, 1_042L), listOf(0L, Long.MAX_VALUE))) {
            assertThrows(IllegalArgumentException::class.java) { ReplayTimeline(pts, 1) }
        }
    }

    @Test fun longTimebaseAndHighestRepresentableIndexStayExact() {
        val cycle = Long.MAX_VALUE / 1_000L
        val sparse = ReplayTimeline(listOf(Long.MAX_VALUE, Long.MAX_VALUE - 20L), cycle)
        assertEquals(3L, sparse.frameIndex(cycle * 1_000L + 20L))
        val dense = ReplayTimeline(List(1_000) { it.toLong() }, 1)
        assertEquals(Long.MAX_VALUE, dense.frameIndex(Long.MAX_VALUE))
    }

    @Test fun twelveHoursOfLoopingDoNotAccumulateRoundingError() {
        val offsets = longArrayOf(0, 17_000, 33_000)
        val pts = List(1_440) { 80_000L + (it / 3) * 50_000L + offsets[it % 3] }
        val timeline = ReplayTimeline(pts, 24_000)
        val end = 12L * 60 * 60 * 1_000_000
        assertEquals(2_592_000L, timeline.frameIndex(end))
        assertEquals(2_591_999L, timeline.frameIndex(end - 17_000))
        assertEquals(2_592_000L, timeline.frameIndex(end + 33_000) - timeline.frameIndex(33_000))
    }
}
