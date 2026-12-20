package org.simplelive.player

import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.PixelCopy
import android.view.SurfaceView
import androidx.annotation.OptIn
import androidx.media3.common.C
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader
import java.io.ByteArrayInputStream
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger

class PlayerTestActivity : Activity() {
    lateinit var video: SurfaceView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        replaceView()
    }

    fun replaceView() {
        video = SurfaceView(this)
        setContentView(video)
    }

    /** 从仪器测试线程调用，只检查缩小后的颜色分布，不保存画面。 */
    fun confirmSurfaceFrame() {
        val copy = Bitmap.createBitmap(32, 18, Bitmap.Config.ARGB_8888)
        try {
            if (Build.VERSION.SDK_INT >= 24) {
                val result = LinkedBlockingQueue<Int>()
                InstrumentationRegistry.getInstrumentation().runOnMainSync {
                    PixelCopy.request(video, copy, { result.add(it) }, Handler(Looper.getMainLooper()))
                }
                assertEquals(PixelCopy.SUCCESS, result.poll(2, TimeUnit.SECONDS))
            } else {
                copyTestVideo(copy)
            }
            val pixels = IntArray(copy.width * copy.height)
            copy.getPixels(pixels, 0, copy.width, 0, 0, copy.width, copy.height)
            assertTrue("Surface 未显示测试图", pixels.distinct().size > 12)
        } finally {
            copy.recycle()
        }
    }

    // Android 6 没有 PixelCopy。本测试窗口只有全屏合成样本，按视频区域取样并立即回收。
    private fun copyTestVideo(copy: Bitmap) {
        val inst = InstrumentationRegistry.getInstrumentation()
        val bounds = Rect()
        inst.runOnMainSync {
            if (hasWindowFocus() && video.isShown && video.holder.surface.isValid) {
                val origin = IntArray(2)
                video.getLocationOnScreen(origin)
                bounds.set(origin[0], origin[1], origin[0] + video.width, origin[1] + video.height)
            }
        }
        check(!bounds.isEmpty) { "测试视频窗口未在前台" }
        val frame = checkNotNull(inst.uiAutomation.takeScreenshot()) { "系统未提供合成画面" }
        try {
            check(Rect(0, 0, frame.width, frame.height).contains(bounds))
            Canvas(copy).drawBitmap(frame, bounds, Rect(0, 0, copy.width, copy.height), null)
        } finally {
            frame.recycle()
        }
    }
}

