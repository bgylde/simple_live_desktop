package org.simplelive.tv

import android.app.Activity
import android.app.Application
import android.content.Intent
import android.graphics.Bitmap
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.Process
import android.os.SystemClock
import android.view.KeyEvent
import android.view.PixelCopy
import android.view.SurfaceView
import android.view.ViewTreeObserver
import android.widget.TextView
import androidx.recyclerview.widget.RecyclerView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicLong
import kotlin.math.roundToInt
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackState

/** 每次独立启动只取一个样本。进程起点包含仪器和 JUnit 初始化，不能代替发行版冷启动。 */
@RunWith(AndroidJUnit4::class)
class TvInputTimingTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var host: MainActivity
    private var step = "launch"
    private val content = AtomicLong()

    private fun Any.field(name: String): Any? =
        javaClass.getDeclaredField(name).apply { isAccessible = true }.get(this)

    private fun <T> ui(action: () -> T): T {
        val task = FutureTask { action() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun now() = SystemClock.elapsedRealtime()
    private fun key(code: Int) = inst.sendKeyDownUpSync(code)
    private fun label() = (host.currentFocus as? TextView)?.text?.toString()
    private fun grid() = host.field("grid") as RecyclerView
    private fun report(line: String) {
        inst.sendStatus(0, Bundle().apply { putString("stream", "\n$line\n") })
    }

    private fun await(ready: () -> Boolean) {
        val deadline = now() + 20_000
        while (!ready()) {
            check(now() < deadline)
            SystemClock.sleep(10)
        }
    }

    // 在第一次布局前订阅。到达指合成卡片已绑定并进入预绘制，不代表屏幕实际呈现。
    private val lifecycle = object : Application.ActivityLifecycleCallbacks {
        override fun onActivityResumed(activity: Activity) {
            if (activity !is MainActivity) return
            val list = activity.field("grid") as RecyclerView
            val root = activity.window.decorView
            root.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
                override fun onPreDraw(): Boolean {
                    val card = list.findViewHolderForAdapterPosition(0)?.itemView
                    val room = (list.adapter as RoomGrid).currentList.firstOrNull()
                    if (card != null && card.isShown && card.width > 0 && card.height > 0 &&
                        room?.site == "local" && room.id == "1"
                    ) {
                        content.compareAndSet(0, now())
                        root.viewTreeObserver.removeOnPreDrawListener(this)
                    }
                    return true
                }
            })
        }

        override fun onActivityCreated(activity: Activity, state: Bundle?) {}
        override fun onActivityStarted(activity: Activity) {}
        override fun onActivityPaused(activity: Activity) {}
        override fun onActivityStopped(activity: Activity) {}
        override fun onActivitySaveInstanceState(activity: Activity, state: Bundle) {}
        override fun onActivityDestroyed(activity: Activity) {}
    }

    @Test fun sample() {
        val mode = InstrumentationRegistry.getArguments().getString("tvInputTiming")
        assumeTrue("请在独立模拟器进程显式指定 tvInputTiming", mode != null)
        requirePixelCopy()
        check(mode == "home" || mode == "enter")
        check(BuildConfig.DEBUG && inst.targetContext.packageName == "com.xycz.simple_live_tv.debug")
        check(Build.HARDWARE == "ranchu" || Build.HARDWARE == "goldfish")
        val app = inst.targetContext.applicationContext as Application
        val intent = Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")
        val process = Process.getStartElapsedRealtime()
        app.registerActivityLifecycleCallbacks(lifecycle)
        try {
            val launch = now()
            host = inst.startActivitySync(intent) as MainActivity
            step = "home_focus"
            inst.prepareRemote(host)
            await { ui { host.hasWindowFocus() && label() == Tab.HOME.label } }
            val result = AtomicLong()
            val focus = ViewTreeObserver.OnGlobalFocusChangeListener { before, after ->
                if ((before as? TextView)?.text?.toString() == Tab.HOME.label &&
                    (after as? TextView)?.text?.toString() == Tab.CATEGORY.label
                ) result.compareAndSet(0, now())
            }
            ui { host.window.decorView.viewTreeObserver.addOnGlobalFocusChangeListener(focus) }
            step = "home_input"
            val input = now()
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            await { result.get() != 0L && ui { host.hasWindowFocus() && label() == Tab.CATEGORY.label } }
            ui { host.window.decorView.viewTreeObserver.removeOnGlobalFocusChangeListener(focus) }
            step = "home_content"
            await { content.get() != 0L }
            val display = ui {
                val root = host.window.decorView
                val hz = (checkNotNull(root.display).refreshRate * 1000).roundToInt()
                "${root.width}x${root.height}@$hz"
            }
            report("SLTVTIME $mode $process $launch ${content.get()} $input ${result.get()} $display")
            if (mode == "enter") enter()
        } catch (_: Exception) {
            report("SLTVFAIL $step")
            error("离线遥控计时未完成")
        } finally {
            app.unregisterActivityLifecycleCallbacks(lifecycle)
            if (::host.isInitialized) ui { host.finish() }
        }
    }

    private fun enter() {
        step = "navigation"
        key(KeyEvent.KEYCODE_DPAD_LEFT)
        await { ui { host.hasWindowFocus() && label() == Tab.HOME.label } }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        await { ui { host.hasWindowFocus() && (grid().hasFocus() || label() == "本地频道 · FLV / HLS") } }
        if (!ui { grid().hasFocus() }) key(KeyEvent.KEYCODE_DPAD_CENTER)
        await { ui { grid().focusedChild != null } }
        val position = ui { grid().getChildAdapterPosition(checkNotNull(grid().focusedChild)) }
        check(position in 0..3)
        repeat(position) { key(KeyEvent.KEYCODE_DPAD_LEFT) }
        await {
            ui {
                val list = grid()
                val room = (list.adapter as RoomGrid).currentList.firstOrNull()
                host.hasWindowFocus() && room?.site == "local" && room.id == "1" &&
                    list.focusedChild != null && list.focusedChild === list.findViewHolderForAdapterPosition(0)?.itemView
            }
        }
        step = "enter"
        val pressed = now()
        key(KeyEvent.KEYCODE_DPAD_CENTER)
        await { ui { host.field("watching") != null } }
        val screen = ui { host.field("watching") as WatchScreen }
        val player = ui { screen.field("player") as LivePlayer }
        val control = player.field("control") as Handler
        step = "playback"
        var message: String? = null
        await {
            val task = FutureTask {
                val state = player.field("state") as PlaybackState
                val start = player.field("metrics")?.field("startMs") as? Long
                state to start
            }
            check(control.post(task))
            val (state, start) = task.get(5, TimeUnit.SECONDS)
            check(state.phase != Phase.FAILED)
            if (state.attempt > 1 || state.session > 1L) {
                step = "restarted"
                error("播放尝试已改变")
            }
            val times = state.frames
            val callback = times.firstCallbackMs
            val decoder = state.media.videoDecoder
            if (state.phase != Phase.PLAYING || start == null || callback == null || decoder == null) {
                return@await false
            }
            check(state.session == 1L && state.attempt == 1 && start >= pressed)
            check(state.media.container.equals("flv", ignoreCase = true) && !state.demoInputHeld)
            check(decoder.matches(Regex("[A-Za-z0-9_.-]{1,128}")))
            val backend = checkNotNull(state.media.backend)
            // 使用播放器实际计时原点，不把轮询延迟、PixelCopy 或 adb 耗时计到首帧。
            message = "SLTVFRAME $pressed $start ${times.firstSubmittedMs ?: "-"} " +
                "${times.firstRenderedMs ?: "-"} $callback ${backend.name} $decoder"
            true
        }
        step = "pixels"
        verifyPixels(screen)
        report(checkNotNull(message))
    }

    private fun verifyPixels(screen: WatchScreen) {
        val sample = Bitmap.createBitmap(32, 18, Bitmap.Config.ARGB_8888)
        val result = LinkedBlockingQueue<Int>()
        try {
            ui {
                val view = screen.field("surface") as SurfaceView
                check(host.hasWindowFocus() && screen.isShown && view.holder.surface.isValid)
                PixelCopy.request(view, sample, { result.offer(it) }, Handler(Looper.getMainLooper()))
            }
            check(result.poll(3, TimeUnit.SECONDS) == PixelCopy.SUCCESS)
            val colors = IntArray(sample.width * sample.height)
            sample.getPixels(colors, 0, sample.width, 0, 0, sample.width, sample.height)
            check(colors.distinct().size > 12)
        } finally {
            sample.recycle()
        }
    }
}
