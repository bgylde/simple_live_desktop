package org.simplelive.danmaku

import android.content.Intent
import android.os.Build
import android.os.Bundle
import android.os.Debug
import android.os.Process
import android.os.SystemClock
import android.view.SurfaceView
import android.widget.FrameLayout
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.sun.jna.Library
import com.sun.jna.Native
import org.json.JSONObject
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.createOverlayLayout
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.ceil

internal interface Probe : Library {
    fun baseline(count: Int, step: Int): Long
    fun positions(version: Int, count: Int, frame: Int, dst: ByteBuffer, capacity: Int): Int
}

internal interface Contract : Library {
    fun ffi_simple_live_ffi_uniffi_contract_version(): Int
}

internal fun report(name: String, vararg fields: Pair<String, Any?>) {
    val value = JSONObject().put("name", name)
    for ((key, field) in fields) value.put(key, field ?: JSONObject.NULL)
    InstrumentationRegistry.getInstrumentation().sendStatus(0, Bundle().apply {
        putString("stream", "\nSLBENCH $value\n")
    })
}

/** 仅由 benchmarks/android/fixture.gradle 加入独立测试 APK。 */
@RunWith(AndroidJUnit4::class)
class OverlayBenchmark {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val options = InstrumentationRegistry.getArguments()
    private val probe = Native.load("overlay_fixture", Probe::class.java)
    private val repeats = options.getString("repeats", "100").toInt().coerceIn(10, 1000)
    private val config = OverlayConfig(960f, 4096f, 20, 100, emptyList(), emptyList())
    private fun now() = SystemClock.elapsedRealtimeNanos()
    private fun ui(block: () -> Unit) = instrumentation.runOnMainSync(block)
    private fun stat(name: String) = Debug.getRuntimeStat("art.gc.$name")?.toLongOrNull()

    private fun stats(series: LongArray): JSONObject {
        series.sort()
        val result = JSONObject().put("n", series.size)
        for (p in listOf(50, 95, 99)) {
            result.put("p$p", series[ceil(series.size * p / 100.0).toInt() - 1])
        }
        return result
    }

    @Test fun measure() {
        val display = instrumentation.targetContext.resources.displayMetrics
        report("device", "sdk" to Build.VERSION.SDK_INT, "model" to Build.MODEL,
            "abi" to Build.SUPPORTED_ABIS.first(), "width" to display.widthPixels,
            "height" to display.heightPixels, "native" to "release", "android" to "debug")
        val group = options.getString("group", "all")
        if (group == "scenarios") {
            ScenarioBenchmark().run(
                options.getString("rounds", "3").toInt(),
                options.getString("seconds", "3").toInt(),
            )
            return
        }
        if (group != "playback") {
            val contract = Native.load("simple_live_ffi", Contract::class.java)
            repeat(20) { check(contract.ffi_simple_live_ffi_uniffi_contract_version() == 30) }
            val empty = LongArray(repeats) {
                val start = now()
                val version = contract.ffi_simple_live_ffi_uniffi_contract_version()
                val elapsed = now() - start
                check(version == 30)
                elapsed
            }
            report("F0/contract", "ns" to stats(empty))
            for (count in listOf(1, 20, 64)) {
                val expected = messages(count, 1, "single")
                check(expected == messages(count, count, "batch"))
            }
            for (count in listOf(40, 100, 200)) {
                val expected = frames(count, "snapshot")
                check(expected == frames(count, "increment"))
                check(expected == frames(count, "reuse"))
            }
        }
        if (group != "bridge") playback()
    }

    private fun messages(count: Int, step: Int, id: String): Int {
        val nativeNs = LongArray(repeats)
        val wallNs = LongArray(repeats)
        val cpuNs = LongArray(repeats)
        var checksum = 0
        var gcStart: Long? = null
        var allocated: Long? = null
        for (trial in -20 until repeats) {
            if (trial == 0) {
                gcStart = stat("gc-count")
                allocated = stat("bytes-allocated")
            }
            val baseline = probe.baseline(count, step)
            check(baseline >= 0)
            checkNotNull(createOverlayLayout(config)).use { engine ->
                val cpu = Debug.threadCpuTimeNanos()
                val start = now()
                var sum = 0
                for (first in 0 until count step step) {
                    val items = List(step) { ChatItem("测试消息 🌅 ${first + it}", -1, "top") }
                    val seq = first + 1L
                    val accepted = checkNotNull(engine.prepare(seq, 0, items))
                    val widths = accepted.map { 100f + (first + it) }
                    val frame = checkNotNull(engine.place(seq, 0, widths))
                    for (item in frame.added) {
                        sum += first + item.index + item.fromX.toInt() + item.centerY.toInt() +
                            item.durationMs.toInt()
                    }
                }
                val elapsed = now() - start
                val thread = Debug.threadCpuTimeNanos() - cpu
                check(sum == baseline.toInt() && sum > 0)
                checksum = sum
                if (trial >= 0) {
                    nativeNs[trial] = baseline ushr 32
                    wallNs[trial] = elapsed
                    cpuNs[trial] = thread
                }
            }
        }
        val gc = gcStart?.let { before -> stat("gc-count")?.minus(before) }
        val bytes = allocated?.let { before -> stat("bytes-allocated")?.minus(before) }
        report("F1/$id", "count" to count, "calls" to 2 * count / step,
            "f0_rust_ns" to stats(nativeNs), "wall_ns" to stats(wallNs),
            "thread_cpu_ns" to stats(cpuNs), "gc_delta" to gc, "art_allocated_bytes" to bytes,
            "checksum" to checksum)
        return checksum
    }

