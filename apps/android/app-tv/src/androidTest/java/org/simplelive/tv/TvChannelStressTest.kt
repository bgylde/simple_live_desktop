package org.simplelive.tv

import android.content.Intent
import android.content.pm.ApplicationInfo
import android.graphics.Bitmap
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.ParcelFileDescriptor
import android.os.PowerManager
import android.os.SystemClock
import android.view.KeyEvent
import android.view.PixelCopy
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.core.widget.doAfterTextChanged
import androidx.recyclerview.widget.RecyclerView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.runner.lifecycle.ActivityLifecycleMonitorRegistry
import androidx.test.runner.lifecycle.Stage
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith

/** 可选长测，只进入 debug 本地频道。系统休眠还须显式传入 tvStandby=true。 */
@RunWith(AndroidJUnit4::class)
class TvChannelStressTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val main = Handler(Looper.getMainLooper())
    private lateinit var host: MainActivity
    private val error = AtomicReference<String?>()
    // Surface 尚未生成时可能先报告尝试 0。必须随后收到明确封装和真实首帧。
    private val header = Regex("""^会话 (\d+) · 尝试 (\d+)(?: +(Media3|MediaCodec|RustFLV)(?: +(FLV|flv|HLS))?)?""")
    private var expectedFlv: String? = null
    private val firstFrame = Regex("""回调 \d+ms""")

    private fun <T> ui(block: () -> T): T {
        val task = FutureTask { block() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun await(reason: String, condition: () -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 18_000
        do {
            error.get()?.let { error(it) }
            if (ui(condition)) return
            SystemClock.sleep(45)
        } while (SystemClock.elapsedRealtime() < deadline)
        error(reason)
    }

    private fun views(root: View): Sequence<View> = sequence {
        yield(root)
        if (root is ViewGroup) for (i in 0 until root.childCount) yieldAll(views(root.getChildAt(i)))
    }

    private fun watch() = views(host.window.decorView).filterIsInstance<WatchScreen>().singleOrNull()
    private fun labels(root: View) = views(root).filterIsInstance<TextView>().filter { it.isShown }
    private fun visible(root: View, label: String) = labels(root).any { it.text.toString() == label }

    private fun focused(): Int? {
        val grid = views(host.window.decorView).filterIsInstance<RecyclerView>().singleOrNull() ?: return null
        val card = grid.focusedChild ?: return null
        return (grid.adapter as RoomGrid).currentList.getOrNull(grid.getChildAdapterPosition(card))?.id?.toInt()
    }

    private fun key(code: Int) = inst.sendKeyDownUpSync(code)

    /** 监听每次实际写入屏幕诊断的结果，避免轮询遗漏短暂出现的旧会话。 */
    private inner class Trace(val screen: WatchScreen, var channel: Int, report: TextView) {
        var session = 1
        var attempt = 0
        var ready = false
        var closed = false
        var seen = false

        init {
            update(report.text.toString())
            report.doAfterTextChanged { update(it.toString()) }
        }

        private fun update(text: String) {
            val match = header.find(text)
            if (closed || match == null) {
                error.compareAndSet(null, if (closed) "退出后旧画面仍收到诊断" else "无法识别播放器诊断")
                return
            }
            val (id, number, backend, format) = match.destructured
            val expected = if (channel % 2 == 0) "HLS" else "FLV"
            if (id.toInt() != session || number.toInt() < attempt ||
                (format.isNotEmpty() && !format.equals(expected, ignoreCase = true))
            ) {
                error.compareAndSet(null, "频道 $channel 应为会话 $session $expected，收到 $id/$number $format")
            }
            seen = true
            attempt = number.toInt()
            ready = format.isNotEmpty() && firstFrame.containsMatchIn(text)
            if (ready) {
                val selected = if (expected == "HLS") "Media3" else expectedFlv
                if (selected != null && selected != backend) {
                    error.compareAndSet(null, "频道 $channel 应为 $selected，实际使用 $backend")
                }
            }
        }

        fun expect(id: Int) {
            session++
            channel = id
            attempt = 0
            seen = false
            ready = false
        }
    }

    private fun start(id: Int): Trace {
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("本地频道未启动") {
            watch()?.let { screen -> labels(screen).any { it.text.startsWith("会话 ") } } == true
        }
        return ui {
            val screen = checkNotNull(watch())
            Trace(screen, id, labels(screen).single { it.text.startsWith("会话 ") })
        }
    }

    private fun tune(trace: Trace, steps: Int) {
        val next = Math.floorMod(ui { trace.channel } - 1 + steps, 32) + 1
        val code = if (steps > 0) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP
        val down = SystemClock.uptimeMillis()
        fun inject(action: Int, repeat: Int) {
            inst.sendKeySync(KeyEvent(down, SystemClock.uptimeMillis(), action, code, repeat))
        }
        try {
            repeat(kotlin.math.abs(steps)) { repeat ->
                inject(KeyEvent.ACTION_DOWN, repeat)
                SystemClock.sleep(30)
            }
            await("连发预选频道错误，期望 $next") { visible(trace.screen, "即将切换到　本地频道 $next") }
            ui { trace.expect(next) }
        } finally {
            inject(KeyEvent.ACTION_UP, 0)
        }
        await("松键后没有创建目标会话") { trace.seen }
    }

    private fun pixels(surface: SurfaceView): IntArray {
        val bitmap = Bitmap.createBitmap(64, 36, Bitmap.Config.ARGB_8888)
        val result = LinkedBlockingQueue<Int>()
        ui { PixelCopy.request(surface, bitmap, { result.add(it) }, main) }
        try {
            check(result.poll(3, TimeUnit.SECONDS) == PixelCopy.SUCCESS) { "无法读取视频 Surface" }
            val pixels = IntArray(bitmap.width * bitmap.height)
            bitmap.getPixels(pixels, 0, bitmap.width, 0, 0, bitmap.width, bitmap.height)
            check(pixels.distinct().size > 12) { "未出现合成视频测试图" }
            return pixels
        } finally {
            bitmap.recycle()
        }
    }

    private fun confirm(trace: Trace, afterAttempt: Int = 0) {
        val screen = trace.screen
        await("未收到有效首帧或待机后没有重建输出") {
            host.hasWindowFocus() && screen.keepScreenOn && trace.ready && trace.attempt > afterAttempt &&
                !visible(screen, "正在缓冲") && !visible(screen, "正在连接")
        }
        val surface = ui { views(screen).filterIsInstance<SurfaceView>().single() }
        val before = pixels(surface)
        val deadline = SystemClock.elapsedRealtime() + 2_500
        do {
            SystemClock.sleep(350)
            val after = pixels(surface)
            if (before.indices.count { before[it] != after[it] } > 8) break
            check(SystemClock.elapsedRealtime() < deadline) { "视频没有继续出帧" }
        } while (true)
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await("播放器标题与最终频道不一致") { visible(screen, "本地频道 ${trace.channel}") }
        key(KeyEvent.KEYCODE_BACK)
        await("控制条未收起") { !visible(screen, "本地频道 ${trace.channel}") }
    }

    private fun powerKey(code: Int) {
        val pipe = inst.uiAutomation.executeShellCommand("input keyevent $code")
        ParcelFileDescriptor.AutoCloseInputStream(pipe).use { it.readBytes() }
    }

    private fun standby(trace: Trace, paused: Boolean) {
        val power = checkNotNull(host.getSystemService(PowerManager::class.java))
        check(power.isInteractive) { "开始待机验证前设备应处于唤醒状态" }
        val before = ui { trace.attempt }
        fun toggle(label: String) {
            key(KeyEvent.KEYCODE_DPAD_CENTER)
            await("无法选择 $label") { (host.currentFocus as? TextView)?.text == label }
            key(KeyEvent.KEYCODE_DPAD_CENTER)
        }
        if (paused) {
            toggle("暂停")
            await("未进入主动暂停状态") { visible(trace.screen, "已暂停") }
        }
        try {
            powerKey(KeyEvent.KEYCODE_SLEEP)
            await("系统未实际停止 Activity 或未释放常亮请求") {
                !power.isInteractive && !trace.screen.keepScreenOn &&
                    ActivityLifecycleMonitorRegistry.getInstance().getLifecycleStageOf(host) == Stage.STOPPED
            }
            SystemClock.sleep(600)
            check(!power.isInteractive) { "系统过早自行唤醒" }
        } finally {
            powerKey(KeyEvent.KEYCODE_WAKEUP)
        }
        await("系统唤醒后播放页没有重新获得焦点") {
            power.isInteractive && host.hasWindowFocus() && watch() === trace.screen
        }
        if (paused) {
            await("唤醒后未保持主动暂停") { visible(trace.screen, "已暂停") && !trace.screen.keepScreenOn }
            check(ui { trace.attempt == before }) { "暂停期间意外重开媒体" }
            toggle("继续")
        }
        confirm(trace, before)
    }

    @Test fun localChannelsAndStandby() {
        val args = InstrumentationRegistry.getArguments()
        val requested = args.getString("tvCycles")
        assumeTrue("使用 tvCycles=2 启用遥控器压力测试", requested != null)
        requirePixelCopy()
        val cycles = checkNotNull(requested).toInt()
        require(cycles in 1..100)
        val sleep = args.getString("tvStandby", "false").toBooleanStrict()
        val context = inst.targetContext
        check(context.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0) { "仅允许调试应用" }
        val preferences = context.getSharedPreferences("tv", 0)
        val doubleBack = preferences.getBoolean("doubleBack", false)
        val selected = args.getString("tvFlvBackend")
        if (selected == null) {
            runCycles(cycles, sleep, doubleBack)
            return
        }
        require(selected in listOf("Media3", "MediaCodec", "RustFLV"))
        expectedFlv = selected
        val previous = listOf("codec", "rustFlv").associateWith { key ->
            if (preferences.contains(key)) preferences.getBoolean(key, false) else null
        }
        try {
            preferences.edit().putBoolean("codec", selected == "MediaCodec")
                .putBoolean("rustFlv", selected == "RustFLV").apply()
            runCycles(cycles, sleep, doubleBack)
        } finally {
            val restore = preferences.edit()
            for ((key, value) in previous) {
                if (value == null) restore.remove(key) else restore.putBoolean(key, value)
            }
            check(restore.commit())
        }
    }

    private fun runCycles(cycles: Int, sleep: Boolean, doubleBack: Boolean) {
        val context = inst.targetContext
        host = inst.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        try {
            await("本地频道目录未就绪") { host.hasWindowFocus() && visible(host.window.decorView, "本地频道 1") }
            repeat(2) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
            await("遥控器无法进入频道列表") { focused() != null }
            val first = ui { checkNotNull(focused()) }
            repeat(cycles) { cycle ->
                val trace = start(first)
                confirm(trace)
                val direction = if (cycle % 2 == 0) 1 else -1
                tune(trace, 3 * direction)
                confirm(trace)
                // 只等中间台开始准备，立刻切向反方向，不等待它完成首帧。
                tune(trace, direction)
                tune(trace, -3 * direction)
                confirm(trace)
                if (sleep) standby(trace, paused = cycle % 2 == 1)
                key(KeyEvent.KEYCODE_BACK)
                if (doubleBack) key(KeyEvent.KEYCODE_BACK)
                await("退出后未回到原始卡片") { watch() == null && focused() == first }
                ui { trace.closed = true }
                inst.sendStatus(0, Bundle().apply {
                    putString("stream", "\nTVSTRESS 第 ${cycle + 1} 轮，频道 ${trace.channel}，会话 ${trace.session}，待机 $sleep\n")
                })
            }
            SystemClock.sleep(1_100)
            error.get()?.let { error(it) }
        } finally {
            ui { host.finish() }
        }
    }
}
