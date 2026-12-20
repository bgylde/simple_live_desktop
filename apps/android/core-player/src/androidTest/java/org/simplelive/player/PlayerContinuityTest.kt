package org.simplelive.player

import android.content.Intent
import android.net.ConnectivityManager
import android.os.Bundle
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.PlaybackTicket
import java.security.MessageDigest
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.abs

/** 显式传入 matrixSeconds 和 matrixProfile 才运行。单条输入、单次尝试连续播放，故障独立注入。 */
@RunWith(AndroidJUnit4::class)
class PlayerContinuityTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private data class Event(val atMs: Long, val state: PlaybackState)
    private val events = LinkedBlockingQueue<Event>()
    private var eventMs = 0L
    private lateinit var activity: PlayerTestActivity
    private lateinit var player: LivePlayer
    private lateinit var backend: Backend
    private var seconds = 0
    private var warmup = 0
    private lateinit var info: JSONObject

    @Before fun start() {
        val args = InstrumentationRegistry.getArguments()
        val duration = args.getString("matrixSeconds")
        assumeTrue("需要显式传入 matrixSeconds", duration != null)
        seconds = checkNotNull(duration).toInt()
        require(seconds in 25..43_200)
        warmup = args.getString("matrixWarmup", "0").toInt()
        require(warmup in 0..43_200)
        backend = Backend.valueOf(args.getString("matrixBackend", "MEDIA_CODEC"))
        val context = inst.targetContext
        info = context.assets.open("manifest.json").bufferedReader().use { JSONObject(it.readText()) }
        assertEquals("simple-live-android-matrix-v1", info.getString("schema"))
        val profile = checkNotNull(args.getString("matrixProfile"))
        assertEquals(profile.removeSuffix("-hevc"), info.getString("profile"))
        assertEquals(profile.endsWith("-hevc"), info.getBoolean("hevc"))
        activity = inst.startActivitySync(Intent(context, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) as PlayerTestActivity
        inst.waitForIdleSync()
        inst.runOnMainSync {
            player = LivePlayer(activity) { events.offer(Event(SystemClock.elapsedRealtime(), it)) }
            player.attach(activity.video)
            player.diagnostics(true)
        }
    }

    @After fun close() = inst.runOnMainSync {
        if (::player.isInitialized) player.close()
        if (::activity.isInitialized) activity.finish()
    }

    private fun replay(fault: FlvReplay.Fault = FlvReplay.Fault.NONE) =
        FlvReplay(activity.assets.open("avc.flv").use { it.readBytes() }, fault)

    private fun run(
        ticket: PlaybackTicket, engine: Backend, attempts: Int, opened: AtomicInteger, released: AtomicInteger,
        check: () -> Unit,
    ) {
        try {
            inst.runOnMainSync {
                player.backend(engine)
                player.play(ticket)
            }
            check()
            inst.runOnMainSync { player.stop() }
            await { it.phase == Phase.IDLE && it.session > 0 }
            val end = SystemClock.elapsedRealtime() + 5_000
            while (released.get() < opened.get() && SystemClock.elapsedRealtime() < end) SystemClock.sleep(25)
            assertEquals(attempts, opened.get())
            assertEquals(attempts, released.get())
        } finally {
            inst.runOnMainSync { player.close() }
            ticket.close()
        }
    }

    private fun await(timeoutMs: Long = 18_000L, accept: (PlaybackState) -> Boolean): PlaybackState {
        val deadline = SystemClock.elapsedRealtime() + timeoutMs
        var last: PlaybackState? = null
        while (SystemClock.elapsedRealtime() < deadline) {
            val event = events.poll(500, TimeUnit.MILLISECONDS) ?: continue
            eventMs = event.atMs
            last = event.state
            check(last.phase != Phase.FAILED) { "播放失败，${last.diagnostics}" }
            if (accept(last)) return last
        }
        error("等待播放状态超时，${last?.diagnostics}")
    }

    private fun playing(attempt: Int, expected: Backend, needTracks: Boolean = false): PlaybackState {
        val event = await {
            check(it.attempt <= attempt && it.phase != Phase.RECOVERING) { "意外重试，${it.diagnostics}" }
            it.attempt == attempt && it.phase == Phase.PLAYING &&
                it.frames.submittedFrames > 2 && it.media.droppedFrames != null &&
                (!needTracks || (it.media.packetFps != null && it.media.audioDecoder != null &&
                    it.media.videoDecoder != null && it.frames.firstCallbackMs != null))
        }
        assertEquals(1L, event.session)
        assertEquals(expected, event.media.backend)
        activity.confirmSurfaceFrame()
        return event
    }

    private fun report(text: String) = inst.sendStatus(0, Bundle().apply { putString("stream", "\nSLPLAY $text\n") })

    private fun verifiedStream(state: PlaybackState, sha: String): JSONObject {
        val expected = info.getJSONObject("cases").getJSONObject("avc.flv")
        val media = state.media
        val times = state.frames
        assertEquals("flv", media.container)
        assertEquals("video/avc", media.videoMime)
        assertEquals(expected.getInt("width"), media.width)
        assertEquals(expected.getInt("height"), media.height)
        assertEquals(expected.getDouble("fps"), checkNotNull(media.packetFps).toDouble(), 0.1)
        assertEquals(8, media.lumaBitDepth)
        assertEquals(8, media.chromaBitDepth)
        assertEquals("audio/mp4a-latm", media.audioMime)
        assertEquals(48_000, media.sampleRateHz)
        assertEquals(2, media.channels)
        assertEquals(0, state.sourceIndex)
        assertEquals(0L, media.timestampJumps)
        val callbackMs = checkNotNull(times.firstCallbackMs)
        assertTrue(checkNotNull(media.firstKeyframeMs) in 0..callbackMs)
        assertTrue(checkNotNull(times.firstSubmittedMs) in 0..callbackMs)
        times.firstRenderedMs?.let { assertTrue(it in 0..callbackMs) }
        val codec = Regex("[A-Za-z0-9_.-]{1,128}")
        check(codec.matches(checkNotNull(media.videoDecoder)) && codec.matches(checkNotNull(media.audioDecoder)))
        return JSONObject()
            .put("version", 2).put("backend", backend.name)
            .put("profile", info.getString("profile")).put("input_sha256", sha)
            .put("session", state.session).put("attempt", state.attempt).put("source_index", state.sourceIndex)
            .put("width", media.width).put("height", media.height).put("packet_fps", media.packetFps.toDouble())
            .put("video_decoder", media.videoDecoder).put("audio_decoder", media.audioDecoder)
            .put("first_keyframe_ms", media.firstKeyframeMs).put("first_submit_ms", times.firstSubmittedMs)
            .put("first_render_ms", times.firstRenderedMs ?: JSONObject.NULL).put("first_callback_ms", callbackMs)
    }

    @Test fun uninterruptedPlayback() {
        val data = activity.assets.open("avc.flv").use { it.readBytes() }
        val sha = MessageDigest.getInstance("SHA-256").digest(data).joinToString("") { "%02x".format(it) }
        assertEquals(info.getJSONObject("files").getJSONObject("avc.flv").getString("sha256"), sha)
        val ticket = FlvReplay(data)
        lateinit var result: JSONObject
        run(ticket, backend, 1, ticket.opened, ticket.released) {
            val first = playing(1, backend, needTracks = true)
            result = verifiedStream(first, sha)
            val readyMs = eventMs
            var last = first
            var progress = readyMs

            fun next(): PlaybackState {
                val state = await {
                    check(it.phase == Phase.PLAYING && it.attempt == 1 && it.session == first.session) {
                        "稳态播放被打断，${it.phase} ${it.diagnostics}"
                    }
                    true
                }
                assertEquals(first.sourceIndex, state.sourceIndex)
                assertEquals(backend, state.media.backend)
                assertEquals(first.media.width, state.media.width)
                assertEquals(first.media.height, state.media.height)
                assertEquals(first.media.videoDecoder, state.media.videoDecoder)
                assertEquals(first.media.audioDecoder, state.media.audioDecoder)
                assertEquals(0L, state.media.timestampJumps)
                assertTrue(checkNotNull(state.media.droppedFrames) >= checkNotNull(last.media.droppedFrames))
                assertTrue(state.frames.submittedFrames >= last.frames.submittedFrames)
                check(eventMs - progress <= 3_500L) { "连续播放不再出帧" }
                if (state.frames.submittedFrames > last.frames.submittedFrames) progress = eventMs
                last = state
                return state
            }

            // 主线程交付诊断时记录设备 elapsedRealtime。不要把 PixelCopy、adb 或队列等待误作帧间隔。
            while (eventMs - readyMs < warmup * 1_000L) next()
            val baseline = last
            val start = eventMs
            report("WINDOW ${backend.name} $start")
            var maxSkew: Long? = null
            var samples = 0
            var nextLog = 60_000L
            val duration = seconds * 1_000L
            while (eventMs - start < duration) {
                val state = next()
                val elapsed = eventMs - start
                state.media.skewMs?.let { maxSkew = maxOf(maxSkew ?: 0, abs(it)) }
                samples++
                if (elapsed >= nextLog || elapsed >= duration) {
                    activity.confirmSurfaceFrame()
                    val submits = state.frames.submittedFrames - baseline.frames.submittedFrames
                    val drops = checkNotNull(state.media.droppedFrames) - checkNotNull(baseline.media.droppedFrames)
                    val skew = maxSkew?.let { "${it}ms" } ?: "未知"
                    report("$backend ${elapsed}ms 采样 $samples 提交 $submits 丢帧 $drops 调度差绝对峰值 $skew")
                    nextLog += 60_000L
                }
            }
            val submitted = last.frames.submittedFrames - baseline.frames.submittedFrames
            val dropped = checkNotNull(last.media.droppedFrames) - checkNotNull(baseline.media.droppedFrames)
            val custom = backend != Backend.MEDIA3
            assertTrue(last.receivedBytes > baseline.receivedBytes)
            assertTrue(submitted > 0)
            if (custom) assertNotNull(maxSkew) else assertNull(maxSkew)
            result.put("warmup_ms", start - readyMs).put("start_ms", start).put("end_ms", eventMs)
                .put("elapsed_ms", eventMs - start).put("samples", samples)
                .put("submitted", submitted).put("submitted_per_s", submitted * 1_000.0 / (eventMs - start))
                .put("max_abs_skew_ms", maxSkew ?: JSONObject.NULL)
                .put("late_drops", if (custom) dropped else JSONObject.NULL)
                .put("late_drop_ratio", if (custom) dropped.toDouble() / (submitted + dropped) else JSONObject.NULL)
                .put("decoder_drops", if (custom) JSONObject.NULL else dropped)
            // 以两次输出计数快照之间实际经过的媒体范围 (start, end] 计数。
            // Media3 的帧元数据回调不是同一个输出边界，保留未知。
            val timeline = ticket.timeline.takeIf { custom }
            val firstPts = timeline?.let { checkNotNull(baseline.media.processedVideoPtsUs) }
            val lastPts = timeline?.let { checkNotNull(last.media.processedVideoPtsUs) }
            val firstIndex = timeline?.frameIndex(checkNotNull(firstPts))
            val lastIndex = timeline?.frameIndex(checkNotNull(lastPts))
            val expected = if (custom) checkNotNull(lastIndex) - checkNotNull(firstIndex) else null
            if (expected != null) check(expected >= submitted + dropped) { "视频输出计数超过样本帧数" }
            result.put("cycle_ms", timeline?.cycleMs ?: JSONObject.NULL)
                .put("frames_per_cycle", timeline?.framesPerCycle ?: JSONObject.NULL)
                .put("start_pts_us", firstPts ?: JSONObject.NULL)
                .put("end_pts_us", lastPts ?: JSONObject.NULL)
                .put("start_frame_index", firstIndex ?: JSONObject.NULL)
                .put("end_frame_index", lastIndex ?: JSONObject.NULL)
                .put("expected_frames", expected ?: JSONObject.NULL)
                .put("late_drop_expected_ratio", expected?.let { dropped.toDouble() / it } ?: JSONObject.NULL)
        }
        // run 已经等待 IDLE，核实唯一读流句柄归还后才输出成功记录。
        result.put("opened", ticket.opened.get()).put("released", ticket.released.get())
        report("METRICS $result")
    }

    @Test fun audioLeadsAndLateVideoIsDropped() {
        val ticket = replay(FlvReplay.Fault.DELAY_VIDEO)
        run(ticket, Backend.MEDIA_CODEC, 1, ticket.opened, ticket.released) {
            val first = playing(1, Backend.MEDIA_CODEC)
            val late = await {
                check(it.attempt == 1 && it.phase != Phase.RECOVERING)
                checkNotNull(it.media.droppedFrames) > checkNotNull(first.media.droppedFrames)
            }
            val restored = await {
                check(it.attempt == 1 && it.phase != Phase.RECOVERING)
                it.phase == Phase.PLAYING && it.frames.submittedFrames > late.frames.submittedFrames + 30
            }
            assertEquals(first.session, restored.session)
            assertEquals(Backend.MEDIA_CODEC, restored.media.backend)
            assertEquals(0L, restored.media.timestampJumps)
            assertTrue(checkNotNull(restored.media.droppedFrames) >= checkNotNull(late.media.droppedFrames))
            activity.confirmSurfaceFrame()
            report("补发迟到视频后继续出画，迟到丢帧 ${restored.media.droppedFrames}")
        }
    }

    private fun recover(
        from: Backend, to: Backend, jump: Boolean = false, eof: Boolean = false,
        disconnect: FlvReplay? = null, offline: Boolean = false,
    ) {
        val first = playing(1, from)
        disconnect?.confirmPlayback()
        val start = SystemClock.elapsedRealtime()
        val retry = await {
            check(it.attempt == 1)
            it.phase == Phase.RECOVERING
        }
        assertEquals(first.session, retry.session)
        assertEquals(if (jump) 1L else 0L, retry.media.timestampJumps)
        if (eof) {
            // 12 秒有限输入应播放到尾部，不能在读到最后一批压缩数据时立即掐断输出。
            assertTrue(SystemClock.elapsedRealtime() - start > 8_000L)
            assertTrue(retry.frames.submittedFrames > first.frames.submittedFrames + 60)
        }
        if (offline) {
            assertEquals("等待网络恢复", retry.message)
            assertNull("无网时发生了计时重试", events.poll(2, TimeUnit.SECONDS))
            assertEquals(1, checkNotNull(disconnect).opened.get())
            assertEquals(1, disconnect.released.get())
            // 使用设备的真实默认网络服务。每次恢复都要重新监听，不能提前打开第二个句柄。
            fun expectWaitingState(phase: Phase) {
                val state = await {
                    check(it.attempt == 1 && it.session == first.session)
                    it.phase == phase
                }
                assertEquals(retry.recovery, state.recovery)
                if (phase == Phase.RECOVERING) assertEquals("等待网络恢复", state.message)
                assertEquals(1, disconnect.opened.get())
            }
            inst.runOnMainSync { player.pause() }
            expectWaitingState(Phase.PAUSED)
            inst.runOnMainSync { player.resume() }
            expectWaitingState(Phase.RECOVERING)
            inst.runOnMainSync { player.background() }
            expectWaitingState(Phase.SUSPENDED)
            inst.runOnMainSync { player.foreground() }
            expectWaitingState(Phase.RECOVERING)
            inst.runOnMainSync { player.detach(activity.video) }
            expectWaitingState(Phase.SUSPENDED)
            inst.runOnMainSync { player.attach(activity.video) }
            expectWaitingState(Phase.RECOVERING)
            assertNull("重新监听后在无网时触发重试", events.poll(1, TimeUnit.SECONDS))
            assertNull(activity.getSystemService(ConnectivityManager::class.java)?.activeNetwork)
            report("断网时暂停、后台与重挂 Surface 后仍在等待，尝试 1，句柄已释放")
            report("已挂起，请在 60 秒内恢复测试设备默认网络")
            await(60_000) { it.phase == Phase.PREPARING && it.attempt == 2 }
            assertNotNull(activity.getSystemService(ConnectivityManager::class.java)?.activeNetwork)
        } else if (!jump) {
            assertEquals("正在重连", retry.message)
        }
        val restored = playing(2, to)
        assertEquals(first.session, restored.session)
        assertEquals(first.sourceIndex, restored.sourceIndex)
        assertEquals(0L, restored.media.timestampJumps)
        val reason = when {
            jump -> "时间戳跳变"
            offline -> "默认网络恢复"
            eof -> "直播读取结束"
            else -> "读流中断"
        }
        report("$reason $from → $to 会话 ${restored.session} 尝试 ${restored.attempt}")
    }

    @Test fun jumpFallsBackToReferenceOutput() {
        val ticket = PlayerMatrixTest.AssetTicket(activity.assets, "flv") { attempt ->
            listOf(if (attempt == 1) "timestamp-jump.flv" else "avc.flv")
        }
        run(ticket, Backend.MEDIA_CODEC, 2, ticket.opened, ticket.released) {
            recover(Backend.MEDIA_CODEC, Backend.MEDIA3, jump = true)
        }
    }

    @Test fun networkErrorAfterFirstFrameRecoversOnTheSameSource() {
        val args = InstrumentationRegistry.getArguments()
        val offline = args.getString("matrixOffline", "false").toBooleanStrict()
        val manager = checkNotNull(activity.getSystemService(ConnectivityManager::class.java))
        assertEquals("设备默认网络状态与 matrixOffline 不符", offline, manager.activeNetwork == null)
        val ticket = replay(FlvReplay.Fault.DISCONNECT)
        run(ticket, backend, 2, ticket.opened, ticket.released) {
            recover(backend, backend, disconnect = ticket, offline = offline)
        }
    }

    @Test fun finiteLiveInputDrainsThenReopensUnlikeAnEndlessReplay() {
        val ticket = PlayerMatrixTest.AssetTicket(activity.assets, listOf("avc.flv"), "flv")
        run(ticket, backend, 2, ticket.opened, ticket.released) { recover(backend, backend, eof = true) }
    }
}
