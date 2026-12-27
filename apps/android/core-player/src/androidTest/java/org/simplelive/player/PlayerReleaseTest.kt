package org.simplelive.player

import android.content.Intent
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.os.Handler
import android.os.SystemClock
import androidx.annotation.OptIn
import androidx.media3.common.Format
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.exoplayer.mediacodec.MediaCodecAdapter
import androidx.media3.exoplayer.mediacodec.MediaCodecInfo
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader
import java.io.IOException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** 每轮必须完成渲染、清空会话、退出线程和设备释放，才开始下一轮。F06 单独执行。 */
@RunWith(AndroidJUnit4::class)
@OptIn(UnstableApi::class)
class PlayerReleaseTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val flvBackend = if (InstrumentationRegistry.getArguments().getString("rustFlv") == "true")
        Backend.RUST_FLV else Backend.MEDIA_CODEC
    private val lateCallbacks = AtomicInteger()
    private var releasedDecoders = 0
    private var releasedReaders = 0

    @Test fun retiringMedia3BlocksFallbackAfterPendingCodecFailure() {
        // 第一个候选仍在设备调用中时退出。模拟 Media3 随后使用排队前已经选好的另一候选。
        val mime = "video/avc"
        val format = Format.Builder().setSampleMimeType(mime).setWidth(640).setHeight(360).build()
        fun candidate(name: String) = MediaCodecAdapter.Configuration.createForVideoDecoding(
            MediaCodecInfo.newInstance(name, mime, mime, null, false, true, false, false, false),
            MediaFormat.createVideoFormat(mime, 640, 360), format, null, null,
        )
        val first = candidate("first")
        val fallback = candidate("fallback")
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val calls = AtomicInteger()
        val failure = IOException("模拟初始化失败")
        val delegate = MediaCodecAdapter.Factory {
            if (calls.incrementAndGet() == 1) {
                entered.countDown()
                check(release.await(5, TimeUnit.SECONDS))
            }
            throw failure
        }
        val old = Media3CodecFactory(delegate)
        val next = Media3CodecFactory(delegate)
        fun attempt(factory: Media3CodecFactory, config: MediaCodecAdapter.Configuration) = try {
            factory.createAdapter(config)
            error("模拟解码器意外创建成功")
        } catch (error: IOException) { error }
        val task = FutureTask {
            assertSame(failure, attempt(old, first))
            assertNotSame(failure, attempt(old, fallback))
        }
        val playback = Thread(task).apply { start() }
        try {
            assertTrue(entered.await(3, TimeUnit.SECONDS))
            old.retire()
            release.countDown()
            task.get(3, TimeUnit.SECONDS)
            assertEquals(1, calls.get())
            // 其他输出仍可尝试全部候选。
            assertSame(failure, attempt(next, first))
            assertSame(failure, attempt(next, fallback))
            assertEquals(3, calls.get())
        } finally {
            release.countDown()
            playback.awaitExit()
        }
    }

    @Test fun closingPlayerDoesNotOverlapTheNextChannel() {
        val intent = Intent(instrumentation.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = instrumentation.startActivitySync(intent) as PlayerTestActivity
        try {
            val data = activity.assets.open("demo.flv").use { it.readBytes() }
            instrumentation.waitForIdleSync()
            for (backend in Backend.entries) handoff(activity, data, backend)
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }

    /** 原流程在主线程 close 返回后就能进入下一页，旧控制线程此时可能尚未开始停机。 */
    private fun handoff(activity: PlayerTestActivity, data: ByteArray, backend: Backend) {
        val oldEvents = LinkedBlockingQueue<PlaybackState>()
        val events = LinkedBlockingQueue<PlaybackState>()
        val players = mutableListOf<LivePlayer>()
        val entered = CountDownLatch(1)
        val release = CountDownLatch(1)
        val overlap = AtomicInteger()
        val lateOutputWork = AtomicInteger()
        val original = LocalTicket(data)
        val discarded = LocalTicket(data)
        var accepted: LocalTicket? = null
        fun create(queue: LinkedBlockingQueue<PlaybackState>) = LivePlayer(activity) { queue.add(it) }.also {
            players += it
            it.attach(activity.video)
        }
        try {
            lateinit var old: LivePlayer
            instrumentation.runOnMainSync {
                old = create(oldEvents)
                old.backend(backend)
                old.audioOnly(false, keepOnSurfaceLoss = true)
                old.play(original)
            }
            assertEquals(backend, oldEvents.await(Phase.PLAYING).media.backend)
            val probe = capture(old, backend != Backend.MEDIA3, backend)
            val worker = old.member("thread") as Thread
            val chosen = LocalTicket(data) {
                if (worker.isAlive || (backend == Backend.MEDIA3 && probe.worker.isAlive)) overlap.incrementAndGet()
            }
            accepted = chosen
            val oldControl = old.member("control") as Handler
            check(oldControl.post {
                entered.countDown()
                release.await(10, TimeUnit.SECONDS)
            })
            assertTrue(entered.await(3, TimeUnit.SECONDS))
            // 模拟已就绪、仍能访问解码器的旧输出任务。若 close 排在队尾，它会先运行。
            check(oldControl.post {
                if (old.member("output") != null) lateOutputWork.incrementAndGet()
            })
            lateinit var cancelled: LivePlayer
            lateinit var next: LivePlayer
            instrumentation.runOnMainSync {
                old.play(discarded)
                old.close()
                cancelled = create(LinkedBlockingQueue())
                cancelled.play(discarded)
            }
            assertWaiting(cancelled)
            instrumentation.runOnMainSync {
                cancelled.close()
                next = create(events)
                next.play(discarded)
            }
            assertWaiting(next)
            instrumentation.runOnMainSync { next.play(chosen) }
            assertWaiting(next)
            instrumentation.runOnMainSync { next.pause() }
            assertEquals(0, events.await(Phase.PAUSED, 2).attempt)
            instrumentation.runOnMainSync { next.resume() }
            assertWaiting(next)
            assertEquals(0, discarded.created.get())
            assertEquals(0, chosen.created.get())
            release.countDown()
            val result = events.await(Phase.PLAYING, 2)
            assertEquals(1, result.attempt)
            assertEquals(PlaybackRecovery(), result.recovery)
            activity.confirmSurfaceFrame()
            assertEquals(0, overlap.get())
            assertEquals(0, discarded.created.get())
            assertEquals(1, chosen.created.get())
            worker.awaitExit()
            probe.worker.awaitExit()
            assertEquals("退出后仍执行了旧输出任务", 0, lateOutputWork.get())
            assertEquals(1, original.created.get())
            assertEquals(1, original.released.get())
            assertEquals(0, original.ticketCloses.get())
            assertEquals(0, discarded.ticketCloses.get())
            for (field in listOf("input", "output", "pipe", "releaseWait", "networkCallback", "surface")) {
                assertNull(field, old.member(field))
            }
            assertNull(checkNotNull(old.member("focus")).member("active"))
            assertTrue(probe.verifyReleased() >= 2)
        } finally {
            release.countDown()
            instrumentation.runOnMainSync { players.forEach { it.close() } }
            players.forEach { (it.member("thread") as Thread).awaitExit() }
            original.close()
            discarded.close()
            accepted?.close()
        }
    }

    private fun assertWaiting(live: LivePlayer) {
        val task = FutureTask {
            assertNull("旧输出还未退出时启动了新输出", live.member("output"))
            assertNull(checkNotNull(live.member("focus")).member("active"))
            assertNotNull(live.member("releaseWait"))
            assertEquals(0, (live.member("plan") as PlaybackPlan).attempt)
        }
        check((live.member("control") as Handler).post(task))
        task.get(2, TimeUnit.SECONDS)
    }

    @Test fun stalledOutputBlocksAttemptZeroUntilExplicitRetry() {
        val intent = Intent(instrumentation.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = instrumentation.startActivitySync(intent) as PlayerTestActivity
        val events = LinkedBlockingQueue<PlaybackState>()
        val ticket = LocalTicket(activity.assets.open("demo.flv").use { it.readBytes() })
        val release = CountDownLatch(1)
        val worker = Thread({ release.await(60, TimeUnit.SECONDS) }, "RetiringPlayback")
        lateinit var live: LivePlayer
        instrumentation.waitForIdleSync()
        instrumentation.runOnMainSync {
            live = LivePlayer(activity) { events.add(it) }
            live.attach(activity.video)
            live.diagnostics(true)
        }
        fun beforeStart(phase: Phase, session: Long) {
            val state = events.await(phase, session)
            if (phase == Phase.FAILED) {
                assertEquals(Fault.OUTPUT_BUSY.message, state.message)
                assertTrue(state.diagnostics.contains("退出等待 "))
                assertTrue(state.diagnostics.contains(" 播放 1 位置 "))
                assertFalse(state.diagnostics.contains(worker.name))
            } else {
                assertFalse(state.diagnostics.contains("退出等待 "))
            }
            assertEquals(0, state.attempt)
            assertNull(state.media.backend)
            assertEquals(0L, state.receivedBytes)
            assertEquals(PlaybackRecovery(), state.recovery)
            val checkResources = FutureTask {
                for (field in listOf("output", "pipe", "releaseWait")) assertNull(field, live.member(field))
                assertNull(checkNotNull(live.member("focus")).member("active"))
            }
            check((live.member("control") as Handler).post(checkResources))
            checkResources.get(3, TimeUnit.SECONDS)
            assertEquals(0, ticket.created.get())
        }
        try {
            // 模拟前页控制线程已退出，内部播放线程仍卡在设备调用。保留原退出时间，无需真卡驱动。
            worker.start()
            OutputReleases().apply {
                track(worker, SystemClock.uptimeMillis() - 3_001L)
                publishRemaining()
            }
            instrumentation.runOnMainSync { live.demo() }
            beforeStart(Phase.FAILED, 1)
            instrumentation.runOnMainSync { live.stop() }
            beforeStart(Phase.IDLE, 1)

            instrumentation.runOnMainSync { live.play(ticket) }
            beforeStart(Phase.FAILED, 2)
            instrumentation.runOnMainSync { live.retry() }
            beforeStart(Phase.FAILED, 2)
            instrumentation.runOnMainSync { live.pause() }
            beforeStart(Phase.PAUSED, 2)
            assertTrue(worker.isAlive)
            release.countDown()
            worker.awaitExit()
            // 退出门闩放行及前后台切换均不能覆盖手动暂停。
            instrumentation.runOnMainSync { live.background() }
            beforeStart(Phase.PAUSED, 2)
            instrumentation.runOnMainSync { live.foreground() }
            beforeStart(Phase.PAUSED, 2)
            instrumentation.runOnMainSync { live.retry() }
            val first = events.await(Phase.PLAYING, 2)
            assertEquals(1, first.attempt)
            assertEquals(Backend.MEDIA3, first.media.backend)
            assertEquals(PlaybackRecovery(), first.recovery)
            assertFalse(first.diagnostics.contains("退出等待 "))
            activity.confirmSurfaceFrame()
            assertEquals(1, ticket.created.get())
        } finally {
            release.countDown()
            instrumentation.runOnMainSync { live.close(); activity.finish() }
            worker.awaitExit()
            (live.member("thread") as Thread).awaitExit()
            ticket.close()
        }
    }

    @Test fun closeWhileRenderingReleasesMedia3BeforeReusingSurface() {
        val intent = Intent(instrumentation.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = instrumentation.startActivitySync(intent) as PlayerTestActivity
        try {
            instrumentation.waitForIdleSync()
            // 和播放页直接退出的路径一致，不提前 stop 或等待 IDLE。
            for (file in listOf("demo.flv", "demo.m3u8", "demo.flv")) {
                cycle(activity, null, directClose = file)
            }
            assertTrue(releasedDecoders >= 6)
            assertEquals(0, lateCallbacks.get())
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }

    @Test fun releaseOneHundredSessions() {
        assumeTrue("使用 f06=true 运行长测", InstrumentationRegistry.getArguments().getString("f06") == "true")
        val intent = Intent(instrumentation.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = instrumentation.startActivitySync(intent) as PlayerTestActivity
        try {
            val flv = activity.assets.open("demo.flv").use { it.readBytes() }
            instrumentation.waitForIdleSync()
            for (cycle in 1..100) {
                val ticket = if (cycle % 2 == 1) LocalTicket(flv) else null
                cycle(activity, ticket)
                assertEquals("第 ${cycle} 次关闭后仍有页面回调", 0, lateCallbacks.get())
                if (cycle % 10 == 0) {
                    println("F06 完成 $cycle 次，释放解码器 $releasedDecoders 个、FLV 读取句柄 $releasedReaders 个")
                }
            }
            assertTrue(releasedDecoders >= 200)
            assertTrue(releasedReaders >= 50)
        } finally {
            instrumentation.runOnMainSync { activity.finish() }
        }
    }

    private fun cycle(activity: PlayerTestActivity, ticket: LocalTicket?, directClose: String? = null) {
        val events = LinkedBlockingQueue<PlaybackState>()
        lateinit var live: LivePlayer
        var closed = false
        instrumentation.runOnMainSync {
            live = LivePlayer(activity) {
                if (closed) lateCallbacks.incrementAndGet() else events.add(it)
            }
            live.attach(activity.video)
            live.diagnostics(true)
            if (ticket == null) {
                live.demo(directClose ?: "demo.m3u8")
            } else {
                live.backend(flvBackend)
                live.play(ticket)
            }
        }
        val probe: Probe
        try {
            val first = events.await(Phase.PLAYING)
            assertEquals(if (ticket == null) Backend.MEDIA3 else flvBackend, first.media.backend)
            val expected = when {
                ticket != null -> "flv"
                directClose == "demo.flv" -> "FLV"
                else -> "HLS"
            }
            assertEquals(expected, first.media.container)
            probe = capture(live, ticket != null)
            activity.confirmSurfaceFrame()
            if (directClose == null) {
                instrumentation.runOnMainSync { live.stop() }
                val stopped = events.await(Phase.IDLE)
                assertEquals("首帧后不应重试", first.attempt, stopped.attempt)
            }
        } finally {
            instrumentation.runOnMainSync {
                closed = true
                live.close()
                live.close()
            }
            ticket?.close()
        }

        // 关闭是异步的，在仪器线程等待，退出控制线程后再读取最终字段。
        (live.member("thread") as Thread).awaitExit()
        probe.worker.awaitExit()
        for (name in listOf("input", "output", "pipe", "view", "binding", "surface", "networkCallback")) {
            assertNull("残留 $name", live.member(name))
        }
        assertNull(checkNotNull(live.member("focus")).member("active"))
        releasedDecoders += probe.verifyReleased()
        if (ticket != null) {
            val created = ticket.created.get()
            assertTrue(created > 0)
            assertEquals(created, ticket.cancelled.get())
            assertEquals(created, ticket.released.get())
            releasedReaders += created
        }
        instrumentation.waitForIdleSync()
    }

    private fun LinkedBlockingQueue<PlaybackState>.await(phase: Phase, session: Long = 1L): PlaybackState {
        val deadline = SystemClock.elapsedRealtime() + 20_000
        while (SystemClock.elapsedRealtime() < deadline) {
            val state = poll(500, TimeUnit.MILLISECONDS) ?: continue
            if (state.phase == phase && state.session == session) return state
            check(state.phase !in listOf(Phase.FAILED, Phase.RECOVERING, Phase.PAUSED)) { state }
        }
        error("未进入 $phase")
    }

    private fun Thread.awaitExit() {
        join(5_000)
        assertFalse("$name 未退出", isAlive)
    }

    // 仅在未混淆的测试构建中读取本模块持有的资源，避免生产构建引入全局计数器。
    private fun Any.member(name: String): Any? =
        javaClass.getDeclaredField(name).apply { isAccessible = true }.get(this)

    private class Probe(val worker: Thread, val verifyReleased: () -> Int)

    private fun capture(player: LivePlayer, custom: Boolean, backend: Backend = flvBackend): Probe {
        val control = player.member("control") as Handler
        val deadline = SystemClock.elapsedRealtime() + 5_000
        do {
            // 只在播放器自己的控制线程读取活动输出，遵守 ExoPlayer 的线程约束。
            val task = FutureTask {
                val output = checkNotNull(player.member("output"))
                assertNotNull(checkNotNull(player.member("focus")).member("active"))
                if (custom) codecProbe(output, backend) else media3Probe(output)
            }
            check(control.post(task))
            task.get(3, TimeUnit.SECONDS)?.let { return it }
            SystemClock.sleep(30)
        } while (SystemClock.elapsedRealtime() < deadline)
        error("音视频解码器未正常输出")
    }

    private fun media3Probe(output: Any): Probe? {
        val player = output.member("player") as ExoPlayer
        val factory = checkNotNull(output.member("renderers")).member("codecs") as Media3CodecFactory
        assertEquals(false, factory.member("retiring"))
        val video = player.videoDecoderCounters ?: return null
        val audio = player.audioDecoderCounters ?: return null
        val counters = listOf(video, audio)
        for (counter in counters) {
            counter.ensureUpdated()
            if (counter.decoderInitCount <= 0 || counter.renderedOutputBufferCount <= 0) return null
        }
        return Probe(player.playbackLooper.thread) {
            assertEquals(true, factory.member("retiring"))
            counters.sumOf {
                it.ensureUpdated()
                assertEquals(it.decoderInitCount, it.decoderReleaseCount)
                it.decoderReleaseCount
            }
        }
    }

    private fun codecProbe(output: Any, backend: Backend): Probe? {
        val track = (output.member("pcmTrack") as PcmTrack<*>).current as? AudioTrack ?: return null
        if (track.playState != AudioTrack.PLAYSTATE_PLAYING || track.playbackHeadPosition == 0) return null
        val decoders = listOf("audio", "video").map { checkNotNull(output.member(it)) }
        if (decoders.any { it.member("codec") !is MediaCodec }) return null
        val rust = checkNotNull(output.member("input")).member("rust")
        assertEquals(backend == Backend.RUST_FLV, rust != null)
        return Probe(output.member("reader") as Thread) {
            if (rust != null) assertNull("残留解封装句柄", rust.member("active"))
            assertEquals(AudioTrack.STATE_UNINITIALIZED, track.state)
            // 释放前先清空句柄以忽略迟到回调。此处只检查应用引用，另行等待控制线程退出。
            decoders.forEach { assertNull(it.member("codec")) }
            decoders.size
        }
    }

    /** 使用与真实播放相同的匿名 DataSource，替换掉联网读取的部分。 */
    private class LocalTicket(private val data: ByteArray, private val opening: () -> Unit = {}) : PlaybackTicket(NoHandle) {
        val created = AtomicInteger()
        val cancelled = AtomicInteger()
        val released = AtomicInteger()
        val ticketCloses = AtomicInteger()

        override fun close() {
            super.close()
            ticketCloses.incrementAndGet()
        }

        override fun reader(index: Int): StreamReader {
            opening()
            created.incrementAndGet()
            return object : StreamReader(NoHandle) {
                override fun failureDetail(): String? = null
                private var offset = 0
                @Volatile private var stopped = false

                override fun open() = "flv"
                override fun read(maxBytes: Int): ByteArray {
                    if (stopped) throw LiveException.Cancelled()
                    val end = minOf(offset + maxBytes, data.size)
                    return data.copyOfRange(offset, end).also { offset = end }
                }
                override fun cancel() {
                    stopped = true
                    cancelled.incrementAndGet()
                }
                override fun close() {
                    super.close()
                    released.incrementAndGet()
                }
            }
        }
    }
}
