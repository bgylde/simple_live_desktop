package org.simplelive.danmaku

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class TimingTest {
    @Test fun frameCadenceMatchesTheRequestedRateAcrossDisplayRefreshRates() {
        for (hz in listOf(60, 90, 120, 144, 165, 240, 360)) for (fps in listOf(20, 30, 60, 90, 120, 144, 165, 240)) {
            if (fps > hz) continue
            val cadence = FrameCadence()
            val origin = 4_000_000_000L
            cadence.arm(origin, fps)
            var draws = 0
            for (i in 1..hz * 10) {
                val vsync = origin + i * 1_000_000_000L / hz
                if (cadence.due(vsync)) {
                    draws++
                    cadence.arm(vsync, fps)
                }
                assertTrue("屏幕 $hz Hz 目标 $fps FPS", cadence.delayMs(vsync, hz.toFloat()) >= 0)
            }
            assertEquals("屏幕 $hz Hz 目标 $fps FPS", fps * 10, draws)
        }
    }

    @Test fun fullRateUsesEveryRealVsyncAcrossFractionalDisplaysAndRateChanges() {
        val cadence = FrameCadence()
        val auto = DanmakuStyle.FPS_AUTO
        var time = 0L
        for (hz in listOf(59.94f, 90f, 119.88f, 120f, 120.1f, 144f, 165f, 240f, 360f, 50f)) {
            val rates = OverlayRates(hz)
            val target = rates.target(auto)
            assertEquals(rates.current, target)
            repeat(2000) {
                cadence.arm(time, target, target == rates.current)
                assertEquals(0L, cadence.delayMs(time, hz))
                time += (1_000_000_000.0 / hz).toLong()
                assertTrue(cadence.due(time))
            }
            // 降帧后不能沿用每个 vsync 都重绘的状态。
            cadence.arm(time, 20)
            assertTrue(!cadence.due(time + 20_000_000L))
            assertTrue(cadence.due(time + 50_000_000L))
            cadence.reset()
            assertTrue(!cadence.due(time + 100_000_000L))
            time += 100_000_000L
        }
    }

    @Test fun earlyVsyncDoesNotDrawAndStallsDoNotCauseCatchupBursts() {
        val cadence = FrameCadence()
        cadence.arm(0, 30)
        assertTrue(cadence.delayMs(0, 60f) in 20..30)
        assertTrue(!cadence.due(16_666_666))
        assertTrue(cadence.due(33_333_333))
        assertTrue(cadence.due(1_000_000_000))
        assertTrue(!cadence.due(1_016_666_666))
        cadence.arm(1_016_666_666, 60)
        assertEquals(0L, cadence.delayMs(1_016_666_666, 60f))
        assertTrue(cadence.due(1_033_333_333))
        cadence.reset()
        assertTrue(!cadence.due(2_000_000_000))
        cadence.arm(2_000_000_000, 20)
        assertTrue(!cadence.due(2_033_333_333))
        assertTrue(cadence.due(2_050_000_000))
    }

    @Test fun timedRunUsesAHalfOpenWindowEvenAfterTheWorkerStalls() {
        for (rate in listOf(5, 20, 50, 100, 200)) {
            val run = ReplaySchedule(rate, seconds = 12)
            val count = rate * 12L
            assertEquals(1, run.due(0, 0))
            assertEquals(1, run.due(count - 1, 11_999))
            assertEquals(1, run.due(count - 1, 60_000))
            assertEquals(0, run.due(count, 60_000))
            assertTrue(run.finished(count))
            assertTrue(!ReplaySchedule(rate).finished(count))
        }
    }

    @Test
    fun pressureScriptHitsEachBoundaryOnceThenSleeps() {
        val script = ReplaySchedule(null)
        var next = 0L
        for ((elapsed, total) in listOf(
            1999L to 0L, 2000L to 1L, 6999L to 100L, 7999L to 1100L,
            8000L to 1101L, 11999L to 1120L, 60000L to 1120L,
        )) {
            while (script.delayMs(next, elapsed) == 0L) next += script.due(next, elapsed)
            assertEquals(total, next)
        }
    }

    @Test fun highRefreshInterpolationPreservesFractionalMotionAcrossSpeedChanges() {
        val normal = MotionClock(2000, 1f)
        // 120 Hz 在整毫秒时钟上会交替前进 8、8、9 ms。位置插值应跟随真实帧间隔。
        for (frame in 0L..120L) {
            val ns = 2_000_000_000L + frame * 1_000_000_000L / 120
            assertEquals(frame * 1000.0 / 120, normal.atFrame(ns), 0.000001)
        }
        val slow = normal.atSpeed(2100, 0.5f)
        val paused = slow.atSpeed(2101, 0f)
        assertEquals(100.5, paused.atFrame(3_000_000_000), 0.0)
        val resumed = paused.atSpeed(3000, 2f)
        assertEquals(101.5, resumed.atFrame(3_000_500_000), 0.0)
        assertEquals(102L, resumed.now(3001))
    }

    @Test
    fun changeSpeedAndPausePreserveDistance() {
        val normal = MotionClock(2000, 1f)
        val fast = normal.atSpeed(3000, 2f)
        assertEquals(normal.now(3000), fast.now(3000))
        assertEquals(3000L, fast.now(4000))
        assertEquals(501L, fast.delayFor(1001))
        val paused = fast.atSpeed(4000, 0f)
        assertEquals(paused.now(4000), paused.now(9000))
        assertEquals(Long.MAX_VALUE, paused.delayFor(1000))
        val resumed = paused.atSpeed(9000, 0.5f)
        assertEquals(3500L, resumed.now(10000))
    }

    @Test
    fun replayIsRateBoundedAndIndependentOfWorkerJitter() {
        for (rate in listOf(5, 20, 50, 100, 200, 1000)) {
            val schedule = ReplaySchedule(rate)
            var next = 0L
            for (elapsed in listOf(0L, 41L, 212L, 337L, 990L, 999L)) {
                while (schedule.delayMs(next, elapsed) == 0L) {
                    val batch = schedule.due(next, elapsed)
                    assertTrue(batch in 1..64)
                    next += batch
                }
                assertEquals(0, schedule.due(next, elapsed))
            }
            assertEquals(rate.toLong(), next)
            assertEquals(1L, schedule.delayMs(next, 999L))
        }
    }
}
