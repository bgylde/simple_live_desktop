package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.simplelive.danmaku.OverlayLoad.NORMAL
import org.simplelive.danmaku.OverlayLoad.REDUCED
import org.simplelive.danmaku.OverlayLoad.SAVING

class OverlayLoadTest {
    @Test fun allSupportedStyleRatesRespectTheUserAndTheOriginalDensityBands() {
        for (fps in 10..240) {
            val limit = when (fps) {
                in 10..20 -> 40
                in 21..30 -> 100
                else -> 200
            }
            assertEquals(fps, NORMAL.fps(fps))
            assertEquals(fps, REDUCED.fps(fps))
            assertEquals(minOf(20, fps), SAVING.fps(fps))
            assertEquals(limit, NORMAL.visibleLimit(fps))
            assertEquals(limit / 2, REDUCED.visibleLimit(fps))
            assertEquals(if (fps <= 20) 20 else 40, SAVING.visibleLimit(fps))
        }
        assertTrue(NORMAL.outline && !REDUCED.outline && !SAVING.outline)
    }

    @Test fun hotSwitchRearmsTheCadenceWithoutChangingTheRequestedRate() {
        for (hz in listOf(60, 90, 120)) {
            val cadence = FrameCadence()
            var now = 0L
            for ((load, expected) in listOf(NORMAL to 60, REDUCED to 60, SAVING to 20, NORMAL to 60)) {
                cadence.reset()
                cadence.arm(now, load.fps(60))
                val start = now
                var draws = 0
                for (index in 1..hz) {
                    now = start + index * 1_000_000_000L / hz
                    if (cadence.due(now)) draws++
                }
                assertEquals("$hz Hz $load", expected, draws)
            }
        }
    }
}
