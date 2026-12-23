package org.simplelive.tv

import org.junit.Assert.*
import org.junit.Test
import org.simplelive.tv.PhoneOption.*

class PhoneOptionsTest {
    @Test fun fourFieldsOnlyAndAllExactTvSteps() {
        assertEquals(setOf("DanmuEnable", "DanmuSize", "DanmuArea", "DanmuOpacity"),
            PhoneOption.entries.map { it.source }.toSet())
        for (field in PhoneOption.entries) {
            assertTrue(field.default in field.choices)
            if (field == ENABLED) continue
            for (value in field.choices) {
                val raw = if (field == SIZE) "$value.0" else "${value / 100.0}"
                assertEquals(value, field.mapNumber(raw))
            }
        }
        assertEquals(50, AREA.mapNumber("5e-1"))
        assertEquals(85, OPACITY.mapNumber("0.8500"))
    }

    @Test fun noRoundingToTheClosestValue() {
        assertNull(SIZE.mapNumber("17"))
        assertNull(SIZE.mapNumber("18.01"))
        assertNull(AREA.mapNumber("0.8"))
        assertNull(OPACITY.mapNumber("0.85000000000000001"))
        for (raw in listOf("-2", "49", "NaN", "1E50000", "1.4e-10000")) {
            assertThrows(IllegalArgumentException::class.java) { SIZE.mapNumber(raw) }
        }
        assertThrows(IllegalArgumentException::class.java) { AREA.mapNumber("25") }
        assertThrows(IllegalArgumentException::class.java) { OPACITY.mapNumber("0.01") }
    }

    @Test fun absentDefaultsRemainAbsentAndUndoProtectsLaterEdits() {
        val current = mapOf(AREA to 75, OPACITY to 30)
        val imported = mapOf(ENABLED to 1, SIZE to 16, AREA to 75, OPACITY to 70)
        val changes = phoneChanges(current, imported)
        assertEquals(listOf(PhoneChange(SIZE, null, 16), PhoneChange(OPACITY, 30, 70)), changes)
        assertTrue(changes.first().describe(true).contains("20 dp（默认）"))
        assertTrue(phoneChanges(current + imported, imported).isEmpty())
        assertEquals(listOf(changes.first()), reversiblePhoneChanges(current + imported + (OPACITY to 85), changes))
        assertTrue(reversiblePhoneChanges(current, changes).isEmpty())
    }
}
