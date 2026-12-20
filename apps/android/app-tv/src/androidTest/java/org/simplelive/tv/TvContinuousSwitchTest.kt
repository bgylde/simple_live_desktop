package org.simplelive.tv

import android.graphics.Bitmap
import android.media.AudioTrack
import android.media.MediaCodec
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.PixelCopy
import android.view.SurfaceView
import androidx.annotation.OptIn
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.ExoPlayer
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.RequestSlot
import org.simplelive.player.Backend
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import uniffi.simple_live_ffi.ChatListConfig
import uniffi.simple_live_ffi.ChatReader
import uniffi.simple_live_ffi.ChatUpdate
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.QualityInfo
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.SourceInfo
import uniffi.simple_live_ffi.StreamReader

/** 只替换站点与网络输入。始终在同一个观看页按键切台，不用重新进房代替切换。 */
@RunWith(AndroidJUnit4::class)
@OptIn(UnstableApi::class)
internal class TvContinuousSwitchTest : TvPlaybackScenario() {
    private val main = Handler(Looper.getMainLooper())
    private val rooms = (1..3).map { RoomInfo("huya", "$it", "合成频道 $it", "测试 $it", "", "", 0, true) }
    private val opens = AtomicInteger()
    private val lastOutput = AtomicReference<Output?>()
    private val overlapping = AtomicBoolean()
    private var releasedDecoders = 0

    private inner class Ticket(private val bytes: ByteArray) : PlaybackTicket(NoHandle) {
        val readers = AtomicInteger()
        val cancelled = AtomicInteger()
        val released = AtomicInteger()
        val chats = AtomicInteger()
        val chatClosed = AtomicInteger()
        val closed = AtomicBoolean()

        override fun reader(index: Int): StreamReader {
            check(!closed.get() && index == 0)
            // 在新一台首次取流时就检查旧输出。只在下一台出画后检查会漏过短时重叠。
            if (lastOutput.get()?.audioReleased?.invoke() == false) overlapping.set(true)
            readers.incrementAndGet()
            return object : StreamReader(NoHandle) {
                private var offset = 0
                private val stopped = AtomicBoolean()
                private val cancelledSignal = CountDownLatch(1)
                override fun open() = "flv"
                override fun failureDetail(): String? = null
                override fun read(maxBytes: Int): ByteArray {
                    if (stopped.get()) throw LiveException.Cancelled()
                    // Media3 可能很快预读完整个样本。模拟仍在等待下一包的直播，必须由切台取消。
                    if (offset == bytes.size) {
                        if (!cancelledSignal.await(25, TimeUnit.SECONDS)) throw LiveException.Timeout()
                        throw LiveException.Cancelled()
                    }
                    val end = minOf(bytes.size, offset + maxBytes)
                    return bytes.copyOfRange(offset, end).also { offset = end }
                }
                override fun cancel() {
                    if (stopped.compareAndSet(false, true)) cancelled.incrementAndGet()
                    cancelledSignal.countDown()
                }
                override fun close() {
                    super.close()
                    released.incrementAndGet()
                }
            }
        }

        override fun chat(): ChatReader {
            check(!closed.get())
            chats.incrementAndGet()
            return object : ChatReader(NoHandle) {
                private val stopped = CountDownLatch(1)
                override fun configureList(config: ChatListConfig) {}
                override fun androidDouyu() = null
                override fun nextUpdate(): ChatUpdate {
                    stopped.await()
                    throw LiveException.Cancelled()
                }
                override fun cancel() = stopped.countDown()
                override fun close() {
                    cancel()
                    super.close()
                    chatClosed.incrementAndGet()
                }
            }
        }

        override fun close() {
            closed.set(true)
            super.close()
        }

        fun verifyReturned() {
            check(closed.get()) { "旧台票据未关闭" }
            check(readers.get() == 1 && cancelled.get() == 1 && released.get() == 1) {
                "旧台读取句柄创建 $readers 取消 $cancelled 关闭 $released"
            }
            check(chats.get() == 1 && chatClosed.get() == 1) { "旧台弹幕订阅 $chats 关闭 $chatClosed" }
        }
    }

