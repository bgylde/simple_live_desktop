package org.simplelive.player

import android.content.Intent
import android.content.res.AssetManager
import android.os.Bundle
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader
import java.io.InputStream
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** 只验证原生侧消费的连续字节。分片排列与 Rust 网络层交付结果一致，不包含清单请求。 */
@RunWith(AndroidJUnit4::class)
class PlayerMatrixTest {
    private val inst = InstrumentationRegistry.getInstrumentation()

    internal class AssetTicket(val assets: AssetManager, val container: String, val selectFiles: (Int) -> List<String>) :
        PlaybackTicket(NoHandle) {
        constructor(assets: AssetManager, files: List<String>, container: String) : this(assets, container, { files })
        val opened = AtomicInteger()
        val released = AtomicInteger()
        var openAsset: (String) -> InputStream = { assets.open(it, AssetManager.ACCESS_STREAMING) }

        override fun reader(index: Int): StreamReader {
            val files = selectFiles(opened.incrementAndGet())
            return object : StreamReader(NoHandle) {
                override fun failureDetail(): String? = null
                @Volatile private var stopped = false
                private var part = 0
                private var stream: InputStream? = null
                override fun open() = container

                override fun read(maxBytes: Int): ByteArray {
                    val data = ByteArray(maxBytes.coerceAtMost(65536))
                    while (!stopped) {
                        if (stream == null) {
                            if (part == files.size) return ByteArray(0)
                            stream = openAsset(files[part++])
                        }
                        val input = checkNotNull(stream)
                        val size = input.read(data)
                        if (size > 0) return if (size == data.size) data else data.copyOf(size)
                        input.close()
                        stream = null
                    }
                    throw LiveException.Cancelled()
                }

                override fun cancel() { stopped = true }

                override fun close() {
                    stream?.close()
                    stream = null
                    released.incrementAndGet()
                    super.close()
                }
            }
        }
    }

    private fun sample(activity: PlayerTestActivity, name: String, container: String, backend: Backend, format: JSONObject) {
        val files = if (container == "flv") listOf(name) else {
            val parts = activity.assets.list(name).orEmpty()
                .filter { it.endsWith(".ts") || it.endsWith(".m4s") || it == "init.mp4" }
                .sorted().map { "$name/$it" }
            check(parts.size > 1)
            parts
        }
        val ticket = AssetTicket(activity.assets, files, container)
        val events = LinkedBlockingQueue<PlaybackState>()
        lateinit var player: LivePlayer
        inst.runOnMainSync {
            player = LivePlayer(activity) { events.offer(it) }
            player.diagnostics(true)
            player.attach(activity.video)
            player.backend(backend)
            player.play(ticket, hls = container != "flv")
        }
        val hasAudio = name != "no-audio.flv"
        try {
            val end = SystemClock.elapsedRealtime() + 18_000
            var first: PlaybackState? = null
            while (SystemClock.elapsedRealtime() < end) {
                val state = events.poll(250, TimeUnit.MILLISECONDS) ?: continue
                check(state.attempt <= 1 && state.phase !in listOf(Phase.RECOVERING, Phase.FAILED)) {
                    "$name $backend 未在第一次尝试出画，阶段 ${state.phase}，${state.message}，" +
                        "提交 ${state.frames.submittedFrames} 帧，丢帧 ${state.media.droppedFrames}，" +
                        "关键帧 ${state.media.firstKeyframeMs}ms，解码器 ${state.media.videoDecoder}"
                }
                val media = state.media
                if (state.phase == Phase.PLAYING && state.frames.firstCallbackMs != null &&
                    media.packetFps != null && media.hasAudio != null && media.droppedFrames != null
                ) {
                    first = state
                    break
                }
            }
            val frame = checkNotNull(first) { "$name $backend 首帧或媒体指标超时" }
            val media = frame.media
            assertEquals(backend, media.backend)
            assertEquals(container, media.container)
            assertEquals(if (format.getString("codec") == "hevc") "video/hevc" else "video/avc", media.videoMime)
            assertEquals(format.getInt("width"), media.width)
            assertEquals(format.getInt("height"), media.height)
            assertEquals(format.getDouble("fps"), checkNotNull(media.packetFps).toDouble(), 0.1)
            assertEquals(8, media.lumaBitDepth)
            assertEquals(8, media.chromaBitDepth)
            assertTrue(!media.videoDecoder.isNullOrBlank())
            assertTrue(checkNotNull(media.firstKeyframeMs) in 0..checkNotNull(frame.frames.firstCallbackMs))
            assertTrue(checkNotNull(media.droppedFrames) >= 0)
            assertEquals(hasAudio, media.hasAudio)
            if (hasAudio) {
                assertEquals("audio/mp4a-latm", media.audioMime)
                assertEquals(48_000, media.sampleRateHz)
                assertEquals(2, media.channels)
                assertTrue(!media.audioDecoder.isNullOrBlank())
            } else {
                assertNull(media.audioMime)
                assertNull(media.skewMs)
            }
            if (backend == Backend.MEDIA3) assertNull(media.skewMs)
            activity.confirmSurfaceFrame()
            inst.sendStatus(0, Bundle().apply {
                putString("stream", "\nSLMATRIX $name ${media.label} ${frame.frames.firstCallbackMs}ms" +
                    " ${media.width}×${media.height} ${media.packetFps}/s ${media.lumaBitDepth}bit" +
                    " 关键帧 ${media.firstKeyframeMs}ms 丢帧 ${media.droppedFrames}\n")
            })
        } finally {
            try {
                // 读取句柄释放早于解码器退出。等控制线程确认停止后才能把同一 Surface
                // 交给下一个播放器，否则旧的 BufferQueue 生产者仍可能占着窗口。
                inst.runOnMainSync { player.stop() }
                val deadline = SystemClock.elapsedRealtime() + 5_000
                while (true) {
                    val remaining = deadline - SystemClock.elapsedRealtime()
                    check(remaining > 0) { "$name 未释放播放输出" }
                    val event = checkNotNull(events.poll(remaining, TimeUnit.MILLISECONDS)) { "$name 停止超时" }
                    if (event.session > 0 && event.phase == Phase.IDLE) break
                }
            } finally {
                inst.runOnMainSync { player.close() }
                ticket.close()
            }
        }
        val end = SystemClock.elapsedRealtime() + 5_000
        while (ticket.released.get() < ticket.opened.get() && SystemClock.elapsedRealtime() < end)
            SystemClock.sleep(25)
        assertEquals("$name 重复读取", 1, ticket.opened.get())
        assertEquals("$name 遗留读取句柄", 1, ticket.released.get())
    }