    private fun frames(count: Int, mode: String): Long {
        val size = count * 24
        fun buffer() = ByteBuffer.allocateDirect(size).order(ByteOrder.nativeOrder())
        var data = buffer()
        check(probe.positions(0, count, 0, data, size) == -1)
        check(probe.positions(1, count, 0, data, size - 1) == -1)
        val cycles = ceil(repeats / 30.0).toInt()
        val points = cycles * 30
        val prepare = LongArray(points)
        val wait = LongArray(points)
        val consume = LongArray(points)
        val total = LongArray(points)
        var checksum = 0L
        var calls = 0
        for (i in -30 until points) {
            val frame = Math.floorMod(i, 30)
            val start = now()
            if (mode == "snapshot") data = buffer()
            val increment = mode == "increment"
            if (!increment || frame == 0) {
                check(probe.positions(1, count, if (increment) -1 else frame, data, data.capacity()) == size)
                if (i >= 0) calls++
            }
            val queued = now()
            ui {
                val arrived = now()
                var sum = 0L
                for (index in 0 until count) {
                    val p = index * 24
                    val x0 = data.getFloat(p + 4)
                    val x = if (increment) x0 + (data.getFloat(p + 8) - x0) * (frame / 30f) else x0
                    sum += data.getInt(p) + x.toInt() + data.getFloat(p + 12).toInt() +
                        data.getFloat(p + 16).toInt() + data.getInt(p + 20)
                }
                val end = now()
                if (i >= 0) {
                    prepare[i] = queued - start
                    wait[i] = arrived - queued
                    consume[i] = end - arrived
                    total[i] = end - start
                    checksum += sum
                }
            }
        }
        report("F2/$mode", "count" to count, "calls_per_30_frames" to calls / cycles,
            "bytes_per_30_frames" to size * calls / cycles, "prepare_ns" to stats(prepare),
            "queue_ns" to stats(wait), "ui_ns" to stats(consume), "total_ns" to stats(total),
            "checksum" to checksum)
        return checksum
    }

    private fun playback() {
        val idle = options.getString("idle", "300").toInt().coerceIn(10, 600)
        val ready = CountDownLatch(1)
        val callbacks = AtomicInteger()
        val phase = AtomicReference(Phase.IDLE)
        val intent = Intent(instrumentation.targetContext, OverlayTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val activity = instrumentation.startActivitySync(intent) as OverlayTestActivity
        val overlay = activity.overlay
        val player = LivePlayer(activity) {
            phase.set(it.phase)
            callbacks.incrementAndGet()
            if (it.phase == Phase.PLAYING && it.videoAspect > 0f) ready.countDown()
        }
        try {
            ui {
                val video = SurfaceView(activity)
                val stage = FrameLayout(activity)
                activity.setContentView(stage)
                stage.addView(video)
                stage.addView(overlay)
                player.attach(video)
                player.demo()
            }
            check(ready.await(18, TimeUnit.SECONDS))
            for (enabled in listOf(false, true, false)) {
                ui {
                    player.diagnostics(enabled)
                    if (enabled) overlay.showDemo(20, 42L) else overlay.stop()
                }
                SystemClock.sleep(500)
                val before = callbacks.get()
                val cpu = Process.getElapsedCpuTime()
                val start = now()
                SystemClock.sleep(3000)
                val elapsed = now() - start
                val delta = Process.getElapsedCpuTime() - cpu
                var active = 0
                var scheduled = false
                ui {
                    active = overlay.activeCount
                    scheduled = overlay.frameScheduled
                }
                check(phase.get() == Phase.PLAYING)
                check(enabled == (active > 0))
                report("F3/playback", "enabled" to enabled, "elapsed_ns" to elapsed,
                    "process_cpu_ms" to delta, "callbacks" to callbacks.get() - before,
                    "visible" to active, "scheduled" to scheduled)
            }
        } finally {
            ui {
                overlay.stop()
                player.close()
                activity.finish()
            }
        }
        SystemClock.sleep(1000)
        val cpu = Process.getElapsedCpuTime()
        val before = callbacks.get()
        val start = now()
        SystemClock.sleep(idle * 1000L)
        val elapsed = now() - start
        val delta = Process.getElapsedCpuTime() - cpu
        val alive = Thread.getAllStackTraces().keys.count { it.isAlive && it.name.startsWith("SimpleLive-") }
        ui { check(!overlay.frameScheduled && overlay.activeCount == 0) }
        report("F3/idle", "elapsed_ns" to elapsed, "process_cpu_ms" to delta,
            "callbacks" to callbacks.get() - before, "simplelive_threads_end" to alive,
            "thread_wakeups" to null, "power_w" to null)
    }
}
