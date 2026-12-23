package org.simplelive.tv

import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import org.simplelive.danmaku.validPatterns
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

@RunWith(AndroidJUnit4::class)
class RequestSlotTest {
    private val inst = InstrumentationRegistry.getInstrumentation()

    /** 单独启动此用例可让 JNA 在全新进程中并发首次使用。测试不访问网络。 */
    @Test fun coldLibraryAndParallelRequestsFinish() {
        val jobs = List(4) { RequestSlot() }
        val done = CountDownLatch(jobs.size + 1)
        val failed = AtomicInteger()
        val error: (Throwable) -> Unit = { failed.incrementAndGet(); done.countDown() }
        val library = Library(":memory:", error)
        try {
            inst.runOnMainSync {
                library.run({ it.keywords() }) {
                    if (it.isNotEmpty()) failed.incrementAndGet()
                    done.countDown()
                }
                jobs.forEach { slot ->
                    slot.run({ validPatterns(listOf("测试")) }, error) {
                        if (!it) failed.incrementAndGet()
                        done.countDown()
                    }
                }
            }
            assertTrue("本地存储与并发请求未能完成原生初始化", done.await(12, TimeUnit.SECONDS))
            assertEquals(0, failed.get())
        } finally {
            inst.runOnMainSync {
                jobs.forEach { it.cancel() }
                library.close()
            }
        }
    }

    @Test fun delayedCompletionIsDiscardedAndReleasedExactlyOnce() {
        val slot = RequestSlot()
        val started = CountDownLatch(1)
        val late = CountDownLatch(1)
        val second = CountDownLatch(1)
        val discarded = CountDownLatch(1)
        val releases = AtomicInteger()
        val delivered = mutableListOf<Int>()
        inst.runOnMainSync {
            slot.run({
                started.countDown()
                check(late.await(10, TimeUnit.SECONDS))
                1
            }, { fail("取消的任务不应回调错误") }, {
                assertEquals(1, it)
                discarded.countDown()
            }, { releases.incrementAndGet() }) { delivered.add(it) }
        }
        try {
            assertTrue(started.await(5, TimeUnit.SECONDS))
            inst.runOnMainSync {
                slot.run({ 2 }, { fail("后发请求失败") }) {
                    delivered.add(it)
                    second.countDown()
                }
            }
            assertTrue(second.await(5, TimeUnit.SECONDS))
            inst.runOnMainSync {
                slot.cancel()
                slot.cancel()
            }
        } finally {
            late.countDown()
        }
        assertTrue(discarded.await(5, TimeUnit.SECONDS))
        inst.waitForIdleSync()
        assertEquals(1, releases.get())
        assertEquals(listOf(2), delivered)
    }
}
