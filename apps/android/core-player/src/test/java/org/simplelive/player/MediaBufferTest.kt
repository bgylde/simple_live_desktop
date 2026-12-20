package org.simplelive.player

import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test

class MediaBufferTest {
    private fun frame(timeUs: Long, bytes: Int = 8) = Sample(timeUs, "avc", ByteArray(bytes))

    @Test fun queuedSamplesKeepDecodeOrderAcrossBFrames() {
        val queue = MediaBuffer<String>(32)
        for (time in listOf(0L, 80_000L, 40_000L, 120_000L)) queue.put(frame(time))
        assertEquals(120_000L, queue.durationUs)
        for (time in listOf(0L, 80_000L, 40_000L, 120_000L)) {
            assertEquals(time, queue.peek()?.timeUs)
            queue.remove()
        }
        assertNull(queue.peek())
        assertEquals(0L, queue.durationUs)
    }

    @Test fun enqueueBlocksAtEitherLimitAndRespondsToCancellation() {
        for (byteLimit in listOf(8, 64)) {
            val queue = MediaBuffer<String>(byteLimit, durationLimitUs = 40_000L)
            queue.put(frame(0))
            val started = CountDownLatch(1)
            val cancelled = CountDownLatch(1)
            val reader = Thread {
                try {
                    started.countDown()
                    queue.put(frame(if (byteLimit == 8) 20_000L else 80_000L))
                } catch (_: InterruptedException) {
                    cancelled.countDown()
                }
            }
            reader.start()
            assertTrue(started.await(1, TimeUnit.SECONDS))
            reader.interrupt()
            assertTrue(cancelled.await(1, TimeUnit.SECONDS))
            queue.remove()
            assertNull(queue.peek())
        }
    }

    @Test fun oversizedAndDiscontinuousSamplesAreRejectedInsteadOfBlocking() {
        val queue = MediaBuffer<String>(16)
        queue.put(frame(1_000_000))
        for (value in listOf(frame(1_000_001, 17), frame(0), frame(10_000_000))) {
            assertTrue(runCatching { queue.put(value) }.exceptionOrNull() is IllegalArgumentException)
        }
    }

    @Test fun releasingVideoUnblocksAudioAndResumeWaitsForANewKeyframe() {
        val queue = MediaBuffer<String>(8)
        queue.put(frame(0), keyframe = true)
        val started = CountDownLatch(1)
        val done = CountDownLatch(1)
        val producer = Thread {
            started.countDown()
            queue.put(frame(40_000))
            done.countDown()
        }
        producer.start()
        assertTrue(started.await(1, TimeUnit.SECONDS))
        queue.setVideoEnabled(false)
        assertTrue(done.await(1, TimeUnit.SECONDS))
        queue.put(frame(4_000_000), keyframe = true)
        assertNull(queue.peek())
        queue.setVideoEnabled(true)
        queue.put(frame(35_000_000))
        assertNull(queue.peek())
        queue.put(frame(36_000_000), keyframe = true)
        assertEquals(36_000_000L, queue.peek()?.timeUs)
        queue.setVideoEnabled(true)
        assertEquals(36_000_000L, queue.peek()?.timeUs)
    }

    @Test fun audioPositionUsesUnsignedHeadCounterAcrossWraparound() {
        val clock = AudioClock(25_000, 48_000)
        assertEquals(25_000L, clock.positionUs(0))
        assertEquals(1_025_000L, clock.positionUs(48_000))
        val before = clock.positionUs(-48_000)
        val after = clock.positionUs(48_000)
        assertEquals(2_000_000L, after - before)
    }
}