@RunWith(AndroidJUnit4::class)
class PlayerDeviceTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private lateinit var activity: PlayerTestActivity
    private lateinit var player: LivePlayer
    private val events = LinkedBlockingQueue<PlaybackState>()
    private val observed = mutableListOf<PlaybackState>()

    private fun ui(action: () -> Unit) = instrumentation.runOnMainSync(action)

    @Before fun launch() {
        val intent = Intent(instrumentation.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity = instrumentation.startActivitySync(intent) as PlayerTestActivity
        ui {
            player = LivePlayer(activity) { events.add(it) }
            player.attach(activity.video)
            player.diagnostics(true)
        }
    }

    @After fun finish() = ui {
        if (::player.isInitialized) player.close()
        if (::activity.isInitialized) activity.finish()
    }

    private fun await(phase: Phase, check: (PlaybackState) -> Boolean = { true }): PlaybackState {
        val deadline = SystemClock.elapsedRealtime() + 18_000
        var last: PlaybackState? = null
        while (SystemClock.elapsedRealtime() < deadline) {
            val state = events.poll(500, TimeUnit.MILLISECONDS) ?: continue
            observed.add(state)
            last = state
            if (state.phase == phase && check(state)) return state
            assertNotEquals(state.toString(), Phase.FAILED, state.phase)
        }
        error("未到达 $phase，最后状态 $last")
    }

    private fun checkBackend(backend: Backend) {
        ui {
            player.backend(backend)
            player.demo()
        }
        val first = await(Phase.PLAYING) { it.videoAspect > 0 }
        assertEquals(backend, first.media.backend)
        // TV 系统可能在 Activity 入场时先销毁再创建 Surface。允许重建，但不允许
        // 因媒体失败退避或静默换后端。每次增加尝试编号必须先收到挂起事件。
        assertEquals(1L, first.session)
        assertFalse(observed.toString(), observed.any { it.phase == Phase.RECOVERING })
        val suspended = observed.filter { it.phase == Phase.SUSPENDED }.map { it.attempt }
        assertTrue(observed.toString(), (1 until first.attempt).all { it in suspended })
        val stable = await(Phase.PLAYING) { it.frames.submittedFrames >= 3 }
        assertEquals(first.attempt, stable.attempt)
        assertEquals(16f / 9f, stable.videoAspect, 0.02f)
        val times = stable.frames
        assertNotNull(times.firstSubmittedMs)
        val callback = checkNotNull(times.firstCallbackMs)
        times.firstRenderedMs?.let { assertTrue(it in 0..callback) }
        assertTrue(checkNotNull(times.lastIntervalUs) > 0L)
        if (backend == Backend.MEDIA3) assertFalse(times.intervalFromRender)
        println(stable.diagnostics)
        activity.confirmSurfaceFrame()

        ui { player.pause() }
        await(Phase.PAUSED)
        ui {
            player.background()
            player.foreground()
        }
        await(Phase.PAUSED)
        ui { player.resume() }
        val resumed = await(Phase.PLAYING) { it.attempt > first.attempt }
        assertEquals(first.session, resumed.session)
        ui {
            val old = activity.video
            activity.replaceView()
            player.attach(activity.video)
            player.detach(old)
        }
        val restored = await(Phase.PLAYING) { it.attempt > resumed.attempt }
        assertEquals(first.session, restored.session)
        activity.confirmSurfaceFrame()
        ui {
            player.stop()
            player.stop()
        }
        await(Phase.IDLE)
        ui {
            player.close()
            player.close()
            player.resume()
        }
        assertNull(events.poll(350, TimeUnit.MILLISECONDS))
    }

    @Test fun media3FlvLifecycle() = checkBackend(Backend.MEDIA3)
    @Test fun mediaCodecFlvLifecycle() = checkBackend(Backend.MEDIA_CODEC)
    @Test fun rustFlvLifecycle() = checkBackend(Backend.RUST_FLV)

    @Test fun reconfiguringFlvBufferRestartsOnceAndRespectsPause() {
        ui {
            player.backend(Backend.RUST_FLV, BufferProfile.LOW_LATENCY)
            player.demo()
        }
        val first = await(Phase.PLAYING)
        ui {
            player.backend(Backend.RUST_FLV, BufferProfile.STABLE)
            player.backend(Backend.RUST_FLV, BufferProfile.STABLE)
        }
        val stable = await(Phase.PLAYING) { it.attempt > first.attempt }
        assertEquals(first.attempt + 1, stable.attempt)
        assertEquals(Backend.RUST_FLV, stable.media.backend)
        activity.confirmSurfaceFrame()
        ui {
            player.pause()
            player.backend(Backend.RUST_FLV, BufferProfile.BALANCED)
        }
        assertEquals(stable.attempt, await(Phase.PAUSED).attempt)
        ui { player.resume() }
        val resumed = await(Phase.PLAYING) { it.attempt > stable.attempt }
        assertEquals(first.session, resumed.session)
        assertEquals(stable.attempt + 1, resumed.attempt)
        assertFalse(observed.any { it.phase == Phase.RECOVERING })
    }

    private fun hlsPlayback(session: Long, after: Int = 0): PlaybackState {
        val state = await(Phase.PLAYING) {
            it.session == session && it.attempt > after && it.media.packetFps != null && it.frames.firstCallbackMs != null
        }
        assertEquals(Backend.MEDIA3, state.media.backend)
        assertEquals("HLS", state.media.container)
        assertTrue(checkNotNull(state.media.firstKeyframeMs) in 0L..checkNotNull(state.frames.firstCallbackMs))
        assertEquals(25.0, checkNotNull(state.media.packetFps).toDouble(), 0.1)
        return state
    }

    @Test fun rustFlvDelegatesHlsDirectly() {
        ui {
            player.backend(Backend.RUST_FLV)
            player.demo("demo.m3u8")
        }
        hlsPlayback(1L)
        assertFalse(observed.any { it.phase == Phase.RECOVERING })
        activity.confirmSurfaceFrame()
    }

    @Test fun switchToHlsWhilePreparingAndReturnFromSleep() {
        ui {
            player.demo()
            player.demo()
            player.demo("demo.m3u8")
        }
        val hls = hlsPlayback(3L)
        assertTrue(hls.diagnostics.contains("HLS"))
        ui { player.background() }
        await(Phase.SUSPENDED)
        ui { player.foreground() }
        val restored = hlsPlayback(hls.session, after = hls.attempt)
        assertEquals(hls.attempt + 1, restored.attempt)
        activity.confirmSurfaceFrame()
    }

    // UniFFI 的 NoHandle 构造器仅用于仪器测试。离线模拟请求，不接触真实站点。
    private class StubTicket(val create: (Int) -> StreamReader) : PlaybackTicket(NoHandle) {
        val indices = CopyOnWriteArrayList<Int>()
        override fun reader(index: Int): StreamReader {
            indices.add(index)
            return create(index)
        }
    }

    private open class StubReader : StreamReader(NoHandle) {
        override fun failureDetail(): String? = null
        override fun open() = "flv"
        override fun read(maxBytes: Int): ByteArray = throw LiveException.Network()
        override fun cancel() {}
    }

    /** 首次输入故障，下一次提供健康的同线路响应，验证没有由解封装器自行重连。 */
    private fun fallbackFrom(faulty: () -> InputStream) {
        val opened = AtomicInteger()
        val released = AtomicInteger()
        StubTicket {
            val stream = if (opened.incrementAndGet() == 1) faulty() else activity.assets.open("demo.flv")
            object : StubReader() {
                override fun read(maxBytes: Int): ByteArray {
                    val bytes = ByteArray(maxBytes)
                    val n = stream.read(bytes)
                    return if (n == bytes.size) bytes else bytes.copyOf(n.coerceAtLeast(0))
                }
                override fun close() {
                    stream.close()
                    released.incrementAndGet()
                    super.close()
                }
            }
        }.use { ticket ->
            ui {
                player.backend(Backend.RUST_FLV)
                player.play(ticket)
            }
            val retry = await(Phase.RECOVERING)
            assertEquals(Backend.RUST_FLV, retry.media.backend)
            assertEquals(1, retry.attempt)
            val failure = checkNotNull(retry.recovery.lastFailure)
            assertEquals(FailureStage.DEMUX, failure.stage)
            assertEquals(Backend.RUST_FLV, failure.backend)
            assertEquals(1, failure.attempt)
            assertEquals(0, failure.sourceIndex)
            assertEquals(1, retry.recovery.automaticRetries)
            assertEquals(0, retry.recovery.sourceFallbacks)
            assertEquals("尝试兼容线路", retry.message)
            val result = await(Phase.PLAYING) { it.session == retry.session && it.attempt > retry.attempt }
            assertEquals(2, result.attempt)
            assertEquals(Backend.MEDIA3, result.media.backend)
            assertEquals(retry.recovery, result.recovery)
            activity.confirmSurfaceFrame()
            ui { player.stop() }
            await(Phase.IDLE) { it.session == retry.session }
            val deadline = SystemClock.elapsedRealtime() + 3_000
            while (released.get() < 2 && SystemClock.elapsedRealtime() < deadline) SystemClock.sleep(20)
            assertEquals(listOf(0, 0), ticket.indices.toList())
            assertEquals(opened.get(), released.get())
        }
    }

    @Test fun rustFlvRejectsPartialTagAndRecoversOnce() {
        // 文件头与 PreviousTagSize0 后只有 1 字节标签头，必须由 finish 识别截断。
        fallbackFrom { ByteArrayInputStream(prefix("demo.flv", 14)) }
    }

    private fun prefix(asset: String, length: Int) = ByteArray(length).also { bytes ->
        activity.assets.open(asset).use { java.io.DataInputStream(it).readFully(bytes) }
    }

    @Test fun unsupportedVideoCanLowerOnceAcrossPauseAndSurfaceLossWithoutReopeningOldTicket() {
        val bytes = prefix("demo.flv", 16_384)
        var tag = 13
        while (bytes[tag].toInt() != 9) tag += tagSize(bytes, tag)
        bytes[tag + 11] = 0x1d // FLV 关键帧，未知视频 CodecID。标签长度、文件头与时间戳均有效。
        val old = PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv")
        old.openAsset = { ByteArrayInputStream(bytes) }
        val lower = PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv")
        val late = StubTicket { error("迟到的降档结果打开了输入") }
        try {
            ui {
                player.backend(Backend.RUST_FLV)
                player.play(old)
            }
            val retry = await(Phase.RECOVERING)
            assertEquals(Backend.RUST_FLV, retry.media.backend)
            assertFalse(retry.canLowerQuality)
            val failed = await(Phase.FAILED)
            assertTrue(failed.toString(), failed.canLowerQuality)
            val after = checkNotNull(failed.recovery.lastFailure)
            assertEquals(PlaybackFailure(failed.session, 2, 0, Backend.MEDIA3, FailureReason.UNSUPPORTED,
                FailureStage.DEMUX), after)
            assertEquals(2, old.opened.get())

            ui { player.pause() }
            assertFalse(await(Phase.PAUSED).canLowerQuality)
            ui {
                player.background()
                player.detach(activity.video)
                player.play(lower, lowerAfter = after)
                player.play(late, lowerAfter = after)
            }
            val saved = failed.recovery.copy(automaticRetries = 2, qualityFallbacks = 1)
            val paused = await(Phase.PAUSED) { it.recovery.qualityFallbacks == 1 }
            assertEquals(saved, paused.recovery)
            assertEquals(failed.attempt, paused.attempt)
            assertFalse(paused.canLowerQuality)
            ui { player.resume() }
            await(Phase.SUSPENDED)
            ui { player.foreground() }
            await(Phase.SUSPENDED)
            assertEquals(0, lower.opened.get())
            ui { player.attach(activity.video) }
            val restored = await(Phase.PLAYING)
            assertEquals(failed.session, restored.session)
            assertEquals(3, restored.attempt)
            assertEquals(0, restored.sourceIndex)
            assertEquals(Backend.MEDIA3, restored.media.backend)
            assertEquals(saved, restored.recovery)
            assertFalse(restored.canLowerQuality)
            activity.confirmSurfaceFrame()
            ui {
                player.stop()
                // 不可让旧响应递增 revision 并吞掉刚下发的 stop 回调。
                player.play(late, lowerAfter = after)
            }
            assertEquals(PlaybackRecovery(), await(Phase.IDLE) { it.session == failed.session }.recovery)
            assertEquals(2, old.opened.get())
            assertEquals(1, lower.opened.get())
            assertTrue(late.indices.isEmpty())
        } finally {
            old.close()
            lower.close()
            late.close()
        }
    }

    @Test fun rustFlvMatrixRecoversFromTimestampTruncationAndConfigurationChange() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("matrixProfile") != null)
        fallbackFrom { activity.assets.open("timestamp-jump.flv") }
        fallbackFrom { activity.assets.open("truncated.flv") }
        // 保留 360p 的文件头与视频参数，在第一个视频样本前插入另一档的序列头。
        val start = prefix("demo.flv", 16_384)
        var cursor = 13
        while (start[cursor].toInt() != 9) cursor += tagSize(start, cursor)
        cursor += tagSize(start, cursor)
        val next = prefix("avc.flv", 16_384)
        var second = 13
        while (next[second].toInt() != 9) second += tagSize(next, second)
        val replacement = next.copyOfRange(second, second + tagSize(next, second))
        fallbackFrom { ByteArrayInputStream(start.copyOf(cursor) + replacement) }
    }

    private fun tagSize(bytes: ByteArray, i: Int): Int {
        fun u(k: Int) = bytes[i + k].toInt() and 255
        return 11 + (u(1) shl 16) + (u(2) shl 8) + u(3) + 4
    }

    @Test fun mediaCodecFindsUndeclaredAac() = checkUndeclaredAac(Backend.MEDIA_CODEC)
    @Test fun rustFlvFindsUndeclaredAac() = checkUndeclaredAac(Backend.RUST_FLV)

    private fun checkUndeclaredAac(backend: Backend) {
        val bytes = activity.assets.open("demo.flv").use { it.readBytes() }
        assertEquals(5, bytes[4].toInt())
        bytes[4] = 1
        PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv").use { ticket ->
            ticket.openAsset = { ByteArrayInputStream(bytes) }
            ui {
                player.backend(backend)
                player.play(ticket)
            }
            val video = await(Phase.PLAYING) { it.media.hasAudio == true && it.frames.submittedFrames >= 3 }
            assertEquals(backend, video.media.backend)
            assertNotNull(video.media.audioDecoder)
            assertNull(video.recovery.lastFailure)
            ui { player.audioOnly(true) }
            val audio = await(Phase.PLAYING) { it.audioOnly }
            assertEquals(video.attempt, audio.attempt)
            ui { player.pause() }
            await(Phase.PAUSED)
            ui { player.resume() }
            val resumed = await(Phase.PLAYING) { it.audioOnly && it.attempt > video.attempt }
            assertEquals(backend, resumed.media.backend)
            assertEquals(true, resumed.media.hasAudio)
            assertNull(resumed.recovery.lastFailure)
            ui { player.stop() }
            await(Phase.IDLE)
        }
    }

    @Test fun rustFlvMatrixStopsListeningOnSilentStream() {
        assumeTrue(InstrumentationRegistry.getArguments().getString("matrixProfile") != null)
        PlayerMatrixTest.AssetTicket(activity.assets, listOf("no-audio.flv"), "flv").use { ticket ->
            ui {
                player.backend(Backend.RUST_FLV)
                player.play(ticket)
            }
            val video = await(Phase.PLAYING)
            assertEquals(Backend.RUST_FLV, video.media.backend)
            assertEquals(false, video.media.hasAudio)
            ui { player.audioOnly(true) }
            val failed = await(Phase.FAILED)
            assertEquals(Fault.NO_AUDIO.message, failed.message)
            assertEquals(video.attempt, failed.attempt)
            assertEquals(1, ticket.opened.get())
        }
    }

    /** 只移除两秒后的 FLV 视频 tag，保留完整音频及每个 tag 的 PreviousTagSize。 */
    private fun freezeVideo(data: ByteArray): ByteArray {
        fun unsigned(offset: Int) = data[offset].toInt() and 255
        fun uint24(offset: Int) = (unsigned(offset) shl 16) or (unsigned(offset + 1) shl 8) or unsigned(offset + 2)
        check(data.decodeToString(0, 3) == "FLV" && uint24(6) == 9)
        val output = ByteArrayOutputStream()
        var offset = 13
        output.write(data, 0, offset)
        var lastAudio = 0
        while (offset < data.size) {
            val type = unsigned(offset)
            val size = 11 + uint24(offset + 1) + 4
            val timestamp = uint24(offset + 4) or (unsigned(offset + 7) shl 24)
            if (type == 8) lastAudio = timestamp
            if (type != 9 || timestamp <= 2_000) output.write(data, offset, size)
            offset += size
        }
        check(offset == data.size && lastAudio >= 15_000 && output.size() < data.size)
        return output.toByteArray()
    }

    @Test fun videoStopsWhileAudioContinuesAndOutputIsRebuiltWithoutDiagnostics() {
        val healthy = activity.assets.open("demo.flv").use { it.readBytes() }
        val frozen = freezeVideo(healthy)
        val replacement = AtomicBoolean()
        StubTicket {
            val data = if (replacement.get()) healthy else frozen
            object : StubReader() {
                private var offset = 0
                override fun read(maxBytes: Int): ByteArray {
                    val end = minOf(offset + maxBytes, data.size)
                    return data.copyOfRange(offset, end).also { offset = end }
                }
            }
        }.use { ticket ->
            ui {
                player.diagnostics(false)
                player.backend(Backend.MEDIA_CODEC)
                player.play(ticket)
            }
            val first = await(Phase.PLAYING)
            assertTrue(first.diagnostics.contains("MediaCodec"))
            replacement.set(true)
            val retry = await(Phase.RECOVERING)
            assertEquals(first.attempt, retry.attempt)
            assertTrue(retry.toString(), retry.message.contains("重建播放输出"))
            assertTrue(retry.frames.submittedFrames >= 3)
            val restored = await(Phase.PLAYING)
            assertEquals(retry.session, restored.session)
            assertEquals(retry.attempt + 1, restored.attempt)
            assertEquals(0, restored.sourceIndex)
            assertTrue(restored.diagnostics.contains("Media3"))
            activity.confirmSurfaceFrame()
            ui { player.stop() }
            await(Phase.IDLE) { it.session == first.session }
        }
    }

    @Test fun media3KeepsOneReaderWhileListening() = checkListening(Backend.MEDIA3)
    @Test fun codecKeepsOneReaderWhileListening() = checkListening(Backend.MEDIA_CODEC)
    @Test fun rustFlvKeepsOneReaderWhileListening() = checkListening(Backend.RUST_FLV)

    @Test fun stalePlayingAfterListeningRoundTripCannotCancelFirstFrameWatchdog() {
        ui {
            player.backend(Backend.MEDIA_CODEC)
            player.demo()
        }
        val first = await(Phase.PLAYING) { it.frames.submittedFrames >= 3 }
        assertEquals(Backend.MEDIA_CODEC, first.media.backend)
        val control = player.member("control") as Handler
        val beforeNewFrame = FutureTask {
            val state = player.member("state") as PlaybackState
            assertEquals(first.session, state.session)
            assertEquals(first.attempt, state.attempt)
            assertFalse(state.audioOnly)
            assertEquals("旧画面不能确认新解码器已经出画", Phase.PREPARING, state.phase)
            if (Build.VERSION.SDK_INT >= 29) {
                assertTrue("恢复画面仍须等待首帧", control.hasCallbacks(player.member("timeout") as Runnable))
            }
            state.frames.submittedFrames
        }
        val oldFrame = FutureTask {
            val output = checkNotNull(player.member("output"))
            val callback = output.member("events") as OutputEvents
            // 控制线程仍在处理旧画面，主线程只入队两次切换。旧 playing 的二次投递
            // 排在切换之后，探针紧随其后，此时新解码器还没有机会投递首帧。
            ui {
                player.audioOnly(true)
                player.audioOnly(false)
            }
            callback.playing()
            check(control.post(beforeNewFrame))
        }
        check(control.post(oldFrame))
        oldFrame.get(5, TimeUnit.SECONDS)
        val submitted = beforeNewFrame.get(5, TimeUnit.SECONDS)
        val restored = await(Phase.PLAYING) { !it.audioOnly && it.frames.submittedFrames > submitted }
        assertEquals(first.session, restored.session)
        assertEquals(first.attempt, restored.attempt)
        assertEquals(Backend.MEDIA_CODEC, restored.media.backend)
        activity.confirmSurfaceFrame()
    }

    private fun checkListening(backend: Backend) {
        val data = activity.assets.open("demo.flv").use { it.readBytes() }
        StubTicket {
            object : StubReader() {
                private var offset = 0
                override fun read(maxBytes: Int): ByteArray {
                    val end = minOf(offset + maxBytes, data.size)
                    return data.copyOfRange(offset, end).also { offset = end }
                }
            }
        }.use { ticket ->
            ui {
                player.backend(backend)
                player.play(ticket)
            }
            val video = await(Phase.PLAYING) { it.frames.submittedFrames >= 3 }
            assertEquals(backend, video.media.backend)
            val initialReads = ticket.indices.size
            ui {
                player.audioOnly(true)
                player.detach(activity.video)
            }
            val audio = await(Phase.PLAYING) { it.audioOnly }
            assertEquals(video.session, audio.session)
            assertEquals(video.attempt, audio.attempt)
            assertTrue(audio.receivedBytes > 0)
            assertNoVideoDecoder(backend)
            ui { player.audioOnly(false) }
            // Surface 暂未就绪，继续原来的音频，且没有新的视频提交。
            val waiting = await(Phase.PLAYING) { it.audioOnly }
            assertEquals(audio.frames.submittedFrames, waiting.frames.submittedFrames)
            assertTrue(waiting.receivedBytes >= audio.receivedBytes)
            println("听直播 $backend 已读 ${audio.receivedBytes}B → ${waiting.receivedBytes}B，视频未新增提交")
            ui {
                activity.replaceView()
                player.attach(activity.video)
            }
            val restored = await(Phase.PLAYING) {
                !it.audioOnly && it.frames.submittedFrames > audio.frames.submittedFrames
            }
            assertEquals(video.session, restored.session)
            assertEquals(video.attempt, restored.attempt)
            assertEquals(initialReads, ticket.indices.size)
            assertFalse(observed.any { it.phase == Phase.RECOVERING })
            activity.confirmSurfaceFrame()
            ui { player.stop() }
            await(Phase.IDLE) { it.session == video.session }
        }
    }

    private fun Any.member(name: String): Any? =
        javaClass.getDeclaredField(name).apply { isAccessible = true }.get(this)

    @OptIn(UnstableApi::class)
    private fun assertNoVideoDecoder(backend: Backend) {
        val control = player.member("control") as Handler
        val probe = FutureTask {
            val output = checkNotNull(player.member("output"))
            if (backend != Backend.MEDIA3) {
                assertNull(checkNotNull(output.member("video")).member("codec"))
                assertNotNull(checkNotNull(output.member("audio")).member("codec"))
            } else {
                val exo = output.member("player") as ExoPlayer
                assertFalse(exo.currentTracks.isTypeSelected(C.TRACK_TYPE_VIDEO))
                assertTrue(exo.currentTracks.isTypeSelected(C.TRACK_TYPE_AUDIO))
                exo.videoDecoderCounters?.let {
                    it.ensureUpdated()
                    assertEquals(it.decoderInitCount, it.decoderReleaseCount)
                }
            }
            true
        }
        check(control.post(probe))
        assertTrue(probe.get(3, TimeUnit.SECONDS))
    }

    @Test fun audioOnlyRespectsBackgroundPauseAndExplicitStopWithoutASurface() {
        ui {
            player.detach(activity.video)
            player.audioOnly(true)
            player.demo()
        }
        val first = await(Phase.PLAYING) { it.audioOnly }
        ui { player.background() }
        assertFalse(await(Phase.SUSPENDED) { it.session == first.session }.audioOnly)
        ui {
            player.pause()
            player.foreground()
        }
        val paused = await(Phase.PAUSED)
        assertEquals(first.attempt, paused.attempt)
        ui { player.resume() }
        await(Phase.PLAYING) { it.audioOnly && it.attempt > first.attempt }
        ui {
            player.stop()
            player.demo()
        }
        assertFalse(await(Phase.SUSPENDED) { it.session > first.session }.audioOnly)
    }

    @Test fun failedFirstSourceCanBeReselectedWithoutStaleFailure() {
        val firstOpen = AtomicBoolean(true)
        PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv").use { healthy ->
            StubTicket { index ->
                if (index == 0 && firstOpen.compareAndSet(true, false)) object : StubReader() {
                    override fun open(): String = throw LiveException.Unsupported()
                } else healthy.reader(index)
            }.use { ticket ->
                ui { player.play(ticket, sourceCount = 2) }
                val pending = await(Phase.RECOVERING)
                assertEquals(1, pending.sourceIndex)
                assertEquals(1, pending.attempt)
                val failure = PlaybackFailure(
                    pending.session, 1, 0, Backend.MEDIA3, FailureReason.UNSUPPORTED, FailureStage.OPEN,
                )
                val expected = PlaybackRecovery(failure, automaticRetries = 1, sourceFallbacks = 1)
                assertEquals(expected, pending.recovery)
                val automatic = await(Phase.PLAYING)
                assertEquals(2, automatic.attempt)
                assertEquals(1, automatic.sourceIndex)
                assertEquals(expected, automatic.recovery)
                activity.confirmSurfaceFrame()
                ui { player.pause() }
                assertEquals(expected, await(Phase.PAUSED).recovery)
                ui { player.play(ticket, 0, sameRoom = true, sourceCount = 2) }
                val held = await(Phase.PAUSED) { it.sourceIndex == 0 }
                assertEquals(PlaybackRecovery(), held.recovery)
                assertEquals(MediaDiagnostics(), held.media)
                assertEquals(FrameTimes(), held.frames)
                assertEquals(0L, held.receivedBytes)
                ui { player.resume() }
                val manual = await(Phase.PLAYING)
                assertEquals(pending.session, manual.session)
                assertEquals(3, manual.attempt)
                assertEquals(0, manual.sourceIndex)
                assertEquals(PlaybackRecovery(), manual.recovery)
                activity.confirmSurfaceFrame()
                ui { player.stop() }
                assertEquals(PlaybackRecovery(), await(Phase.IDLE).recovery)
                assertEquals(listOf(0, 1, 0), ticket.indices.toList())
            }
        }
    }

    @Test fun changingBackendAfterMixedSourceFallbackUsesCurrentContainer() {
        for (hls in listOf(true, false)) {
            val files = if (hls) {
                activity.assets.list("").orEmpty().filter { it.startsWith("demo") && it.endsWith(".ts") }.sorted()
                    .also { assertTrue(it.size > 1) }
            } else listOf("demo.flv")
            val container = if (hls) "mpegts" else "flv"
            PlayerMatrixTest.AssetTicket(activity.assets, files, container).use { healthy ->
                StubTicket { index ->
                    if (index == 0) throw LiveException.Unsupported()
                    healthy.reader(index)
                }.use { ticket ->
                    ui {
                        player.backend(Backend.MEDIA3)
                        player.play(ticket, sourceCount = 2, hls = !hls, sourceHls = listOf(!hls, hls))
                    }
                    val automatic = await(Phase.PLAYING)
                    assertEquals(1, automatic.sourceIndex)
                    assertEquals(2, automatic.attempt)
                    assertEquals(1, automatic.recovery.sourceFallbacks)
                    ui { player.backend(Backend.RUST_FLV) }
                    val changed = await(Phase.PLAYING) { it.attempt > automatic.attempt }
                    assertEquals(automatic.session, changed.session)
                    assertEquals(1, changed.sourceIndex)
                    assertEquals(3, changed.attempt)
                    assertEquals(if (hls) Backend.MEDIA3 else Backend.RUST_FLV, changed.media.backend)
                    assertEquals(PlaybackRecovery(), changed.recovery)
                    activity.confirmSurfaceFrame()
                    ui { player.stop() }
                    await(Phase.IDLE) { it.session == automatic.session }
                    assertEquals(listOf(0, 1, 1), ticket.indices.toList())
                }
            }
        }
    }

    @Test fun explicitRetryClearsFailureBeforeOpeningNewReader() {
        val first = AtomicBoolean(true)
        PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv").use { healthy ->
            StubTicket { index ->
                if (first.compareAndSet(true, false)) throw LiveException.Forbidden()
                healthy.reader(index)
            }.use { ticket ->
                ui { player.play(ticket) }
                val failed = await(Phase.FAILED)
                assertEquals(FailureReason.DENIED, failed.recovery.lastFailure?.reason)
                ui { player.retry() }
                val preparing = await(Phase.PREPARING)
                assertEquals(PlaybackRecovery(), preparing.recovery)
                val result = await(Phase.PLAYING)
                assertEquals(failed.session, result.session)
                assertEquals(2, result.attempt)
                assertEquals(PlaybackRecovery(), result.recovery)
                ui { player.stop() }
                await(Phase.IDLE)
                assertEquals(listOf(0, 0), ticket.indices.toList())
            }
        }
    }

    @Test fun firstOpenDetailSurvivesFallbackAndUntrustedReadDetailIsRejected() {
        for (backend in Backend.entries) {
            val first = AtomicBoolean(true)
            StubTicket {
                if (first.compareAndSet(true, false)) object : StubReader() {
                    override fun open(): String = throw LiveException.InvalidInput()
                    override fun failureDetail() = "redirect_domain"
                } else object : StubReader() {
                    override fun read(maxBytes: Int): ByteArray = throw LiveException.Forbidden()
                    override fun failureDetail() = "http_400?synthetic_marker"
                }
            }.use { ticket ->
                ui {
                    player.backend(backend)
                    player.play(ticket, sourceCount = 2)
                }
                val pending = await(Phase.RECOVERING)
                val initial = PlaybackFailure(pending.session, 1, 0, backend,
                    FailureReason.INVALID_INPUT, FailureStage.OPEN, "redirect_domain")
                assertEquals(1, pending.sourceIndex)
                assertEquals(PlaybackRecovery(initial, 1, 1), pending.recovery)
                val failed = await(Phase.FAILED)
                val latest = PlaybackFailure(pending.session, 2, 1, Backend.MEDIA3,
                    FailureReason.DENIED, FailureStage.READ)
                assertEquals(1, failed.sourceIndex)
                assertEquals(PlaybackRecovery(latest, 1, 1, initial), failed.recovery)
                assertFalse(failed.toString().contains("synthetic_marker"))
                assertEquals(listOf(0, 1), ticket.indices.toList())
                ui { player.stop() }
                assertEquals(PlaybackRecovery(), await(Phase.IDLE) { it.session == pending.session }.recovery)
            }
        }
    }

    @Test fun rustFlvDemuxDetailStaysWithFirstAttemptAfterSameSourceFallback() {
        // 分别覆盖 push 拒绝版本号、finish 发现残缺标签头。第二次打开在读取任何媒体前结束。
        val partial = prefix("demo.flv", 14)
        val invalid = partial.copyOf().also { it[3] = 2 }
        for ((data, detail) in listOf(invalid to "flv_invalid_header", partial to "flv_truncated")) {
            val first = AtomicBoolean(true)
            StubTicket {
                if (first.compareAndSet(true, false)) object : StubReader() {
                    private var remaining = data
                    override fun read(maxBytes: Int) = remaining.also { remaining = ByteArray(0) }
                } else object : StubReader() {
                    override fun open(): String = throw LiveException.Forbidden()
                    override fun failureDetail() = "http_403"
                }
            }.use { ticket ->
                ui {
                    player.backend(Backend.RUST_FLV)
                    player.play(ticket, sourceCount = 2)
                }
                val pending = await(Phase.RECOVERING)
                val initial = PlaybackFailure(pending.session, 1, 0, Backend.RUST_FLV,
                    FailureReason.MALFORMED, FailureStage.DEMUX, detail)
                assertEquals(0, pending.sourceIndex)
                assertEquals(PlaybackRecovery(initial, 1, 0), pending.recovery)
                val failed = await(Phase.FAILED)
                val latest = PlaybackFailure(pending.session, 2, 0, Backend.MEDIA3,
                    FailureReason.DENIED, FailureStage.OPEN, "http_403")
                assertEquals(Backend.MEDIA3, failed.media.backend)
                assertEquals(PlaybackRecovery(latest, 1, 0, initial), failed.recovery)
                assertEquals(listOf(0, 0), ticket.indices.toList())
                ui { player.stop() }
                await(Phase.IDLE) { it.session == pending.session }
            }
        }
    }

    @Test fun openingDiagnosticsAfterFailureDoesNotRepublishOrRetry() {
        StubTicket {
            object : StubReader() {
                override fun open(): String = throw LiveException.Forbidden()
                override fun failureDetail() = "http_403"
            }
        }.use { ticket ->
            ui {
                player.diagnostics(false)
                player.play(ticket)
            }
            val initial = await(Phase.FAILED)
            assertFalse(initial.diagnostics.contains("首次失败"))
            val reports = LinkedBlockingQueue<Pair<Boolean, String>>()
            val stale = AtomicInteger()
            ui {
                player.diagnostics(true) { stale.incrementAndGet() }
                player.diagnostics(false)
                player.diagnostics(true) { reports.add((Looper.myLooper() == Looper.getMainLooper()) to it) }
            }
            val (mainThread, report) = checkNotNull(reports.poll(3, TimeUnit.SECONDS))
            assertTrue(mainThread)
            assertEquals(initial.recovery.appendDiagnostics(initial.diagnostics, true), report)
            assertTrue(report.contains("访问受限  http_403"))
            assertTrue(events.isEmpty())
            ui {
                player.diagnostics(true) { stale.incrementAndGet() }
                player.demo()
            }
            val next = await(Phase.PLAYING)
            assertEquals(initial.session + 1, next.session)
            assertFalse(next.diagnostics.contains("首次失败"))
            assertEquals(listOf(0), ticket.indices.toList())
            assertEquals(0, stale.get())
        }
    }

    @Test fun accessRestrictionsAndExpiryAreTerminal() {
        val failures = listOf(
            LiveException.Forbidden() to FailureReason.DENIED,
            LiveException.VerificationRequired() to FailureReason.DENIED,
            LiveException.RateLimited() to FailureReason.LIMITED,
            LiveException.Expired() to FailureReason.EXPIRED,
        )
        for ((error, reason) in failures) {
            StubTicket { throw error }.use { ticket ->
                ui { player.play(ticket, sourceCount = 2) }
                assertEquals(PlaybackRecovery(), await(Phase.PREPARING).recovery)
                val state = await(Phase.FAILED)
                assertEquals(error is LiveException.Expired, state.expired)
                val failure = PlaybackFailure(state.session, 1, 0, Backend.MEDIA3, reason, FailureStage.OPEN)
                assertEquals(PlaybackRecovery(failure), state.recovery)
                assertEquals(listOf(0), ticket.indices.toList())
            }
        }
    }

    @Test fun disconnectDrainsRetryBudgetAndStopsAtFourAttempts() {
        val closed = AtomicInteger()
        StubTicket {
            object : StubReader() {
                override fun close() {
                    closed.incrementAndGet()
                    super.close()
                }
            }
        }.use { ticket ->
            ui { player.play(ticket, sourceCount = 2) }
            val state = await(Phase.FAILED)
            assertEquals(4, state.attempt)
            val failure = PlaybackFailure(state.session, 4, 1, Backend.MEDIA3, FailureReason.NETWORK, FailureStage.READ)
            val first = failure.copy(attempt = 1, sourceIndex = 0)
            assertEquals(PlaybackRecovery(failure, automaticRetries = 3, sourceFallbacks = 1, firstFailure = first),
                state.recovery)
            assertEquals(listOf(0, 0, 0, 1), ticket.indices.toList())
            assertEquals(4, closed.get())
        }
    }

    @Test fun switchingDuringBackoffCancelsRetry() {
        StubTicket { StubReader() }.use { ticket ->
            ui { player.play(ticket) }
            assertEquals(FailureReason.NETWORK, await(Phase.RECOVERING).recovery.lastFailure?.reason)
            ui { player.demo() }
            assertEquals(PlaybackRecovery(), await(Phase.PLAYING) { it.session == 2L }.recovery)
            assertEquals(PlaybackRecovery(), await(Phase.PLAYING) { it.session == 2L }.recovery)
            assertEquals(listOf(0), ticket.indices.toList())
        }
    }

    @Test fun allBackendsCancelStalledReadsOnStop() {
        for (backend in Backend.entries) {
            val entered = CountDownLatch(1)
            val cancelled = CountDownLatch(1)
            val released = CountDownLatch(1)
            StubTicket {
                object : StubReader() {
                    override fun read(maxBytes: Int): ByteArray {
                        entered.countDown()
                        cancelled.await(5, TimeUnit.SECONDS)
                        throw LiveException.Cancelled()
                    }
                    override fun cancel() = cancelled.countDown()
                    override fun close() {
                        super.close()
                        released.countDown()
                    }
                }
            }.use { ticket ->
                ui {
                    player.backend(backend)
                    player.play(ticket)
                }
                assertTrue(entered.await(4, TimeUnit.SECONDS))
                ui { player.stop() }
                assertTrue(cancelled.await(1, TimeUnit.SECONDS))
                assertTrue(released.await(2, TimeUnit.SECONDS))
                await(Phase.IDLE) { it.session > 0 }
                assertEquals(listOf(0), ticket.indices.toList())
            }
        }
    }
}