    // 仅在控制线程读取正在使用的设备。保留旧输出引用至下一台出画，避免只检查最终退出。
    private class Output(val worker: Thread, val audioReleased: () -> Boolean, val verify: () -> Int)

    private fun probe(output: Any, backend: Backend): Output? {
        if (backend == Backend.MEDIA3) {
            val exo = output.field("player") as ExoPlayer
            val counters = listOf(exo.videoDecoderCounters ?: return null, exo.audioDecoderCounters ?: return null)
            counters.forEach {
                it.ensureUpdated()
                if (it.decoderInitCount == 0 || it.renderedOutputBufferCount == 0) return null
            }
            val worker = exo.playbackLooper.thread
            return Output(worker, { !worker.isAlive }) {
                counters.sumOf {
                    it.ensureUpdated()
                    check(it.decoderReleaseCount == it.decoderInitCount) { "旧台解码器未释放" }
                    it.decoderReleaseCount
                }
            }
        }
        val track = output.field("track") as? AudioTrack ?: return null
        if (track.playState != AudioTrack.PLAYSTATE_PLAYING || track.playbackHeadPosition == 0) return null
        val decoders = listOf("audio", "video").map { output.field(it) ?: return null }
        if (decoders.any { it.field("codec") !is MediaCodec }) return null
        val rust = checkNotNull(output.field("input")).field("rust")
        check((rust != null) == (backend == Backend.RUST_FLV))
        return Output(output.field("reader") as Thread, { track.state == AudioTrack.STATE_UNINITIALIZED }) {
            check(track.state == AudioTrack.STATE_UNINITIALIZED) { "旧台音轨未释放" }
            check(decoders.all { it.field("codec") == null }) { "旧台解码器未释放" }
            check(rust?.field("active") == null) { "旧台解封装句柄未释放" }
            decoders.size
        }
    }

    private fun marker(channel: Int): IntArray {
        val bitmap = Bitmap.createBitmap(64, 36, Bitmap.Config.ARGB_8888)
        val copy = LinkedBlockingQueue<Int>(1)
        ui { PixelCopy.request(screen.field("surface") as SurfaceView, bitmap, { copy.offer(it) }, main) }
        check(copy.poll(3, TimeUnit.SECONDS) == PixelCopy.SUCCESS) { "视频图层采样失败" }
        val pixels = IntArray(64 * 36)
        bitmap.getPixels(pixels, 0, 64, 0, 0, 64, 36)
        bitmap.recycle()
        // 仅检查中心标记的内部区域，容许不同 YUV 转换造成的色差。
        for (y in 15..20) for (x in 27..36) {
            val pixel = pixels[y * 64 + x]
            for (component in 0..2) {
                val value = (pixel ushr (16 - 8 * component)) and 255
                check(if (component == channel) value > 180 else value < 75) {
                    "画面标记与频道 ${channel + 1} 不一致"
                }
            }
        }
        return pixels
    }

    private fun verifyClosed(ticket: Ticket, output: Output) {
        output.worker.join(5_000)
        check(!output.worker.isAlive) { "旧台播放线程仍在运行" }
        releasedDecoders += output.verify()
        waitFor("旧台读取句柄或弹幕未关闭") { ticket.released.get() > 0 && ticket.chatClosed.get() > 0 }
        ticket.verifyReturned()
    }