    @Test fun firstFrameAndRelease() {
        val profile = InstrumentationRegistry.getArguments().getString("matrixProfile")
        assumeTrue("使用 matrixProfile 参数运行合成媒体矩阵", profile != null)
        val context = inst.targetContext
        val metadata = context.assets.open("manifest.json").bufferedReader().use { JSONObject(it.readText()) }
        assertEquals("simple-live-android-matrix-v1", metadata.getString("schema"))
        val selected = checkNotNull(profile)
        assertEquals(selected.removeSuffix("-hevc"), metadata.getString("profile"))
        assertEquals(selected.endsWith("-hevc"), metadata.getBoolean("hevc"))
        val activity = inst.startActivitySync(Intent(context, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) as PlayerTestActivity
        try {
            inst.waitForIdleSync()
            val format = metadata.getJSONObject("cases").getJSONObject("avc.flv")
            val failures = mutableListOf<String>()
            // 设备对某一编码或尺寸支持不足时，继续检查其他组合，最后统一报告失败。
            fun verify(name: String, container: String, backend: Backend, track: JSONObject = format) {
                try {
                    sample(activity, name, container, backend, track)
                } catch (error: Throwable) {
                    if (error !is AssertionError && error !is IllegalStateException) throw error
                    val message = "$name $backend ${error.message}"
                    failures.add(message)
                    inst.sendStatus(0, Bundle().apply { putString("stream", "\nSLMATRIX FAILED $message\n") })
                }
            }
            for (backend in Backend.entries) {
                verify("avc.flv", "flv", backend)
                verify("long-gop.flv", "flv", backend)
                verify("no-audio.flv", "flv", backend)
            }
            verify("avc-hls-ts", "mpegts", Backend.MEDIA3)
            verify("avc-hls-fmp4", "fmp4", Backend.MEDIA3)
            if (metadata.getBoolean("hevc")) {
                val hevc = metadata.getJSONObject("cases").getJSONObject("hevc.mp4")
                verify("hevc-hls-ts", "mpegts", Backend.MEDIA3, hevc)
                verify("hevc-hls-fmp4", "fmp4", Backend.MEDIA3, hevc)
            }
            assertTrue(failures.joinToString("\n"), failures.isEmpty())
        } finally {
            inst.runOnMainSync { activity.finish() }
        }
    }
}
