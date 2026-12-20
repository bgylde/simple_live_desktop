package org.simplelive.tv

import java.io.ByteArrayInputStream
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit.SECONDS
import java.util.concurrent.atomic.AtomicInteger
import org.junit.Assert.*
import org.junit.Test
import org.simplelive.android.JsonDocument

class JsonDocumentTest {
    @Test fun allowsExactlyEightMiBAndProbesOnlyOneExtraByte() {
        val limit = 8 * 1024 * 1024
        val exact = JsonDocument {}.read { ByteArray(limit).apply { this[lastIndex] = 1 }.inputStream() }
        assertEquals(limit, exact.size)
        assertEquals(1, exact.last().toInt())
        val longer = ByteArrayInputStream(ByteArray(limit + 2))
        assertThrows(JsonDocument.TooLarge::class.java) { JsonDocument {}.read { longer } }
        assertEquals(1, longer.available())
    }

    @Test fun acceptsFragmentedUtf8AndClosesOnNoProgress() {
        val data = """["合成词"]""".toByteArray()
        var closed = 0
        fun source(step: Int) = object : ByteArrayInputStream(data) {
            override fun read(bytes: ByteArray, offset: Int, length: Int) =
                super.read(bytes, offset, minOf(length, step))
            override fun close() { closed++ }
        }
        assertArrayEquals(data, JsonDocument {}.read { source(1) })
        assertThrows(IOException::class.java) { JsonDocument {}.read { source(0) } }
        assertEquals(2, closed)
    }

    @Test fun cancellationDuringOpenClosesLateStreamWithoutReadingIt() {
        val opening = CountDownLatch(1)
        val cancelled = CountDownLatch(1)
        val closed = AtomicInteger()
        val document = JsonDocument { cancelled.countDown() }
        val late = object : ByteArrayInputStream(byteArrayOf(1, 2)) {
            override fun close() { closed.incrementAndGet() }
        }
        val result = FutureTask {
            runCatching {
                document.read {
                    opening.countDown()
                    check(cancelled.await(5, SECONDS))
                    late
                }
            }.exceptionOrNull()
        }
        Thread(result).start()
        assertTrue(opening.await(5, SECONDS))
        document.cancel()
        document.cancel()
        assertTrue(result.get(5, SECONDS) is IOException)
        assertEquals(1, closed.get())
        assertEquals(2, late.available())
        assertThrows(IOException::class.java) { document.read { error("已取消的任务不应打开文件") } }
    }
}
