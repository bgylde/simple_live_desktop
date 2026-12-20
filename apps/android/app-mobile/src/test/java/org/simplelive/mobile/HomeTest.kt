package org.simplelive.mobile

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class HomeTest {
    @Test fun restoreUsesCanonicalKeyAndKeepsTheCardNearItsPreviousRow() {
        val anchor = HomeAnchor("huya:7", 3, 1, 48, true)
        val sameRoom = listOf("douyu:7", "huya:5", "huya:6", "huya:7", "huya:8")
        assertEquals(anchor, anchor.restore(sameRoom))
        assertEquals(anchor.copy(index = 4, first = 2), anchor.restore(listOf("huya:9") + sameRoom))
        assertEquals(anchor.copy(index = 0, first = 0), anchor.restore(listOf("huya:7", "douyu:7")))
    }

    @Test fun disappearingLastFavoriteFallsBackToTheNearestSurvivor() {
        val anchor = HomeAnchor("douyu:9", 3, 1, 0, false)
        assertEquals(anchor.copy(key = "huya:1", index = 1, first = 0),
            anchor.restore(listOf("huya:9", "huya:1")))
        assertNull(anchor.restore(emptyList()))
    }

    @Test fun compactAudienceUsesChineseUnitsWithoutRoundingUp() {
        assertEquals("", audienceLabel(0))
        assertEquals("9999", audienceLabel(9999))
        assertEquals("1万", audienceLabel(10_000))
        assertEquals("1.2万", audienceLabel(12_999))
        assertEquals("9999.9万", audienceLabel(99_999_999))
        assertEquals("1.5亿", audienceLabel(159_000_000))
        assertEquals("92233720368.5亿", audienceLabel(Long.MAX_VALUE))
    }
}
