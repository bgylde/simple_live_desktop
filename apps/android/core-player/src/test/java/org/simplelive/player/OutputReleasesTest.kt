package org.simplelive.player

import java.util.concurrent.CountDownLatch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.simplelive.player.OutputReleases.State

class OutputReleasesTest {
    @Test fun runningPlayersDoNotReserveOtherPlayersOutputs() {
        val first = OutputReleases()
        val other = OutputReleases()
        assertEquals(State.READY, first.state(10, 10))
        first.track(Thread.currentThread(), 20)
        assertEquals(State.WAITING, first.state(30, 30))
        assertEquals(State.READY, other.state(30, 30))
    }

    @Test fun timeoutIsBoundedAndRetryCannotBypassAnUnreleasedOutput() {
        val gate = OutputReleases()
        val release = CountDownLatch(1)
        val worker = Thread { release.await() }.apply { start() }
        try {
            gate.track(worker, 500)
            assertEquals(State.WAITING, gate.state(600, 3_499))
            assertEquals(State.TIMEOUT, gate.state(600, 3_500))
            assertEquals(State.TIMEOUT, gate.state(5_000, 5_000))
        } finally {
            release.countDown()
            worker.join(2_000)
        }
        assertFalse(worker.isAlive)
        assertEquals(State.READY, gate.state(5_000, 5_001))
    }

    @Test fun latePlaybackThreadCannotExtendTheOriginalWait() {
        val gate = OutputReleases()
        gate.track(Thread.currentThread(), 2_900)
        assertEquals(State.WAITING, gate.state(0, 2_999))
        assertEquals(State.TIMEOUT, gate.state(0, 3_000))
    }

    @Test fun timeoutSeparatesCurrentWaitFromRetiringThreadsAndOmitsNames() {
        val gate = OutputReleases()
        val release = CountDownLatch(1)
        val worker = Thread({ release.await() }, "private-marker").apply { start() }
        try {
            gate.track(worker, 100, control = true)
            gate.track(Thread.currentThread(), 2_100)
            assertEquals(State.TIMEOUT, gate.state(3_000, 3_100))
            val report = gate.timeoutSummary(3_000, 3_100)
            assertTrue(report.startsWith("退出等待 100ms 最久 3000ms 控制 1 播放 1 位置 "))
            assertFalse(report.contains("private-marker"))
        } finally {
            release.countDown()
            worker.join(2_000)
        }
        assertFalse(worker.isAlive)
    }
}
