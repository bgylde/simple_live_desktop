package org.simplelive.android

import java.io.ByteArrayOutputStream
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference

/** 一次 SAF 文档读取。文件提供器可能阻塞在打开、读取或关闭，均不能占用主线程或数据库线程。 */
internal class JsonDocument(private val cancelOpen: () -> Unit) {
    class TooLarge : IOException()

    private val cancelled = AtomicBoolean()
    private val active = AtomicReference<InputStream?>()

    fun checkActive() {
        if (cancelled.get()) throw IOException()
    }

    fun read(maxBytes: Int = MAX_BYTES, open: () -> InputStream): ByteArray {
        require(maxBytes in 1..MAX_BYTES)
        checkActive()
        val stream = open()
        active.set(stream)
        try {
            val data = ByteArrayOutputStream()
            val buffer = ByteArray(8192)
            while (true) {
                checkActive()
                // 达到上限后只读一个字节，区分恰好等于上限和超限。
                val limit = minOf(buffer.size, maxBytes - data.size() + 1)
                val count = stream.read(buffer, 0, limit)
                checkActive()
                if (count == -1) return data.toByteArray()
                if (count !in 1..limit) throw IOException()
                if (data.size() + count > maxBytes) throw TooLarge()
                data.write(buffer, 0, count)
            }
        } finally {
            if (active.compareAndSet(stream, null)) stream.close()
        }
    }

    fun cancel() {
        if (!cancelled.compareAndSet(false, true)) return
        // 打开与取消并发时，若还没交出流，由读取线程在 finally 中关闭迟到的流。
        val stream = active.getAndSet(null)
        closer.execute {
            runCatching { if (stream == null) cancelOpen() else stream.close() }
        }
    }

    companion object {
        const val MAX_BYTES = 8 * 1024 * 1024
        private val closer = Executors.newFixedThreadPool(2) { task ->
            Thread(task, "SimpleLive-Document-Close").apply { isDaemon = true }
        }
    }
}
