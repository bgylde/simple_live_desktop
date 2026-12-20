package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class OverlayRatesTest {
    private val auto = DanmakuStyle.FPS_AUTO

    @Test fun choicesCoverThePanelWithoutInventingFasterModes() {
        val old = OverlayRates(59.94f)
        assertEquals(listOf(20, 30, 60), old.choices())
        assertEquals(60, old.target(144))
        assertEquals(0f, old.preference(auto, OverlayLoad.NORMAL))
        val fast = OverlayRates(60f, listOf(119.88f, 120f, 144f, 165f, 240f, 280f))
        assertEquals(listOf(20, 30, 60, 90, 120, 144, 165, 240, 280), fast.choices())
        assertEquals(60, fast.target(auto))
        assertEquals(280f, fast.preference(auto, OverlayLoad.NORMAL))
        assertEquals(119.88f, fast.preference(120, OverlayLoad.NORMAL))
        assertEquals(0f, fast.preference(60, OverlayLoad.NORMAL))
    }

    @Test fun bothMenusKeepAutoFirstAndPreserveAnUnavailableFixedChoice() {
        val fast = OverlayRates(119.88f, listOf(60f, 144f, 165f)).choices()
        val automatic = overlayFpsOptions(fast, auto)
        assertEquals(listOf(auto, 20, 30, 60, 90, 120, 144, 165), automatic.map { it.fps })
        assertEquals("自动 · 跟随屏幕刷新率", automatic.first().label)
        assertEquals(automatic, overlayFpsOptions(fast, 120))
        val limited = overlayFpsOptions(OverlayRates(60f).choices(), 120)
        assertEquals(listOf(auto, 20, 30, 60, 120), limited.map { it.fps })
        assertEquals("120 FPS（受当前屏幕限制）", limited.last().label)
    }

    @Test fun switchingScreensOrSavingPowerDoesNotReplaceTheStoredTarget() {
        for (fps in listOf(auto, 144)) {
            val actual = listOf(144f, 60f, 119.88f, 240f).map { hz ->
                val rates = OverlayRates(hz)
                val target = rates.target(fps)
                assertEquals(0f, rates.preference(fps, OverlayLoad.SAVING))
                assertEquals(20, OverlayLoad.SAVING.fps(target))
                assertEquals(40, OverlayLoad.SAVING.visibleLimit(target))
                assertEquals(200, OverlayLoad.NORMAL.visibleLimit(target))
                OverlayLoad.NORMAL.fps(target)
            }
            assertEquals(listOf(144, 60, 120, if (fps == auto) 240 else 144), actual)
        }
    }

    @Test fun invalidDisplayInfoHasASafeFallback() {
        val invalid = listOf(0f, -1f, Float.NaN, Float.POSITIVE_INFINITY)
        for (hz in invalid) {
            val rates = OverlayRates(hz, invalid)
            assertEquals(60, rates.target(auto))
            assertTrue(rates.choices().all { it in 1..60 })
        }
    }
}
