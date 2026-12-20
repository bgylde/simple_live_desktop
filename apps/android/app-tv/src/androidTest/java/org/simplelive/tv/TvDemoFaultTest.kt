package org.simplelive.tv

import android.app.AlertDialog
import android.content.Intent
import android.graphics.Bitmap
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.PixelCopy
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.core.widget.doAfterTextChanged
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.player.Backend
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackState

/** 仅附上调试包的固定等待分类，不输出完整诊断或播放器错误正文。 */
internal fun PlaybackState.demoProgress(): String {
    val wait = diagnostics.lineSequence().firstOrNull { it.startsWith("退出等待 ") }
    return if (wait == null) progressSummary() else "${progressSummary()} $wait"
}

/** 遥控按键走实际设置页和播放器窗口。仅补发旧回调时使用测试侧反射，不调用网络或系统电源命令。 */
@RunWith(AndroidJUnit4::class)
class TvDemoFaultTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var host: MainActivity
    private lateinit var screen: WatchScreen
    private lateinit var player: LivePlayer
    private lateinit var control: Handler

    private fun Any.field(name: String) = javaClass.getDeclaredField(name).apply { isAccessible = true }.get(this)

    private fun <T> ui(action: () -> T): T {
        val task = FutureTask { action() }
        inst.runOnMainSync(task)
        return task.get()
    }

    private fun <T> worker(action: () -> T): T {
        val task = FutureTask { action() }
        check(control.post(task))
        return task.get(5, TimeUnit.SECONDS)
    }

    private fun state() = worker { player.field("state") as PlaybackState }
    private fun surface() = screen.field("surface") as SurfaceView
    private fun dialog() = (screen.field("dialogs") as TvDialogs).visibleDialog
    private fun key(code: Int) = inst.sendKeyDownUpSync(code)
    private fun center() = key(KeyEvent.KEYCODE_DPAD_CENTER)

    private fun descendants(view: View): Sequence<View> = sequence {
        yield(view)
        if (view is ViewGroup) for (n in 0 until view.childCount) yieldAll(descendants(view.getChildAt(n)))
    }

    private fun await(reason: String, ready: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 15_000
        do {
            if (ready()) return
            SystemClock.sleep(40)
        } while (SystemClock.elapsedRealtime() < end)
        val progress = if (::player.isInitialized) (player.field("state") as PlaybackState).demoProgress() else ""
        error("$reason $progress")
    }

    private fun launch(demo: String) {
        requirePixelCopy()
        check(BuildConfig.DEBUG)
        host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", demo)) as MainActivity
        inst.prepareRemote(host)
        if (demo == "channels") {
            await("频道目录未加载") {
                ui { host.hasWindowFocus() && descendants(host.window.decorView).filterIsInstance<TextView>()
                    .any { it.isShown && it.text.toString() == "本地频道 1" } }
            }
        }
    }

    private fun bindPlayer() {
        await("未进入播放页") {
            ui { descendants(host.window.decorView).filterIsInstance<WatchScreen>().singleOrNull() }?.also {
                screen = it
            } != null
        }
        player = ui { screen.field("player") as LivePlayer }
        control = player.field("control") as Handler
    }

    private fun start(demo: String): PlaybackState {
        launch(demo)
        if (demo == "channels") {
            repeat(2) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
            center()
        }
        bindPlayer()
        return playing(1L, null, demo == "hls")
    }

    @After fun finish() {
        if (::host.isInitialized) ui { host.finish() }
        if (::control.isInitialized) control.awaitPlayerShutdown()
    }

    private fun pixels() {
        val image = Bitmap.createBitmap(32, 18, Bitmap.Config.ARGB_8888)
        val result = LinkedBlockingQueue<Int>()
        ui { PixelCopy.request(surface(), image, { result.offer(it) }, Handler(Looper.getMainLooper())) }
        try {
            assertEquals(PixelCopy.SUCCESS, result.poll(3, TimeUnit.SECONDS))
            val data = IntArray(image.width * image.height)
            image.getPixels(data, 0, image.width, 0, 0, image.width, image.height)
            assertTrue("合成视频未出画", data.distinct().size > 12)
        } finally {
            image.recycle()
        }
    }

    private fun playing(session: Long, attempt: Int?, hls: Boolean): PlaybackState {
        await("未在预期会话出画") {
            val current = state()
            current.session == session && current.phase == Phase.PLAYING &&
                (attempt == null || current.attempt >= attempt) && current.frames.firstCallbackMs != null &&
                ui { host.hasWindowFocus() && screen.keepScreenOn && surface().holder.surface.isValid }
        }
        val current = state()
        if (attempt != null) assertEquals(attempt, current.attempt)
        assertTrue(current.media.container.equals(if (hls) "HLS" else "flv", ignoreCase = true))
        assertFalse(current.demoInputHeld)
        pixels()
        return current
    }

    private fun select(item: String) {
        inst.prepareRemote(host)
        await("观看页未接管遥控器焦点") {
            ui { host.hasWindowFocus() && host.currentFocus === screen && dialog() == null }
        }
        val detail = inst.pressWatchCenter(host) { (screen.field("bar") as View).isShown }
        await("播放控制栏未打开，$detail") { ui { host.currentFocus is TextView } }
        repeat(3) { key(KeyEvent.KEYCODE_DPAD_RIGHT) }
        assertEquals("故障测试", ui { (host.currentFocus as? TextView)?.text?.toString() })
        center()
        await("测试菜单没有获得焦点") { ui { dialog()?.listView?.hasWindowFocus() == true } }
        fun selected() = ui { dialog()?.listView?.selectedItem?.toString() }
        repeat(3) { if (selected() != item) key(KeyEvent.KEYCODE_DPAD_DOWN) }
        assertEquals(item, selected())
        center()
        await("选择后测试菜单未关闭") { ui { dialog() == null && host.hasWindowFocus() } }
    }

    private fun held(before: PlaybackState) {
        await("未切断本地播放") {
            val state = state()
            state.demoInputHeld && state.phase == Phase.RECOVERING && ui { !screen.keepScreenOn }
        }
        SystemClock.sleep(900)
        assertEquals(Phase.RECOVERING, state().phase)
        assertEquals(before.attempt, state().attempt)
        assertEquals(before.session, state().session)
        assertTrue(worker { player.field("output") == null && player.field("pipe") == null })
    }

    private fun replaceSurface() {
        val old = ui { surface() }
        val binding = ui { player.field("binding") as SurfaceHolder.Callback }
        select("重建 Surface")
        await("旧 Surface 未销毁或新 Surface 未创建") {
            ui { old !== surface() && old.parent == null && !old.holder.surface.isValid && surface().holder.surface.isValid }
        }
        // 模拟系统迟到回调。旧 holder 即便通知销毁和创建也不能覆盖本次绑定。
        ui {
            binding.surfaceDestroyed(old.holder)
            binding.surfaceCreated(old.holder)
        }
        val target = ui { surface().holder.surface }
        assertSame(target, worker { player.field("surface") })
    }

    private fun autoAndSurface(demo: String) {
        val first = start(demo)
        // 本地回放自动开启诊断。进度回调约每秒刷新一次，繁忙设备上可能推迟。
        await("未启用诊断") { worker { player.field("diagnostics") == true } }
        val messages = LinkedBlockingQueue<String>()
        ui { (screen.field("status") as TextView).doAfterTextChanged { messages.offer(it.toString()) } }
        val oldEvents = worker { checkNotNull(checkNotNull(player.field("output")).field("events")) }
        select("断流一次并重连")
        val second = playing(first.session, first.attempt + 1, demo == "hls")
        assertTrue("没有观察到实际退避状态", messages.contains("正在重连"))
        replaceSurface()
        val third = playing(second.session, second.attempt + 1, demo == "hls")
        // 补发包括 ended 在内的旧解码回调，并向新尝试投递原对话框的旧指令。
        for (name in listOf("buffering", "ended")) {
            oldEvents.javaClass.getDeclaredMethod(name).apply { isAccessible = true }.invoke(oldEvents)
        }
        ui { player.interruptDemo(first.session, first.attempt, true) }
        await("重建画面后没有继续提交帧") {
            val sample = state()
            assertEquals(first.session, sample.session)
            assertEquals(third.attempt, sample.attempt)
            sample.frames.submittedFrames > third.frames.submittedFrames && sample.phase == Phase.PLAYING
        }
        val current = state()
        assertEquals(Phase.PLAYING, current.phase)
        assertEquals(third.attempt, current.attempt)
        assertEquals(first.session, current.session)
        assertTrue(current.frames.submittedFrames > third.frames.submittedFrames)
        inst.sendStatus(0, Bundle().apply {
            putString("stream", "\nSLDEMO $demo 自动重连、替换 Surface 和旧回调检查通过\n")
        })
    }

    @Test fun flvInterruptionAndReplacement() = autoAndSurface("flv")

    @Test fun hlsInterruptionAndReplacement() = autoAndSurface("hls")

    private fun hevcDemo(name: String) {
        assumeTrue(BuildConfig.HEVC_SAMPLES &&
            InstrumentationRegistry.getArguments().getString("hevcDemo") == "true")
        launch("channels")
        key(KeyEvent.KEYCODE_MENU)
        fun selected() = ui {
            if (host.dialogs.visibleDialog != null || !host.hasWindowFocus()) null
            else (host.currentFocus as? TextView)?.text?.toString()
        }
        await("目录设置未打开") { selected() == "播放与弹幕" }
        repeat(12) { if (selected() != name) key(KeyEvent.KEYCODE_DPAD_DOWN) }
        assertEquals(name, selected())
        center()
        bindPlayer()
        val prefs = ui { screen.field("prefs") as Preferences }
        assertFalse(ui { prefs.allowHevcSoftware || prefs.allowHevcSampleSoftware })
        await("未完成首次解码器选择") { state().phase in listOf(Phase.PLAYING, Phase.FAILED) }
        val first = state()
        val failure = first.recovery.firstFailure
        if (failure != null) {
            inst.sendStatus(0, Bundle().apply {
                putString("stream", "\nSLTVHEVC $name 首次失败 ${failure.stage}/${failure.reason} " +
                    "尝试 ${failure.attempt} 自动重试 ${first.recovery.automaticRetries}\n")
            })
        }
        if (first.phase == Phase.FAILED) {
            assertNotNull("样本播放失败必须保留分类", failure)
            await("失败时未提供重试") { ui { (host.currentFocus as? TextView)?.text == "重试" } }
            key(KeyEvent.KEYCODE_BACK)
        } else {
            assertTrue(android.os.Build.VERSION.SDK_INT >= 29)
            assertEquals("HARDWARE", first.media.hevcDecoder?.name)
        }
        fun consent() {
            key(KeyEvent.KEYCODE_MENU)
            await("样本设置未打开") { ui { dialog()?.listView?.hasWindowFocus() == true } }
            repeat(2) { key(KeyEvent.KEYCODE_DPAD_DOWN) }
            assertEquals("HEVC 软件解码回退 · 仅本地样本　关", ui { dialog()?.listView?.selectedItem })
            center()
            await("软件解码授权未默认聚焦取消") {
                ui {
                    dialog()?.getButton(AlertDialog.BUTTON_NEGATIVE)?.let {
                        it.hasWindowFocus() && it.hasFocus()
                    } == true
                }
            }
        }
        consent()
        center()
        await("取消后没有回到原设置项") {
            ui {
                dialog()?.listView?.let {
                    it.hasWindowFocus() && it.selectedItem == "HEVC 软件解码回退 · 仅本地样本　关"
                } == true
            }
        }
        key(KeyEvent.KEYCODE_BACK)
        await("取消后未返回") { ui { dialog() == null && host.hasWindowFocus() } }
        assertFalse(ui { prefs.allowHevcSoftware || prefs.allowHevcSampleSoftware })
        assertEquals(first.attempt, state().attempt)
        consent()
        // TV 系统主题决定按钮顺序，API 24 与 API 34 的正负按钮方向相反。
        val towardAllow = ui {
            val prompt = checkNotNull(dialog())
            val cancel = prompt.getButton(AlertDialog.BUTTON_NEGATIVE)
            val allow = prompt.getButton(AlertDialog.BUTTON_POSITIVE)
            listOf(
                View.FOCUS_LEFT to KeyEvent.KEYCODE_DPAD_LEFT,
                View.FOCUS_RIGHT to KeyEvent.KEYCODE_DPAD_RIGHT,
                View.FOCUS_UP to KeyEvent.KEYCODE_DPAD_UP,
                View.FOCUS_DOWN to KeyEvent.KEYCODE_DPAD_DOWN,
            ).first { (direction, _) -> cancel.focusSearch(direction) === allow }.second
        }
        key(towardAllow)
        await("方向键未切换至本次允许") {
            ui { dialog()?.getButton(AlertDialog.BUTTON_POSITIVE)?.hasFocus() == true }
        }
        center()
        await("本地样本未获授权") { ui { prefs.allowHevcSampleSoftware } }
        assertFalse(ui { prefs.allowHevcSoftware })
        val current = playing(first.session, first.attempt + 1, false)
        assertEquals(Backend.RUST_FLV, current.media.backend)
        assertEquals("video/hevc", current.media.videoMime)
        assertEquals(1280, current.media.width)
        assertEquals(720, current.media.height)
        replaceSurface()
        val resumed = playing(first.session, current.attempt + 1, false)
        assertEquals("video/hevc", resumed.media.videoMime)
        // MediaCodec 的渲染事件可能批量到达。分开记录视频提交、设备时间戳和应用收到回调的时刻。
        fun timing(label: String, sample: PlaybackState) = with(sample.frames) {
            val submitted = checkNotNull(firstSubmittedMs)
            val callback = checkNotNull(firstCallbackMs)
            check(submitted in 0..callback)
            "SLTVHEVC $name $label 尝试 ${sample.attempt} 提交 $submitted ms " +
                "渲染 ${firstRenderedMs ?: "未知"} ms 回调 $callback ms\n"
        }
        inst.sendStatus(0, Bundle().apply {
            putString("stream", "\nSLTVHEVC $name ${first.phase} → ${current.media.videoDecoder} " +
                "→ Surface 重建 ${resumed.frames.firstCallbackMs} ms\n" +
                (if (first.phase == Phase.PLAYING) timing("首次", first) else "") +
                timing("允许样本回退后", current) + timing("重建后", resumed))
        })
    }

    @Test fun enhancedHevcRemote() = hevcDemo("本地测试 · HEVC 增强 FLV")
    @Test fun legacyHevcRemote() = hevcDemo("本地测试 · HEVC 旧式 FLV")

    @Test fun manualHoldSurvivesBackgroundAndRestoreRespectsPause() {
        val first = start("flv")
        select("断流，等待手动恢复")
        held(first)
        ui { screen.background() }
        await("后台没有挂起") { state().phase == Phase.SUSPENDED }
        ui { screen.foreground() }
        held(first)
        select("恢复输入")
        val next = playing(first.session, first.attempt + 1, false)
        select("断流，等待手动恢复")
        held(next)
        center()
        await("无法选择暂停") { ui { (host.currentFocus as? TextView)?.text == "暂停" } }
        center()
        await("主动暂停无效") { state().phase == Phase.PAUSED }
        replaceSurface()
        select("恢复输入")
        await("手动恢复输入无效") { !state().demoInputHeld }
        assertEquals(Phase.PAUSED, state().phase)
        assertEquals(next.attempt, state().attempt)
        assertFalse(ui { screen.keepScreenOn })
        center()
        await("无法选择继续") { ui { (host.currentFocus as? TextView)?.text == "继续" } }
        center()
        playing(next.session, next.attempt + 1, false)
    }

    @Test fun changingChannelsDiscardsHeldInputAndIgnoresOldCommands() {
        val first = start("channels")
        select("断流，等待手动恢复")
        held(first)
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        val next = playing(first.session + 1, 1, true)
        ui {
            player.restoreDemo(first.session, first.attempt)
            player.interruptDemo(first.session, next.attempt, true)
        }
        assertEquals(next.session, state().session)
        assertEquals(Phase.PLAYING, state().phase)
        assertFalse(state().demoInputHeld)
        pixels()
    }
}
