package org.simplelive.tv

import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.ReplayWindow
import org.simplelive.player.Backend
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

@RunWith(AndroidJUnit4::class)
class DanmakuLabTest {
    private val inst = InstrumentationRegistry.getInstrumentation()

    private fun children(root: View): Sequence<View> = sequence {
        yield(root)
        if (root is ViewGroup) for (i in 0 until root.childCount) yieldAll(children(root.getChildAt(i)))
    }

    /** 只在显式选中时打印合成输入的计数。播放器详情用于校验实际后端，不写入报告。 */
    private fun record(lab: DanmakuLabActivity, backend: Backend?, title: String) {
        val limit = SystemClock.elapsedRealtime() + 45_000
        while (SystemClock.elapsedRealtime() < limit) {
            var row: String? = null
            inst.runOnMainSync {
                val labels = children(lab.window.decorView).filterIsInstance<TextView>().map { it.text.toString() }
                val time = labels.firstOrNull { it.startsWith("已完成") } ?: return@runOnMainSync
                val report = labels.single { it.startsWith("输入 ") }
                if (backend != null) {
                    assertEquals("播放器发生回退", backend, lab.actualBackend)
                    assertTrue("播放尝试中断", lab.uninterrupted)
                }
                val counts = report.lineSequence().take(3).joinToString("  ")
                assertTrue("输入 1120 " in counts)
                assertTrue("收 1120 " in counts)
                assertTrue("弹幕 0 " in counts)
                assertTrue("帧回调 0" in counts)
                row = "$title  $time  $counts"
            }
            if (row != null) {
                inst.sendStatus(0, Bundle().apply { putString("stream", "\nSLREPLAY $row\n") })
                return
            }
            SystemClock.sleep(100)
        }
        error("定时回放没有完成 $backend")
    }

    private fun click(lab: DanmakuLabActivity, vararg labels: String) = inst.runOnMainSync {
        for (label in labels) {
            val buttons = children(lab.window.decorView).filterIsInstance<TextView>()
            assertTrue(buttons.single { it.text.toString() == label }.performClick())
        }
    }

    private class Trial(val window: ReplayWindow, val backend: Backend?, val uninterrupted: Boolean)

    /** 同一段本地 FLV、相同种子和时长。窗口结束时取样，避免把自然离场计入绘制组。 */
    private fun compare(lab: DanmakuLabActivity) {
        val samples = LinkedBlockingQueue<Trial>()
        inst.runOnMainSync {
            lab.onInputWindow = { window -> samples.add(Trial(window, lab.actualBackend, lab.uninterrupted)) }
        }
        fun measure(group: String, fps: Int, filtered: Boolean, vararg controls: String) {
            click(lab, *controls)
            val trial = checkNotNull(samples.poll(35, TimeUnit.SECONDS)) { "$group 未取得完整输入" }
            assertEquals("播放器发生回退", Backend.RUST_FLV, trial.backend)
            assertTrue("播放尝试中断", trial.uninterrupted)
            val w = trial.window
            assertEquals(42L, w.seed)
            assertEquals(20, w.rate)
            assertEquals(12, w.seconds)
            assertEquals(fps, w.fps)
            assertTrue(w.elapsedMs >= w.seconds * 1000L)
            assertEquals(240L, w.input)
            assertTrue("收 240 " in w.layoutCounts)
            if (filtered) {
                assertEquals(240L, w.blocked)
                assertEquals(0L, w.frameIntervals)
                assertEquals(0L, w.deliveries)
                assertEquals(0, w.visiblePeak)
                assertFalse(w.scheduled)
            } else {
                assertEquals(0L, w.blocked)
                assertTrue(w.frameIntervals > 0 && w.deliveries > 0 && w.visiblePeak > 0)
            }
            val row = "SLWINDOW $group RustFLV seed=${w.seed} rate=${w.rate} fps=${w.fps} " +
                "elapsed_ms=${w.elapsedMs} process_cpu_ms=${w.processCpuMs} main_cpu_ms=${w.mainCpuMs} " +
                "visible=${w.visible} scheduled=${w.scheduled}  ${w.summary}  ${w.layoutCounts}"
            inst.sendStatus(0, Bundle().apply { putString("stream", "\n$row\n") })
        }
        try {
            measure("B4-filter-all", 30, true, "定速 · 持续", "不过滤")
            measure("B5-canvas", 30, false, "过滤全部")
            measure("B7-canvas", 60, false, "帧率 30")
            measure("B7-canvas", 20, false, "帧率 60")
        } finally {
            inst.runOnMainSync { lab.onInputWindow = null }
        }
    }

    @Test fun flvAndReplayShareOneStageAndStopTogether() {
        val intent = Intent(inst.targetContext, DanmakuLabActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val lab = inst.startActivitySync(intent) as DanmakuLabActivity
        fun views() = children(lab.window.decorView)
        fun awaitPlaying(backend: Backend) {
            val limit = SystemClock.elapsedRealtime() + 18_000
            while (SystemClock.elapsedRealtime() < limit) {
                var ready = false
                inst.runOnMainSync {
                    val screen = views().filterIsInstance<SurfaceView>().singleOrNull()
                    val canvas = views().filterIsInstance<DanmakuView>().single()
                    val report = views().filterIsInstance<TextView>().firstOrNull { "帧 P95" in it.text }?.text
                    ready = screen != null && screen.holder.surface.isValid &&
                        screen.parent === canvas.parent && (canvas.parent as View).keepScreenOn &&
                        report != null && "可见峰值 0 " !in report
                    if (ready) assertEquals("播放器发生回退", backend, lab.actualBackend)
                }
                if (ready) return
                SystemClock.sleep(100)
            }
            error("本地回放没有同时显示 $backend 和弹幕")
        }
        try {
            inst.waitForIdleSync()
            click(lab, "无视频")
            awaitPlaying(Backend.MEDIA3)
            click(lab, "Media3 · FLV")
            awaitPlaying(Backend.MEDIA_CODEC)
            click(lab, "MediaCodec · FLV")
            awaitPlaying(Backend.RUST_FLV)
            click(lab, "停止")
            inst.runOnMainSync {
                assertFalse(views().any { it is SurfaceView })
                val canvas = views().filterIsInstance<DanmakuView>().single()
                assertFalse((canvas.parent as View).keepScreenOn)
                assertTrue(canvas.stats().startsWith("弹幕 0 "))
                assertTrue("帧回调 0" in canvas.stats())
            }
            val args = InstrumentationRegistry.getArguments()
            if (args.getString("replayReport") == "true") {
                click(lab, "RustFLV", "压力序列 · 12 秒")
                record(lab, null, "无视频")
                click(lab, "无视频")
                record(lab, Backend.MEDIA3, "Media3")
                click(lab, "Media3 · FLV")
                record(lab, Backend.MEDIA_CODEC, "MediaCodec")
                click(lab, "MediaCodec · FLV")
                record(lab, Backend.RUST_FLV, "RustFLV")
            }
            if (args.getString("replayCompare") == "true") compare(lab)
        } finally {
            inst.runOnMainSync { lab.finish() }
        }
    }
}
