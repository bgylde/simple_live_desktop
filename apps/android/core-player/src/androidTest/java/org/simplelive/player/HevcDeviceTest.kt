package org.simplelive.player

import android.content.Intent
import android.media.MediaCodec
import android.os.Build
import android.os.Bundle
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.io.ByteArrayInputStream
import java.io.DataInputStream
import java.io.IOException
import java.io.SequenceInputStream
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** 只在 720p-hevc 的独立合成矩阵内执行。测试替身不能生成解码结果或渲染回调。 */
@RunWith(AndroidJUnit4::class)
class HevcDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var activity: PlayerTestActivity
    private lateinit var player: LivePlayer
    private lateinit var ticket: PlayerMatrixTest.AssetTicket
    private val events = LinkedBlockingQueue<PlaybackState>()
    private val seen = mutableListOf<PlaybackState>()
    private lateinit var sample: String
    private val real = AndroidHevcPlatform(inst.targetContext.applicationContext)
    private val failing = HevcDecoder("test-failure", HevcDecoderKind.HARDWARE)
    private val created = CopyOnWriteArrayList<HevcDecoder>()
    private var filter: (List<HevcDecoder>) -> List<HevcDecoder> = { it }
    @Volatile private var hot = false

    private val platform = object : HevcPlatform {
        override fun candidates(stream: HevcStream) = filter(real.candidates(stream))
        override fun create(decoder: HevcDecoder): MediaCodec {
            created.add(decoder)
            if (decoder == failing) throw IOException("测试硬解初始化失败")
            return real.create(decoder)
        }

        // 旧 API 仅对合成样本模拟正常温度。正式版票据不具备这个特例。
        override fun thermalSafe() = !hot && (Build.VERSION.SDK_INT < 29 || real.thermalSafe())
    }

    @Before fun launch() {
        assumeTrue("需要 720p-hevc 矩阵", InstrumentationRegistry.getArguments().getString("matrixProfile") == "720p-hevc")
        val intent = Intent(inst.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity = inst.startActivitySync(intent) as PlayerTestActivity
        inst.waitForIdleSync()
    }

    private fun start(
        asset: String = "hevc.flv",
        software: Boolean = true,
        alternate: Boolean = false,
        corrupt: Boolean = false,
    ) {
        sample = asset
        ticket = PlayerMatrixTest.AssetTicket(activity.assets, "flv") { attempt ->
            listOf(if (attempt > 1 && (alternate || corrupt)) "avc.flv" else asset)
        }
        if (corrupt) ticket.openAsset = { name ->
            val stream = activity.assets.open(name)
            if (name != asset) stream else {
                // 只破坏第一个视频序列头的 hvcC 版本，保留所有长度、时间戳和后续媒体数据。
                val data = ByteArray(1024)
                DataInputStream(stream).readFully(data)
                var tag = 13
                fun u(i: Int) = data[i].toInt() and 255
                while (u(tag) != 9) tag += 15 + u(tag + 1) * 65536 + u(tag + 2) * 256 + u(tag + 3)
                check(u(tag + 11) == if (name == "hevc.flv") 0x90 else 0x1c)
                check(u(tag + 16) == 1)
                data[tag + 16] = 0
                SequenceInputStream(ByteArrayInputStream(data), stream)
            }
        }
        openTicket(software, alternate)
    }

    private fun openTicket(software: Boolean, alternate: Boolean) {
        inst.runOnMainSync {
            player = LivePlayer(activity, platform) { events.add(it) }
            player.diagnostics(true)
            player.attach(activity.video)
            player.backend(Backend.RUST_FLV, BufferProfile.LOW_LATENCY, allowHevcSoftware = software)
            player.play(ticket, sourceCount = if (alternate) 2 else 1)
        }
    }

    private fun await(phase: Phase, ready: (PlaybackState) -> Boolean = { true }): PlaybackState {
        val end = SystemClock.elapsedRealtime() + if (phase == Phase.IDLE) 5_000 else 18_000
        while (SystemClock.elapsedRealtime() < end) {
            val event = events.poll(250, TimeUnit.MILLISECONDS) ?: continue
            if (event.session == 0L) continue
            seen.add(event)
            if (phase == event.phase && ready(event)) return event
            if (phase != Phase.IDLE) assertNotEquals(event.toString(), Phase.FAILED, event.phase)
        }
        error("未到达 $phase，最后状态 ${seen.lastOrNull()}")
    }

    @After fun release() {
        try {
            if (::player.isInitialized) {
                inst.runOnMainSync { player.stop() }
                await(Phase.IDLE)
            }
        } finally {
            inst.runOnMainSync {
                if (::player.isInitialized) player.close()
                if (::activity.isInitialized) activity.finish()
            }
            if (::ticket.isInitialized) {
                ticket.close()
                val deadline = SystemClock.elapsedRealtime() + 5_000
                while (ticket.opened.get() > ticket.released.get() && SystemClock.elapsedRealtime() < deadline)
                    SystemClock.sleep(25)
                assertEquals(ticket.opened.get(), ticket.released.get())
            }
        }
    }

    private fun picture(attempt: Int, source: Int = 0, hevc: Boolean = true): PlaybackState {
        val state = await(Phase.PLAYING) {
            it.frames.firstCallbackMs != null && it.frames.submittedFrames >= 30 &&
                it.media.packetFps != null && it.media.audioDecoder != null
        }
        assertEquals(state.toString(), attempt, state.attempt)
        assertEquals(source, state.sourceIndex)
        val media = state.media
        assertEquals(if (hevc) Backend.RUST_FLV else Backend.MEDIA3, media.backend)
        assertEquals(if (hevc) "video/hevc" else "video/avc", media.videoMime)
        assertEquals(1280, media.width)
        assertEquals(720, media.height)
        assertEquals(8, media.lumaBitDepth)
        assertEquals(8, media.chromaBitDepth)
        assertEquals(30.0, checkNotNull(media.packetFps).toDouble(), 0.1)
        assertEquals("audio/mp4a-latm", media.audioMime)
        assertEquals(48_000, media.sampleRateHz)
        assertEquals(2, media.channels)
        assertFalse(media.videoDecoder.isNullOrBlank())
        assertTrue(checkNotNull(media.firstKeyframeMs) in 0..checkNotNull(state.frames.firstCallbackMs))
        if (hevc) assertEquals(created.last().kind, media.hevcDecoder) else assertNull(media.hevcDecoder)
        activity.confirmSurfaceFrame()
        inst.sendStatus(0, Bundle().apply {
            val stages = media.decoderStartup
            val trace = if (hevc) {
                val t = checkNotNull(stages)
                val times = listOf(
                    media.openedMs, media.firstPacketMs, media.firstKeyframeMs,
                    t.videoRequestedMs, t.creatingMs, t.createdMs, t.configuredMs, t.startedMs,
                    t.firstInputMs, t.firstOutputMs, state.frames.firstSubmittedMs, t.firstReleaseMs,
                    state.frames.firstCallbackMs,
                ).map { checkNotNull(it) }
                assertTrue("视频首帧阶段顺序错误 $times", times.zipWithNext().all { (a, b) -> a <= b })
                " gate=${t.gateReadyMs} audio=${t.audioStartedMs}/${t.firstPcmMs}/${t.audioPlayMs}" +
                    " video=${times.joinToString("/")}" +
                    " skewUs=${t.firstSkewUs} earlyDrops=${t.droppedBeforeSubmit} render=${state.frames.firstRenderedMs}"
            } else {
                assertNull(stages)
                ""
            }
            putString("stream", "\nSLHEVC $sample ${if (hevc) "HEVC" else "AVC"} attempt=$attempt source=$source " +
                "${media.videoDecoder} ${media.hevcDecoder} first=${state.frames.firstCallbackMs}ms " +
                "frames=${state.frames.submittedFrames} drops=${media.droppedFrames}$trace\n")
        })
        return state
    }

    private fun playAndResume(name: String) {
        start(name)
        val first = picture(1)
        inst.runOnMainSync { player.pause() }
        await(Phase.PAUSED)
        inst.runOnMainSync { player.resume() }
        assertEquals(first.session, picture(2).session)
        assertEquals(2, ticket.opened.get())
        assertEquals(2, created.size)
        assertFalse(seen.any { it.phase == Phase.RECOVERING })
    }

    @Test fun enhancedVideoPlaysAndResumes() = playAndResume("hevc.flv")
    @Test fun legacyCodec12PlaysAndResumes() = playAndResume("hevc-legacy.flv")

    @Test fun noDecoderIsTerminalWithoutImplicitMedia3Retry() {
        filter = { emptyList() }
        start()
        val failure = await(Phase.FAILED)
        assertEquals(Fault.HEVC_UNAVAILABLE.message, failure.message)
        assertEquals(1, failure.attempt)
        assertEquals(1, ticket.opened.get())
        assertTrue(created.isEmpty())
        assertFalse(seen.any { it.phase in listOf(Phase.PLAYING, Phase.RECOVERING) })
    }

    @Test fun softwareDeniedSwitchesToAvcWithoutOpeningHevcDecoder() {
        filter = { listOf(HevcDecoder("not-allowed", HevcDecoderKind.SOFTWARE)) }
        start(software = false, alternate = true)
        val retry = await(Phase.RECOVERING)
        assertEquals(1, retry.sourceIndex)
        assertEquals(retry.session, picture(2, source = 1, hevc = false).session)
        assertTrue(created.isEmpty())
        assertEquals(2, ticket.opened.get())
    }

    @Test fun mislabelledTransportCannotBypassSoftwareOptInThroughMedia3() {
        // 站点没有事先标明 HLS，打开票据时实际探测到 HEVC 的 TS 字节。
        // 此时 RustFLV 先报封装不兼容，第二次尝试由 Media3 识别真实视频编码。
        val dir = "hevc-hls-ts"
        val parts = activity.assets.list(dir).orEmpty().filter { it.endsWith(".ts") }.sorted()
        assertTrue(parts.size > 1)
        ticket = PlayerMatrixTest.AssetTicket(activity.assets, parts.map { "$dir/$it" }, "mpegts")
        openTicket(software = false, alternate = false)
        val retry = await(Phase.RECOVERING)
        assertEquals(Backend.RUST_FLV, retry.media.backend)
        val stopped = await(Phase.FAILED)
        assertEquals(Backend.MEDIA3, stopped.media.backend)
        assertEquals(2, stopped.attempt)
        assertEquals(Fault.HEVC_UNAVAILABLE.message, stopped.message)
        assertNull(stopped.media.videoDecoder)
        assertNull(stopped.frames.firstCallbackMs)
        assertFalse(seen.any { it.phase == Phase.PLAYING })
        assertTrue(created.isEmpty())
        assertEquals(2, ticket.opened.get())
    }

    @Test fun hardwareFailureRetriesOnRealSoftwareThenStopsWhenHot() {
        val available = real.candidates(HevcStream(1280, 720, 8)).filter { it.kind != HevcDecoderKind.HARDWARE }
        assumeTrue("需要系统软件或旧版未分类解码器", available.isNotEmpty())
        filter = { available + failing }
        start()
        val retry = await(Phase.RECOVERING)
        assertEquals(0, retry.sourceIndex)
        val fallback = picture(2)
        assertEquals(retry.session, fallback.session)
        assertEquals(2, created.size)
        assertEquals(failing, created.first())
        assertTrue(created.last() in available)
        hot = true
        val stopped = await(Phase.FAILED)
        assertEquals(Fault.HEVC_UNAVAILABLE.message, stopped.message)
        assertEquals(2, stopped.attempt)
        assertEquals(2, ticket.opened.get())
    }

    private fun corruptConfig(name: String) {
        start(name, corrupt = true)
        val retry = await(Phase.RECOVERING)
        assertEquals(1, retry.attempt)
        assertEquals(Backend.RUST_FLV, retry.media.backend)
        assertNull(retry.frames.firstCallbackMs)
        assertEquals(retry.session, picture(2, hevc = false).session)
        assertTrue(created.isEmpty())
        assertEquals(2, ticket.opened.get())
    }

    @Test fun enhancedCorruptConfigRecoversOnNewAvcInput() = corruptConfig("hevc.flv")
    @Test fun legacyCorruptConfigRecoversOnNewAvcInput() = corruptConfig("hevc-legacy.flv")
}
