package org.simplelive.player

import org.junit.Assert.*
import org.junit.Test
import org.simplelive.player.HevcPolicy.Decision

class HevcPolicyTest {
    private val stream = HevcStream(1280, 720, 8)
    private val hardware = HevcDecoder("fast", HevcDecoderKind.HARDWARE)
    private val software = HevcDecoder("safe", HevcDecoderKind.SOFTWARE)
    private val both = listOf(software, hardware)

    private fun rate(fps: Int) = HevcRate().apply {
        for (i in 0..fps) packet(21_000L + (i * 1_000L / fps) * 1_000L)
    }

    @Test fun annexBConfigRequiresAllThreeParameterSetsInOrder() {
        fun nal(type: Int) = byteArrayOf(0, 0, 0, 1, (type * 2).toByte(), 1, 7)
        val (vps, sps, pps) = listOf(nal(32), nal(33), nal(34))
        assertArrayEquals(vps + sps + pps, stream.csd(vps, sps, pps))
        for (invalid in listOf(ByteArray(0), nal(32), nal(34), ByteArray(70_000),
            sps.copyOf().apply { this[3] = 0 }, sps.copyOf().apply { this[5] = 0 })) {
            assertThrows(IllegalArgumentException::class.java) { stream.csd(vps, invalid, pps) }
        }
        assertThrows(IllegalArgumentException::class.java) { HevcStream(1280, 720, 12) }
        assertThrows(IllegalArgumentException::class.java) { HevcStream(4097, 1080, 10) }
    }

    @Test fun hardwareIsPreferredAndSoftwareRequiresAnExplicitOptIn() {
        val normal = HevcPolicy(stream, both, allowSoftware = false, softwareOnly = false)
        assertNull(normal.fallback)
        assertEquals(Decision.HARDWARE, normal.choose(0, HevcRate(), false) { error("硬解无需软解温控") })
        for (kind in listOf(HevcDecoderKind.SOFTWARE, HevcDecoderKind.UNVERIFIED)) {
            val policy = HevcPolicy(stream, listOf(HevcDecoder("decoder", kind)), false, false)
            assertEquals(Decision.REJECT, policy.choose(0, rate(30), false) { true })
        }
        val empty = HevcPolicy(stream, emptyList(), true, false)
        assertEquals(Decision.REJECT, empty.choose(0, rate(30), false) { true })
    }

    @Test fun rateMustBeObservedWithoutWaitingThroughBackpressure() {
        val unknown = HevcRate()
        val policy = HevcPolicy(stream, both, true, true)
        assertNull(policy.hardware)
        assertEquals(Decision.WAIT, policy.choose(1_000, unknown, false) { true })
        assertEquals(Decision.WAIT, policy.choose(1_299, unknown, false) { true })
        assertEquals(Decision.REJECT, policy.choose(1_300, unknown, false) { true })
        val blocked = HevcPolicy(stream, listOf(software), true, false)
        assertEquals(Decision.REJECT, blocked.choose(0, unknown, true) { true })
        assertEquals(Decision.SOFTWARE, blocked.choose(0, rate(30), true) { true })
    }

    @Test fun softwareCeilingsAndThermalStatusCannotBeBypassed() {
        for (input in listOf(HevcStream(1920, 1080, 8), HevcStream(720, 1280, 10))) {
            assertNull(HevcPolicy(input, both, true, false).fallback)
        }
        val policy = HevcPolicy(stream, both, true, true)
        assertEquals(Decision.REJECT, policy.choose(0, rate(24), false) { false })
        assertEquals(Decision.REJECT, policy.choose(0, rate(60), false) { true })
        assertEquals(Decision.SOFTWARE, policy.choose(0, rate(30), false) { true })
        val timing = rate(25)
        assertTrue(timing.accepted)
        timing.packet(0)
        assertFalse(timing.accepted)
        repeat(20) { timing.packet((it + 1) * 16_667L) }
        assertTrue(timing.exceeded)
        timing.packet(0)
        assertTrue(timing.exceeded)
    }

    @Test fun softwareRetryUsesFreshAttemptThenSwitchesToCompatibleSourceOrStops() {
        val plan = PlaybackPlan()
        plan.open(0, 2)
        val first = plan.begin()
        assertTrue(plan.recover(Fault.HEVC_SOFTWARE, custom = true))
        assertTrue(plan.softwareOnly)
        assertFalse(plan.compatible)
        assertEquals(0, plan.index)
        val next = plan.begin()
        assertEquals(first.attempt + 1, next.attempt)
        assertFalse(plan.current(first))
        assertEquals(first.session, next.session)
        assertTrue(plan.recover(Fault.HEVC_UNAVAILABLE, custom = true))
        assertTrue(plan.compatible)
        assertFalse(plan.softwareOnly)
        assertEquals(1, plan.index)
        plan.begin()
        assertFalse(plan.recover(Fault.HEVC_UNAVAILABLE))
        plan.open(0, 1)
        plan.begin()
        assertFalse(plan.recover(Fault.HEVC_UNAVAILABLE, custom = true))
    }
}