    @Test fun continuousSwitchesKeepOnlyCurrentChannel() {
        val args = InstrumentationRegistry.getArguments()
        val requested = args.getString("tvSwitches")
        assumeTrue("使用 tvSwitches=100 启用同一观看页连续切台", requested != null)
        requirePixelCopy()
        val switches = checkNotNull(requested).toInt()
        require(switches in 1..100)
        val backend = when (args.getString("tvFlvBackend", "Media3")) {
            "Media3" -> Backend.MEDIA3
            "MediaCodec" -> Backend.MEDIA_CODEC
            "RustFLV" -> Backend.RUST_FLV
            else -> error("无效后端")
        }
        val samples = rooms.indices.map { inst.context.assets.open("switch-$it.flv").use { input -> input.readBytes() } }
        val requests = RequestSlot {
            object : SiteRequest(NoHandle) {
                override fun openRoom(site: String, id: String): RoomEntry {
                    val index = rooms.indexOfFirst { it.id == id && it.site == site }
                    opens.incrementAndGet()
                    return RoomEntry(rooms[index], listOf(QualityInfo("source", "原画")),
                        listOf(SourceInfo("合成", false)), Ticket(samples[index]))
                }
                override fun cancel() {}
            }
        }
        launch(rooms.first(), requests, rooms, backend)
        val player = ui { screen.field("player") as LivePlayer }
        val control = player.field("control") as Handler
        var channel = 0
        var previous: Pair<Ticket, Output>? = null
        for (number in 0..switches) {
            if (number > 0) {
                val down = ((number - 1) / 5) % 2 == 0
                channel = Math.floorMod(channel + if (down) 1 else -1, rooms.size)
                key(if (down) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP)
            }
            val session = number + 1L
            waitFor("第 $number 次切台未出画", 18_000) {
                val state = state()
                check(state.session <= session && state.phase != Phase.FAILED) { "播放失败或重复切台" }
                state.session == session && state.phase == Phase.PLAYING && state.frames.firstCallbackMs != null &&
                    ui { screen.keepScreenOn && screen.field("phase") == Phase.PLAYING }
            }
            val ticket = ui {
                check(entry().room == rooms[channel] && screen.field("player") === player)
                entry().ticket as Ticket
            }
            previous?.let { (old, output) -> verifyClosed(old, output) }
            check(!overlapping.get()) { "新开第 $session 个会话时旧台音频输出仍在运行" }
            var active: Output? = null
            waitFor("频道 ${channel + 1} 未输出音视频或未订阅弹幕") {
                val task = FutureTask { probe(checkNotNull(player.field("output")), backend) }
                check(control.post(task))
                active = task.get(3, TimeUnit.SECONDS)
                active != null && ticket.chats.get() == 1
            }
            val before = marker(channel)
            // Media3 可能先呈现首帧，再等起播水位。等待期间每次取样仍须属于新台。
            val deadline = SystemClock.elapsedRealtime() + 2_500
            while (true) {
                SystemClock.sleep(180)
                val after = marker(channel)
                if (before.indices.count { before[it] != after[it] } > 8) break
                check(SystemClock.elapsedRealtime() < deadline) { "频道 ${channel + 1} 画面停止" }
            }
            val now = state()
            check(now.session == session && now.attempt == 1 && now.media.backend == backend)
            check(opens.get() == session.toInt() && !ticket.closed.get() && ticket.chatClosed.get() == 0)
            previous = ticket to checkNotNull(active)
            lastOutput.set(active)
            if (number % 10 == 0 || number == switches) {
                inst.sendStatus(0, Bundle().apply {
                    putString("stream", "\nTVSWITCH $number $backend 频道 ${channel + 1} 会话 $session 已释放解码器 $releasedDecoders\n")
                })
            }
        }
        ui { screen.close() }
        control.awaitPlayerShutdown()
        checkNotNull(previous).let { (ticket, output) -> verifyClosed(ticket, output) }
        lastOutput.set(null)
        check(releasedDecoders >= (switches + 1) * 2)
        inst.sendStatus(0, Bundle().apply {
            putString("stream", "\nTVSWITCH 结束，切台 $switches 次，归还 ${opens.get()} 份票据，释放 $releasedDecoders 个解码器\n")
        })
    }
}
