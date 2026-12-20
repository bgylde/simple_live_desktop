package org.simplelive.tv

import org.junit.Assert.*
import org.junit.Test
import org.simplelive.android.PlaybackPowerPolicy
import org.simplelive.android.PowerPressure
import org.simplelive.android.PowerReading
import org.simplelive.danmaku.OverlayLoad.*

class PlaybackPowerTest {
    private val idle = PowerReading()
    private val low = PowerReading(lowBattery = true)
    private val saver = PowerReading(powerSave = true)
    private val warm = PowerReading(thermal = PowerPressure.MODERATE)
    private val hot = PowerReading(thermal = PowerPressure.SEVERE)

    @Test fun batteryLevelRequiresPresentUnpluggedDeviceAndValidRatioOrSystemSignal() {
        fun low(level: Int, scale: Int, signal: Boolean = false) =
            PowerReading.batteryLow(true, false, signal, level, scale)
        assertTrue(low(0, 100))
        assertTrue(low(3, 20))
        assertFalse(low(31, 200))
        assertTrue(low(20, 100, signal = true))
        assertFalse(low(-1, 100))
        assertFalse(low(0, 0))
        assertFalse(low(101, 100))
        assertFalse(low(Int.MAX_VALUE / 2, Int.MAX_VALUE))
        assertFalse(PowerReading.batteryLow(false, false, true, 0, 100))
        assertFalse(PowerReading.batteryLow(true, true, true, 1, 100))
    }

    @Test fun noPressureHasNoDeadlineEvenWithLateTimer() {
        val policy = PlaybackPowerPolicy()
        policy.update(idle, 0)
        policy.elapse(999_999)
        assertEquals(NORMAL, policy.load)
        assertNull(policy.deadlineMs)
    }

    @Test fun batterySaverAndThermalPressureEachReduceFirstThenSaveAfterOneMinute() {
        for (input in listOf(low, saver, warm)) {
            val policy = PlaybackPowerPolicy()
            policy.update(input, 2_000)
            assertEquals(REDUCED, policy.load)
            assertEquals(62_000L, policy.deadlineMs)
            policy.elapse(61_999)
            assertEquals(REDUCED, policy.load)
            policy.elapse(62_000)
            assertEquals(SAVING, policy.load)
            assertNull(policy.deadlineMs)
        }
    }

    @Test fun changingPressureSourcesAndDuplicateReportsDoNotStarveEscalation() {
        val policy = PlaybackPowerPolicy()
        policy.update(low, 0)
        policy.update(low, 12_000)
        policy.update(low.copy(powerSave = true), 22_000)
        policy.update(saver, 36_000)
        policy.update(warm, 59_999)
        assertEquals(60_000L, policy.deadlineMs)
        policy.elapse(60_000)
        assertEquals(SAVING, policy.load)
        policy.update(saver, 71_000)
        assertNull(policy.deadlineMs)
    }

    @Test fun severeHeatSavesImmediatelyAndRecoveryRequiresAllPressureToClear() {
        val policy = PlaybackPowerPolicy()
        policy.update(hot.copy(lowBattery = true), 0)
        assertEquals(SAVING, policy.load)
        assertNull(policy.deadlineMs)
        policy.update(low, 5_000)
        policy.elapse(120_000)
        assertEquals(SAVING, policy.load)
        policy.update(idle, 123_000)
        policy.elapse(182_999)
        assertEquals(SAVING, policy.load)
        policy.elapse(183_000)
        assertEquals(REDUCED, policy.load)
        policy.update(idle, 220_000)
        policy.elapse(242_999)
        assertEquals(REDUCED, policy.load)
        policy.elapse(243_000)
        assertEquals(NORMAL, policy.load)
        assertNull(policy.deadlineMs)
    }

    @Test fun interruptedCooldownCannotReuseStaleDeadline() {
        val policy = PlaybackPowerPolicy()
        policy.update(hot, 0)
        policy.update(idle, 1_000)
        policy.update(warm, 60_999)
        assertNull(policy.deadlineMs)
        policy.update(idle, 61_000)
        policy.elapse(61_001)
        assertEquals(SAVING, policy.load)
        policy.elapse(121_000)
        assertEquals(REDUCED, policy.load)
        policy.update(saver, 180_999)
        policy.elapse(181_000)
        assertEquals(REDUCED, policy.load)
        policy.elapse(240_999)
        assertEquals(SAVING, policy.load)
    }

    @Test fun lateCallbackNeverSkipsARecoveryStep() {
        val policy = PlaybackPowerPolicy()
        policy.update(hot, 0)
        policy.update(idle, 1_000)
        policy.elapse(500_000)
        assertEquals(REDUCED, policy.load)
        assertEquals(560_000L, policy.deadlineMs)
        policy.elapse(559_999)
        assertEquals(REDUCED, policy.load)
        policy.elapse(560_000)
        assertEquals(NORMAL, policy.load)
    }

    @Test fun shortPressureDoesNotEscalateDuringCooldown() {
        val policy = PlaybackPowerPolicy()
        policy.update(saver, 0)
        policy.update(idle, 59_999)
        policy.elapse(60_000)
        assertEquals(REDUCED, policy.load)
        policy.elapse(119_999)
        assertEquals(NORMAL, policy.load)
        policy.update(low, 120_000)
        policy.update(hot, 121_000)
        assertEquals(SAVING, policy.load)
        assertNull(policy.deadlineMs)
    }
}
