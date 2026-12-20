package org.simplelive.danmaku

import android.content.Intent
import android.graphics.Color
import android.os.Process
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.SurfaceView
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import androidx.test.platform.app.InstrumentationRegistry
import org.simplelive.player.Backend
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackState
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.createOverlayLayout
import uniffi.simple_live_ffi.overlaySamples
import java.util.concurrent.Callable
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit

/** 仅显式选择 scenarios 时执行。复用同一块 Surface 和画布，每段从头播放本地样本。 */
internal class ScenarioBenchmark {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var stage: FrameLayout
    private lateinit var video: SurfaceView
    private lateinit var overlay: DanmakuView
    private val seed = 42L
    private val rate = 20
    private val blocked = listOf("晚")

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask(Callable { block() })
        inst.runOnMainSync(task)
        return task.get()
    }

    fun run(rounds: Int, seconds: Int) {
        require(rounds in 1..10 && seconds in 3..15)
        val expected = (0 until seconds * rate step 64).sumOf { first ->
            overlaySamples(seed, first.toLong(), minOf(64, seconds * rate - first))
                .count { blocked.single() in it.text }
        }
        check(expected in 1 until seconds * rate)
        val intent = Intent(inst.targetContext, OverlayTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = inst.startActivitySync(intent) as OverlayTestActivity
        try {
            ui {
                activity.window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                stage = FrameLayout(activity)
                video = SurfaceView(activity)
                overlay = activity.overlay
                activity.setContentView(stage)
                stage.addView(video)
                stage.addView(overlay)
            }
            repeat(rounds) { round ->
                repeat(6) { slot ->
                    measure(2 + (slot + 2 * round) % 6, round + 1, seconds, expected.toLong())
                }
            }
        } finally {
            ui { activity.finish() }
        }
    }

    private class Playback(val backend: Backend) {
        val ready = CountDownLatch(1)
        var latest = PlaybackState()
        var callbacks = 0
        var interrupted = false

        fun update(state: PlaybackState) {
            latest = state
            callbacks++
            val started = state.phase == Phase.PLAYING && state.frames.firstCallbackMs != null
            if (state.session > 1 || state.attempt > 1 || state.phase == Phase.FAILED ||
                (started && state.media.backend != backend) || (ready.count == 0L && !started)
            ) interrupted = true
            if (started || interrupted) ready.countDown()
        }

        fun snapshot(): PlaybackState {
            check(!interrupted && latest.phase == Phase.PLAYING && latest.media.backend == backend &&
                latest.session == 1L && latest.attempt == 1 && !latest.audioOnly) {
                "$backend 播放中断或后端不符"
            }
            return latest
        }
    }

    private class Probe : ReplayProbe {
        val done = CountDownLatch(1)
        var messages = 0L
        var batches = 0
        var deliveries = 0
        var draws = 0
        var peak = 0
        var filtered = 0L
        var chatRows = 0
        var chatBatches = 0
        var chatPeak = 0

        override fun input(total: Long, cacheBytes: Int) { messages = total; batches++ }
        override fun delivered(waitMs: Long) { deliveries++ }
        override fun drawn(intervalMs: Long, visible: Int) { draws++; peak = maxOf(peak, visible) }
        override fun finished() = done.countDown()
    }

    /** 与 OverlaySession.replay 共享时序和按序号取样。B4 在仪器线程过滤，不测字，不投递轨迹。 */
    private fun filterOnly(config: OverlayConfig, seconds: Int, probe: Probe) {
        val schedule = ReplaySchedule(rate, seconds)
        val start = SystemClock.uptimeMillis()
        checkNotNull(createOverlayLayout(config)).use { engine ->
            while (!schedule.finished(probe.messages)) {
                val elapsed = SystemClock.uptimeMillis() - start
                val delay = schedule.delayMs(probe.messages, elapsed)
                if (delay > 0) {
                    SystemClock.sleep(delay.coerceAtLeast(40))
                    continue
                }
                val items = overlaySamples(seed, probe.messages, schedule.due(probe.messages, elapsed))
                val id = probe.batches + 1L
                val passed = checkNotNull(engine.prepare(id, elapsed, items))
                // 契约要求 place 结束批次。未测量的位置为 0，不能把跳过的宽度算作屏蔽。
                val frame = checkNotNull(engine.place(id, elapsed, List(items.size) { 0f }))
                probe.filtered += items.size - passed.size
                probe.input(probe.messages + items.size, 0)
                check(frame.added.isEmpty() && frame.blocked == probe.filtered && frame.received == probe.messages)
            }
        }
        probe.finished()
    }

    /** B6 增量添加普通聊天，达到八行后只复用最旧的一行，不改变视频和弹幕视口。 */
    private fun addChat(probe: Probe): LinearLayout {
        val column = LinearLayout(stage.context).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(0x99000000.toInt())
        }
        stage.addView(column, FrameLayout.LayoutParams(stage.width / 3, WRAP_CONTENT, Gravity.END or Gravity.CENTER_VERTICAL))
        overlay.setChatListener(ChatOptions(superChats = false, blocked = blocked)) { batch ->
            probe.chatBatches++
            probe.chatRows += batch.size
            for (line in batch) {
                val cell = if (column.childCount == 8) {
                    (column.getChildAt(0) as TextView).also { column.removeViewAt(0) }
                } else TextView(column.context).apply {
                    setSingleLine()
                    ellipsize = TextUtils.TruncateAt.END
                    setTextColor(Color.WHITE)
                    textSize = 16f
                }
                cell.text = line.user + "  " + line.text
                column.addView(cell)
            }
            probe.chatPeak = maxOf(probe.chatPeak, column.childCount)
        }
        return column
    }

    private fun measure(id: Int, round: Int, seconds: Int, expected: Long) {
        val playback = Playback(if (id == 2) Backend.MEDIA3 else Backend.RUST_FLV)
        val probe = Probe()
        val fps = if (id == 7) 24 else 30 // 和 30 FPS 同为最多 100 条可见。
        val player = ui { LivePlayer(stage.context, playback::update) }
        var column: LinearLayout? = null
        var before = 0
        var after = 0
        var start = 0L
        var cpu = 0L
        var main = 0L
        var elapsed = 0L
        var submitted = 0L
        var closeStart = 0L
        var visible = 0
        var scheduled = false
        var complete = false
        val last: PlaybackState
        try {
            ui {
                player.backend(playback.backend)
                player.diagnostics(true)
                player.attach(video)
                player.demo("demo.flv")
            }
            check(playback.ready.await(18, TimeUnit.SECONDS)) { "B$id 未取得视频首帧回调" }
            val filter = ui {
                submitted = playback.snapshot().frames.submittedFrames
                before = playback.callbacks
                val dp = overlay.resources.displayMetrics.density
                val config = OverlayConfig(overlay.width / dp, overlay.height / dp, 22, 50, blocked, emptyList())
                if (id >= 5) overlay.configure(DanmakuStyle(fps = fps, blocked = blocked))
                if (id == 6) column = addChat(probe)
                start = SystemClock.uptimeMillis()
                cpu = Process.getElapsedCpuTime()
                main = SystemClock.currentThreadTimeMillis()
                if (id >= 5) overlay.showTimedReplay(rate, seed, seconds, probe)
                config
            }
            if (id == 4) filterOnly(filter, seconds, probe)
            SystemClock.sleep((start + 1000L * seconds - SystemClock.uptimeMillis()).coerceAtLeast(0))
            if (id >= 4) check(probe.done.await(2, TimeUnit.SECONDS)) { "B$id 未交付完整输入" }
            complete = true
        } finally {
            // 快照与关闭在同一个主线程任务内完成，避免把尚未关闭时的通知计入迟到回调。
            last = ui {
                elapsed = SystemClock.uptimeMillis() - start
                cpu = Process.getElapsedCpuTime() - cpu
                main = SystemClock.currentThreadTimeMillis() - main
                after = playback.callbacks
                visible = overlay.activeCount
                scheduled = overlay.frameScheduled
                try {
                    if (complete && id >= 5) {
                        probe.filtered = overlay.blockedCount
                        check(overlay.stats().contains("收 " + probe.messages + "  "))
                    }
                    if (complete) playback.snapshot() else playback.latest
                } finally {
                    closeStart = SystemClock.uptimeMillis()
                    overlay.stop()
                    overlay.setChatListener(null)
                    column?.let { stage.removeView(it) }
                    player.close()
                }
            }
        }
        // close 异步释放解码器。等待控制线程退出、主线程过一次屏障后再开下一段。
        val workers = Thread.getAllStackTraces().keys.filter { it.name == "SimpleLive-Player" }
        workers.forEach { it.join(4000) }
        val late = ui {
            check(!overlay.frameScheduled && overlay.activeCount == 0 && stage.childCount == 2)
            playback.callbacks - after
        }
        val closeMs = SystemClock.uptimeMillis() - closeStart
        val delta = last.frames.submittedFrames - submitted
        check(workers.none { it.isAlive } && late == 0) { "B$id 关闭后仍有控制线程或回调" }
        check(delta > 0 && after > before) { "B$id 播放快照没有前进" }
        if (id >= 4) check(probe.messages == rate * seconds.toLong() && probe.filtered == expected)
        if (id >= 5) check(probe.draws > 0 && probe.deliveries > 0 && probe.peak > 0)
        else check(probe.draws == 0 && visible == 0 && !scheduled)
        if (id == 6) check(probe.chatPeak in 1..8 && probe.chatRows > 0)
        report("B$id", "round" to round, "seconds" to seconds, "elapsed_ms" to elapsed,
            "process_cpu_ms" to cpu, "main_cpu_ms" to main, "power_w" to null,
            "backend" to last.media.backend?.name, "decoder" to last.media.videoDecoder,
            "session" to last.session, "attempt" to last.attempt,
            "first_callback_ms" to last.frames.firstCallbackMs,
            "callbacks" to after - before, "submitted_delta" to delta,
            "seed" to seed.takeIf { id >= 4 }, "rate" to rate.takeIf { id >= 4 },
            "fps" to fps.takeIf { id >= 5 }, "messages" to probe.messages, "batches" to probe.batches,
            "blocked" to probe.filtered, "deliveries" to probe.deliveries,
            "draws" to probe.draws, "visible_peak" to probe.peak, "visible_end" to visible,
            "scheduled_end" to scheduled, "chat_rows" to probe.chatRows,
            "chat_batches" to probe.chatBatches, "chat_peak" to probe.chatPeak,
            "closed" to true, "close_ms" to closeMs, "callbacks_after_close" to late)
    }
}
