package org.simplelive.danmaku

import android.app.Activity
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.os.Bundle
import android.os.Looper
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewTreeObserver
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.ChatBatch
import uniffi.simple_live_ffi.ChatDetail
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.ChatListConfig
import uniffi.simple_live_ffi.ChatReader
import uniffi.simple_live_ffi.ChatUpdate
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.PlaybackTicket
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.roundToInt

class OverlayTestActivity : Activity() {
    lateinit var overlay: DanmakuView

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        overlay = DanmakuView(this)
        setContentView(overlay)
    }
}

/** 仅在测试 APK 中以可控的阻塞接收端替代网络。布局、字体和主线程投递仍使用真实实现。 */
private class TestReader : ChatReader(NoHandle) {
    private val events = LinkedBlockingQueue<() -> ChatUpdate>()
    @Volatile var closed = false
    @Volatile var config: ChatListConfig? = null
    override fun androidDouyu() = null
    override fun nextUpdate() = events.take().invoke()

    override fun configureList(config: ChatListConfig) {
        this.config = config
    }

    fun emit(reconnecting: Boolean, text: String? = null) {
        val items = text?.let { listOf(ChatItem(it, -1, "scroll")) }.orEmpty()
        events.add { ChatUpdate(ChatBatch(items, 0L), reconnecting, 0L, emptyList()) }
    }

    fun send(update: ChatUpdate) { events.add { update } }

    fun fixedBurst() {
        val items = List(64) { ChatItem("A", -1, "top") }
        events.add { ChatUpdate(ChatBatch(items, 0L), false, 0L, emptyList()) }
    }

    fun contrastBatch() {
        val items = listOf(
            ChatItem("M", Color.WHITE, "top"),
            ChatItem("M", Color.BLACK, "bottom"),
            ChatItem("M", Color.WHITE, "scroll"),
        )
        events.add { ChatUpdate(ChatBatch(items, 0L), false, 0L, emptyList()) }
    }

    fun sendRows(revision: Long, normal: Boolean = true, beforeList: (() -> Unit)? = null) {
        val items = if (normal) listOf(ChatItem("普通消息", -1, "scroll")) else emptyList()
        val rows = buildList {
            if (normal) add(ChatDetail.Message(0, "访客"))
            add(ChatDetail.SuperChat("7", "嘉宾", "付费留言", 30, 1, 4_000_000_000, -1, -2))
        }
        // 将读到消息与排入聊天列表之间的窗口固定下来，不阻塞主线程。
        val details = if (beforeList == null) rows else object : List<ChatDetail> by rows {
            override fun isEmpty(): Boolean {
                beforeList()
                return rows.isEmpty()
            }
        }
        events.add { ChatUpdate(ChatBatch(items, 0L), false, revision, details) }
    }

    fun deny() { events.add { throw LiveException.Forbidden() } }
    override fun cancel() {
        // 特意构造与取消交错的上一代消息和重连通知。
        emit(true, "迟到的旧消息")
    }

    override fun close() {
        super.close()
        closed = true
    }
}

private class TestTicket : PlaybackTicket(NoHandle) {
    private val readers = LinkedBlockingQueue<TestReader>()
    val opened = AtomicInteger()
    override fun chat(): ChatReader = TestReader().also {
        opened.incrementAndGet()
        readers.add(it)
    }
    fun next() = checkNotNull(readers.poll(8, TimeUnit.SECONDS)) { "未建立弹幕订阅" }
}

@RunWith(AndroidJUnit4::class)
class OverlayDeviceTest {
    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private lateinit var activity: OverlayTestActivity

    @Before fun launch() {
        val intent = Intent(instrumentation.targetContext, OverlayTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity = instrumentation.startActivitySync(intent) as OverlayTestActivity
    }

    @After fun finish() {
        if (::activity.isInitialized) instrumentation.runOnMainSync { activity.finish() }
    }

    private fun ui(action: DanmakuView.() -> Unit) =
        instrumentation.runOnMainSync { activity.overlay.action() }

    private fun await(condition: DanmakuView.() -> Boolean) {
        val deadline = SystemClock.elapsedRealtime() + 8000
        var ready = false
        while (SystemClock.elapsedRealtime() < deadline) {
            ui { ready = condition() }
            if (ready) return
            SystemClock.sleep(40)
        }
        var diagnostics = ""
        ui { diagnostics = stats() }
        error("等待弹幕状态超时 $diagnostics")
    }

    @Test fun automaticRefreshFollowsDisplayAndKeepsLiveReader() {
        val ticket = TestTicket()
        val auto = DanmakuStyle(fps = DanmakuStyle.FPS_AUTO)
        var first = 0L
        var elapsed = 0L
        var intervals = 0
        val draws = ViewTreeObserver.OnDrawListener {
            val now = SystemClock.elapsedRealtimeNanos()
            if (first == 0L) first = now else {
                elapsed = now - first
                intervals++
            }
        }
        try {
            ui {
                configure(auto)
                showChat(ticket)
            }
            val reader = ticket.next()
            reader.emit(false, "滚动消息")
            await { activeCount == 1 && frameScheduled }
            ui { viewTreeObserver.addOnDrawListener(draws) }
            var detected = 0
            // Android 的显示模式切换和给应用的变频通知并非同时到达。
            // 确认有连续绘制且收到当前频率，再在同一个主线程任务内切档。
            await {
                if (elapsed < 1_000_000_000L || intervals < 2) return@await false
                detected = checkNotNull(display).refreshRate.roundToInt()
                if (effectiveFps != detected) return@await false
                viewTreeObserver.removeOnDrawListener(draws)
                val choices = availableOverlayFps(display)
                if (detected > 60) assertTrue(detected in choices)
                configure(auto.copy(fps = 60))
                assertEquals(minOf(60, detected), effectiveFps)
                configure(auto.copy(fps = 240))
                assertEquals(minOf(240, detected), effectiveFps)
                setLoad(OverlayLoad.SAVING)
                configure(auto)
                assertEquals(minOf(20, detected), effectiveFps)
                setLoad(OverlayLoad.NORMAL)
                assertEquals(detected, effectiveFps)
                assertEquals(1, activeCount)
                true
            }
            await { activeCount == 1 && frameScheduled }
            assertEquals(1, ticket.opened.get())
            assertFalse(reader.closed)
            instrumentation.sendStatus(0, Bundle().apply {
                putString("stream", "\nSLRATE 自动 $detected FPS，${elapsed / 1_000_000}ms 内 $intervals 个绘制间隔\n")
            })
            ui {
                stop()
                assertFalse(frameScheduled)
            }
            await { reader.closed }
        } finally {
            ui {
                viewTreeObserver.removeOnDrawListener(draws)
                stop()
            }
            ticket.close()
        }
    }

    @Test fun scrollPositionChangesOnlyWhenTheDisplayFrameAdvances() {
        val ticket = TestTicket()
        try {
            ui {
                configure(DanmakuStyle(fps = DanmakuStyle.FPS_AUTO, speed = 3f))
                showChat(ticket)
            }
            ticket.next().emit(false, "滚动消息")
            await { activeCount == 1 && frameScheduled && drawingTime > 0 }

            // 只在内存中绘制第一条轨道，等到字形进入画面再比较。
            lateinit var first: Bitmap
            lateinit var second: Bitmap
            ui {
                val strip = minOf(height, (64 * resources.displayMetrics.density).roundToInt())
                first = Bitmap.createBitmap(width, strip, Bitmap.Config.ARGB_8888)
                second = Bitmap.createBitmap(width, strip, Bitmap.Config.ARGB_8888)
            }
            try {
                var frame = 0L
                await {
                    draw(Canvas(first))
                    if (first.sameAs(second)) return@await false
                    frame = drawingTime
                    // 同一主线程任务内模拟绘制延迟，期间没有下一次垂直同步回调。
                    SystemClock.sleep(12)
                    draw(Canvas(second))
                    assertEquals(frame, drawingTime)
                    true
                }
                assertTrue("同一帧的滚动位置发生变化", first.sameAs(second))

                await { drawingTime >= frame + 32 && activeCount == 1 && frameScheduled }
                second.eraseColor(Color.TRANSPARENT)
                ui { draw(Canvas(second)) }
                assertFalse("后续帧的滚动位置没有变化", first.sameAs(second))
                first.eraseColor(Color.TRANSPARENT)
                assertFalse("后续帧没有绘制文字", first.sameAs(second))
            } finally {
                first.recycle()
                second.recycle()
            }
        } finally {
            ui { stop() }
            ticket.close()
        }
    }

    @Test fun renderPauseResumeAndStop() {
        ui { showDemo() }
        await { activeCount > 1 && frameScheduled }
        ui {
            assertTrue(isHardwareAccelerated)
            setPlaying(false)
            assertFalse(frameScheduled)
            // 首条固定在顶部，用独立位图检查 Canvas 实际绘字与停播清屏。
            val pixels = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
            val empty = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
            draw(Canvas(pixels))
            assertFalse(pixels.sameAs(empty))
            setPlaying(true)
            assertEquals(0, activeCount)
            pixels.eraseColor(0)
            draw(Canvas(pixels))
            assertTrue(pixels.sameAs(empty))
            pixels.recycle()
            empty.recycle()
        }
        await { activeCount > 1 && frameScheduled }
        ui {
            configure(DanmakuStyle(speed = 2f))
            assertTrue(activeCount > 0)
            visibility = View.INVISIBLE
        }
        await { activeCount == 0 && !frameScheduled }
        ui { visibility = View.VISIBLE }
        await { activeCount > 1 && frameScheduled }
        ui {
            stop()
            stop()
        }
        SystemClock.sleep(300)
        ui {
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
        }
    }

    @Test fun compactCanvasGrowsWithoutReflowAndHonorsLiveStyleChanges() {
        val ticket = TestTicket()
        val style = DanmakuStyle(sizeDp = 16f, area = 1f, opacity = 1f, fps = DanmakuStyle.FPS_AUTO)
        try {
            instrumentation.runOnMainSync {
                val view = DanmakuView(activity, rasterizeText = true)
                activity.overlay = view
                activity.setContentView(view, ViewGroup.LayoutParams(-1, -2))
                view.configure(style)
                view.showChat(ticket)
            }
            val reader = ticket.next()
            fun fixed(placement: String) {
                val item = ChatItem("测试", Color.RED, placement)
                reader.send(ChatUpdate(ChatBatch(listOf(item), 0L), false, 0L, emptyList()))
            }
            fixed("top")
            await { activeCount == 1 && height in 2 until (parent as View).height }
            var firstHeight = 0
            ui { firstHeight = height }
            fixed("bottom")
            await { activeCount == 2 && height > firstHeight }
            ui {
                assertEquals(1, ticket.opened.get())
                assertTrue(stats().contains("收 2 "))
                setPlaying(false)
                val strip = Bitmap.createBitmap(width, firstHeight, Bitmap.Config.ARGB_8888)
                val pixels = IntArray(width * strip.height)
                fun sample(top: Int): Int {
                    strip.eraseColor(Color.TRANSPARENT)
                    draw(Canvas(strip).apply { translate(0f, -top.toFloat()) })
                    strip.getPixels(pixels, 0, width, 0, 0, width, strip.height)
                    return pixels.maxBy { Color.red(it) * Color.alpha(it) }
                }
                try {
                    assertEquals(Color.RED, sample(0))
                    assertEquals(Color.RED, sample(height - strip.height))
                    configure(style.copy(colored = false))
                    assertEquals(Color.WHITE, sample(0))
                    setLoad(OverlayLoad.REDUCED)
                    configure(style.copy(opacity = 0.5f))
                    assertTrue(Color.alpha(sample(0)) < 255)
                    setLoad(OverlayLoad.NORMAL)
                    configure(style)
                    assertEquals(Color.RED, sample(0))
                    assertFalse(frameScheduled)
                } finally {
                    strip.recycle()
                }
                setPlaying(true)
                assertEquals(0, activeCount)
            }
            ticket.next().emit(false, "继续")
            await { activeCount == 1 && height == firstHeight && frameScheduled }
        } finally {
            ui { stop() }
            ticket.close()
        }
    }

    @Test fun parentAndOverlayMustBothBeVisibleToSubscribe() {
        val ticket = TestTicket()
        try {
            ui { showChat(ticket) }
            val first = ticket.next()
            ui { (parent as View).visibility = View.INVISIBLE }
            await { first.closed && !frameScheduled }
            ui {
                visibility = View.INVISIBLE
                (parent as View).visibility = View.VISIBLE
            }
            instrumentation.waitForIdleSync()
            assertEquals(1, ticket.opened.get())
            ui { visibility = View.VISIBLE }
            val second = ticket.next()
            second.emit(false, "恢复弹幕")
            await { activeCount == 1 && frameScheduled }
            assertEquals(2, ticket.opened.get())
            ui { stop() }
            await { second.closed }
        } finally {
            ui { stop() }
            ticket.close()
        }
    }

    @Test fun fixedReplayDeliversItsFinalBatchThenStopsRefreshing() {
        var checks = 0
        val report = ReplayReport(true) { checks++ }
        ui {
            configure(DanmakuStyle(speed = 3f))
            showTimedReplay(5, 42L, 1, report)
        }
        await { checks > 0 && activeCount == 0 && !frameScheduled }
        ui {
            assertTrue(report.summary().contains("输入 5 "))
            assertFalse(report.summary().contains("等待 P95 —"))
            assertTrue(stats().contains("收 5 "))
            stop()
            configure(DanmakuStyle(regex = listOf(".*")))
            checks = 0
            showTimedReplay(20, 42L, 1, ReplayReport(false) { checks++ })
        }
        await { checks > 0 }
        ui {
            assertEquals(20L, blockedCount)
            assertEquals(1, checks)
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
        }
    }

    @Test fun missingEmojiUseCanvasWidthsWhileFilteringAndChatKeepOriginalText() {
        val ticket = TestTicket()
        val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG).apply {
            textSize = 44f
            applyTextLocales(activity.resources.configuration)
        }
        val original = "晚霞 🌅"
        val blocked = "屏蔽 🌅"
        // 未分配的表情区码位，让有日出字形的系统也能覆盖缺字路径。
        val symbol = "\uD83E\uDEFF"
        val native = paint.hasGlyph("🌅")
        val expected = listOf(
            if (native) original else "晚霞 [日出]",
            if (paint.hasGlyph(symbol)) symbol else "[表情]",
        )
        val config = OverlayConfig(640f, 360f, 22, 100, listOf(blocked), emptyList())
        val spec = LayoutSpec(config, 2f, Paint(paint), 2f, 96)
        val additions = LinkedBlockingQueue<Addition>()
        val rows = LinkedBlockingQueue<ChatUpdate>()
        val session = OverlaySession(
            Feed.Live(ticket), spec, MotionClock(SystemClock.uptimeMillis(), 1f),
            { additions.add(it) }, ChatListConfig(1, true, false, emptyList(), emptyList()),
            { update, _ -> rows.add(update) }, {},
        )
        val worker = Thread(session, "OverlayEmojiTest").apply { start() }
        try {
            val reader = ticket.next()
            val items = listOf(
                ChatItem(original, Color.YELLOW, "top"), ChatItem(symbol, Color.WHITE, "scroll"),
                ChatItem(blocked, Color.WHITE, "bottom"),
            )
            reader.send(ChatUpdate(ChatBatch(items, 0L), false, 1, items.indices.map { ChatDetail.Message(it, "访客") }))
            val batch = checkNotNull(additions.poll(8, TimeUnit.SECONDS))
            assertEquals(1L, batch.frame.blocked)
            assertEquals(setOf(0, 1), batch.frame.added.map { it.index }.toSet())
            for ((index, displayed) in expected.withIndex()) {
                assertEquals(displayed, batch.items[index].text)
                assertEquals(items[index].color, batch.items[index].color)
                assertEquals(items[index].placement, batch.items[index].placement)
                assertEquals((paint.measureText(displayed) + 4f) / 2f, batch.widthsDp[index], 0.001f)
            }
            val raw = checkNotNull(rows.poll(8, TimeUnit.SECONDS))
            assertEquals(listOf(original, symbol, blocked), raw.lines(0L, 0L) { 1L }.map { it.text })
            instrumentation.sendStatus(0, Bundle().apply {
                putString("stream", "\nSLGLYPH native_sunrise=$native displayed=2 blocked=1 chat=3\n")
            })
        } finally {
            session.cancel()
            worker.join(5000)
            ticket.close()
            assertFalse(worker.isAlive)
        }
    }

    @Test fun burstThenBlockAllAndReturnToIdle() {
        assertTrue(validPatterns(listOf(".*")))
        assertFalse(validPatterns(listOf("(?=6)")))
        ui {
            configure(DanmakuStyle(fps = 20, sizeDp = 12f, area = 1f))
            showDemo(1000)
        }
        await { activeCount > 1 && frameScheduled }
        ui {
            assertTrue(activeCount <= 40)
            configure(DanmakuStyle(regex = listOf(".*")))
            assertEquals(0, activeCount)
        }
        await { blockedCount > 0 }
        ui {
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
            configure(DanmakuStyle())
            repeat(100) { showDemo(20) }
            showDemo(0)
        }
        SystemClock.sleep(300)
        ui {
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
            showDemo(5)
        }
        await { activeCount > 1 && frameScheduled }
    }

    @Test fun loadChangesPreserveLiveSubscriptionListAndFilterCounters() {
        val ticket = TestTicket()
        val batches = mutableListOf<List<ChatLine>>()
        val style = DanmakuStyle(fps = 60, blocked = listOf("普通消息"))
        assertTrue(runCatching { activity.overlay.setLoad(OverlayLoad.SAVING) }
            .exceptionOrNull() is IllegalStateException)
        ui {
            assertEquals(OverlayLoad.NORMAL, load)
            configure(style)
            setChatListener { batches.add(it) }
            showChat(ticket)
        }
        val reader = ticket.next()
        await { reader.config?.messages == true }
        val revision = checkNotNull(reader.config).revision
        reader.emit(false, "滚动")
        await { activeCount == 1 && frameScheduled }
        val steps = listOf(OverlayLoad.NORMAL, OverlayLoad.REDUCED, OverlayLoad.SAVING, OverlayLoad.NORMAL)
        for ((index, target) in steps.withIndex()) {
            ui {
                setLoad(target)
                setLoad(target)
                assertEquals(target, load)
                val hz = checkNotNull(display).refreshRate.roundToInt()
                assertEquals(minOf(hz, if (index == 2) 20 else 60), effectiveFps)
                assertEquals(listOf(200, 100, 40, 200)[index], visibleLimit)
                assertEquals(index.toLong(), blockedCount)
                assertEquals(1, activeCount)
                assertTrue(stats().contains("${target.label} $effectiveFps FPS 上限 $visibleLimit"))
            }
            reader.sendRows(revision)
            await { batches.size == index + 1 && blockedCount == index + 1L && frameScheduled }
            ui {
                assertEquals(listOf("访客", "嘉宾"), batches.last().map { it.user })
                assertEquals(30, batches.last().last().superChat?.price)
                assertEquals(revision, reader.config?.revision)
                assertFalse(reader.closed)
                assertEquals(1, ticket.opened.get())
            }
        }
        ui {
            setLoad(OverlayLoad.SAVING)
            configure(style.copy(fps = 12))
            assertEquals(12, effectiveFps)
            assertEquals(20, visibleLimit)
            setLoad(OverlayLoad.NORMAL)
            assertEquals(12, effectiveFps)
            assertEquals(40, visibleLimit)
            assertEquals(4L, blockedCount)
            stop()
            setLoad(OverlayLoad.SAVING)
            assertFalse(frameScheduled)
        }
        await { reader.closed && activeCount == 0 && !frameScheduled }
        assertEquals(1, ticket.opened.get())
        ticket.close()
    }

    @Test fun reducedLoadTrimsTheScreenAndRestoresOutlineWithoutReplayingTrimmedItems() {
        val ticket = TestTicket()
        // 使用独立高度保证小分辨率设备也能排下超过 20 行固定项。
        var desired = 0
        ui {
            desired = (960 * resources.displayMetrics.density).toInt()
            layoutParams = layoutParams.apply { height = desired }
        }
        await { height == desired }
        ui {
            configure(DanmakuStyle(sizeDp = 10f, area = 1f, fps = 20, speed = 0.5f))
            showChat(ticket)
        }
        val reader = ticket.next()
        reader.fixedBurst()
        await { activeCount in 21..40 && frameScheduled }
        ui {
            setPlaying(false)
            val before = activeCount
            val edge = (64 * resources.displayMetrics.density).toInt()
            fun topRows(): Bitmap = Bitmap.createBitmap(edge, edge, Bitmap.Config.ARGB_8888).also {
                val canvas = Canvas(it)
                canvas.translate((edge - width) / 2f, 0f)
                draw(canvas)
            }
            val original = topRows()
            setLoad(OverlayLoad.REDUCED)
            assertEquals(20, activeCount)
            assertTrue(stats().contains("收缩 " + (before - 20) + "  "))
            val reduced = topRows()
            assertFalse(original.sameAs(reduced))
            setLoad(OverlayLoad.SAVING)
            assertEquals(20, activeCount)
            assertFalse(frameScheduled)
            setLoad(OverlayLoad.NORMAL)
            val restored = topRows()
            assertTrue(original.sameAs(restored))
            assertEquals(20, activeCount)
            assertFalse(frameScheduled)
            original.recycle()
            reduced.recycle()
            restored.recycle()
            stop()
        }
        await { reader.closed }
        ticket.close()
    }

    @Test fun lightAndDarkInkKeepLocalContrastInBothReducedModes() {
        val ticket = TestTicket()
        val style = DanmakuStyle(sizeDp = 24f, area = 1f, opacity = 0.85f)
        ui {
            configure(style)
            showChat(ticket)
        }
        val reader = ticket.next()
        reader.contrastBatch()
        await { activeCount == 3 && frameScheduled }
        // 让滚动项进入画面右侧，再冻结运动时钟，按相同位置比较切档前后的像素。
        SystemClock.sleep(900)
        ui {
            setPlaying(false)
            val strip = Bitmap.createBitmap(width / 3,
                minOf(height, (88 * resources.displayMetrics.density).toInt()), Bitmap.Config.ARGB_8888)
            val pixels = IntArray(strip.width * strip.height)
            fun checkPixels(background: Int, placement: String, backing: IntRange, ink: IntRange) {
                val x = if (placement == "scroll") width - strip.width else (width - strip.width) / 2
                val y = if (placement == "bottom") height - strip.height else 0
                strip.eraseColor(background)
                val canvas = Canvas(strip)
                canvas.translate(-x.toFloat(), -y.toFloat())
                draw(canvas)
                strip.getPixels(pixels, 0, strip.width, 0, 0, strip.width, strip.height)
                var count = 0
                var backingPixels = 0
                var inkPixels = 0
                var outside = 0
                val stride = strip.width
                for (i in pixels.indices) {
                    if (pixels[i] == background) continue
                    count++
                    // API 34 矩形边缘的半覆盖像素会接近背景。只统计四邻域都在底托内的像素。
                    if (i < stride || i >= pixels.size - stride || i % stride == 0 || i % stride == stride - 1 ||
                        pixels[i - 1] == background || pixels[i + 1] == background ||
                        pixels[i - stride] == background || pixels[i + stride] == background) continue
                    val value = Color.red(pixels[i])
                    if (value in backing) backingPixels++
                    if (value in ink) inkPixels++
                    if (value < minOf(backing.first, ink.first) || value > maxOf(backing.last, ink.last)) outside++
                }
                // 同时看到底托和字形，底托不能覆盖整条轨道。
                assertTrue("$placement 改变了 $count 个像素", count in 1 until pixels.size / 3)
                val summary = "$load $placement 共 $count 底托 $backingPixels 字形 $inkPixels 越界 $outside"
                assertTrue(summary, backingPixels * 4 >= count && inkPixels * 25 >= count && outside == 0)
            }
            try {
                for (target in listOf(OverlayLoad.REDUCED, OverlayLoad.SAVING)) {
                    setLoad(target)
                    for (background in listOf(Color.WHITE, Color.rgb(232, 236, 242))) {
                        for (placement in listOf("top", "scroll")) {
                            checkPixels(background, placement, 0..109, 196..255)
                        }
                    }
                    checkPixels(Color.BLACK, "bottom", 136..255, 0..54)
                }
                configure(style.copy(colored = false))
                checkPixels(Color.WHITE, "bottom", 0..109, 196..255)
                configure(style.copy(opacity = 0.4f))
                checkPixels(Color.WHITE, "top", 165..190, 195..220)
                assertFalse(frameScheduled)
            } finally {
                strip.recycle()
                stop()
            }
        }
        await { reader.closed }
        ticket.close()
    }

    @Test fun reconnectAndBufferDoNotRestartChatButPauseHideDisableAndStopDoCancel() {
        val warnings = mutableListOf<String?>()
        val ticket = TestTicket()
        ui {
            onChatStatusChanged = {
                assertEquals(Looper.getMainLooper(), Looper.myLooper())
                warnings.add(it)
            }
            setPlaying(false)
            showChat(ticket)
            setPlaying(true)
        }
        val first = ticket.next()
        first.emit(true)
        await { warnings.lastOrNull() == "弹幕重连中" }
        ui {
            setPlaying(false, buffering = true)
            showChat(ticket)
        }
        first.emit(true, "缓冲时丢弃")
        first.emit(false)
        await { warnings.size >= 2 }
        ui {
            assertEquals(listOf("弹幕重连中", null), warnings)
            assertEquals(1, ticket.opened.get())
            assertFalse(first.closed)
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
            setPlaying(true)
        }
        first.emit(false, "恢复后新弹幕")
        await { activeCount == 1 && frameScheduled }
        ui {
            setPlaying(false)
            assertEquals(1, activeCount)
            assertFalse(frameScheduled)
        }
        await { first.closed }
        ui {
            setPlaying(true)
            assertEquals(0, activeCount)
        }
        val second = ticket.next()
        second.emit(true)
        await { warnings.lastOrNull() == "弹幕重连中" }
        ui { configure(DanmakuStyle(enabled = false)) }
        await { second.closed && warnings.lastOrNull() == null && activeCount == 0 && !frameScheduled }
        ui { configure(DanmakuStyle()) }
        val third = ticket.next()
        ui { visibility = View.INVISIBLE }
        await { third.closed }
        ui { visibility = View.VISIBLE }
        val fourth = ticket.next()
        ui {
            stop()
            stop()
        }
        await { fourth.closed }
        ui {
            assertEquals(4, ticket.opened.get())
            assertEquals(listOf("弹幕重连中", null, "弹幕重连中", null), warnings)
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
        }
        ticket.close()
    }

    @Test fun qualityChangesKeepOneReaderAndResumeWithOnlyTheLatestTicket() {
        val first = TestTicket()
        val next = TestTicket()
        val latest = TestTicket()
        val batches = mutableListOf<List<ChatLine>>()
        ui {
            setChatListener { batches.add(it) }
            showChat(first)
        }
        val reader = first.next()
        await { reader.config?.messages == true }
        val revision = checkNotNull(reader.config).revision
        ui {
            setPlaying(false, buffering = true)
            showChat(next, previous = first)
            showChat(latest, previous = next)
            showChat(next, previous = first) // 已交接，迟到的旧请求不能覆盖最新票据。
            first.close()
            next.close()
        }
        reader.sendRows(revision)
        await { batches.size == 1 }
        ui {
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
            assertFalse(reader.closed)
            setPlaying(true)
        }
        reader.emit(false, "新画质继续")
        await { activeCount == 1 && frameScheduled }
        ui {
            assertEquals(0, next.opened.get())
            assertEquals(0, latest.opened.get())
            setPlaying(false)
        }
        await { reader.closed }
        ui { setPlaying(true) }
        val resumed = latest.next()
        resumed.emit(false, "恢复播放")
        await { activeCount == 1 }
        ui {
            assertEquals(1, first.opened.get())
            assertEquals(0, next.opened.get())
            assertEquals(1, latest.opened.get())
            stop()
        }
        await { resumed.closed }
        latest.close()
    }

    @Test fun replacingTicketWhileReaderIsOpeningDoesNotLoseTheSubscription() {
        val started = CountDownLatch(1)
        val proceed = CountDownLatch(1)
        val old = object : PlaybackTicket(NoHandle) {
            override fun chat(): ChatReader {
                started.countDown()
                check(proceed.await(5, TimeUnit.SECONDS))
                throw IllegalStateException("交接后旧票据已释放")
            }
        }
        val next = TestTicket()
        val issues = mutableListOf<String?>()
        ui {
            onChatStatusChanged = { issues.add(it) }
            showChat(old)
        }
        try {
            assertTrue(started.await(5, TimeUnit.SECONDS))
            ui { showChat(next, previous = old) }
        } finally {
            old.close()
            proceed.countDown()
        }
        val current = next.next()
        current.emit(false, "接续")
        await { activeCount == 1 }
        ui {
            assertTrue(issues.isEmpty())
            assertEquals(1, next.opened.get())
            stop()
        }
        await { current.closed }
        next.close()
    }

    @Test fun denialIsTerminalForThisRoomAndSwitchDropsOldWarning() {
        val old = TestTicket()
        val quality = TestTicket()
        val next = TestTicket()
        var warning: String? = null
        ui {
            onChatStatusChanged = { warning = it }
            showChat(old)
        }
        val denied = old.next()
        denied.deny()
        await { denied.closed && warning == "站点限制了弹幕访问" }
        ui {
            showChat(quality, previous = old)
            assertEquals("站点限制了弹幕访问", warning)
            setPlaying(false)
            assertEquals(null, warning)
            setPlaying(true)
            configure(DanmakuStyle(enabled = false))
            configure(DanmakuStyle())
            assertEquals("站点限制了弹幕访问", warning)
            showChat(next)
            assertEquals(null, warning)
        }
        val accepted = next.next()
        accepted.emit(false, "新房间")
        await { activeCount == 1 }
        ui {
            assertEquals(1, old.opened.get())
            assertEquals(0, quality.opened.get())
            assertEquals(null, warning)
            stop()
        }
        await { accepted.closed && activeCount == 0 && !frameScheduled }
        old.close()
        quality.close()
        next.close()
    }

    @Test fun mobileReplayShowsChatAndExpiringPinIndependentlyOfTheCanvas() {
        val received = mutableListOf<ChatLine>()
        ui {
            configure(DanmakuStyle(enabled = false))
            setPlaying(false)
            showDemo(5)
            setChatListener { received.addAll(it) }
            setPlaying(true)
        }
        await { received.any { it.superChat != null } && received.any { it.superChat == null } }
        ui {
            val paid = checkNotNull(received.first { it.superChat != null }.superChat)
            assertEquals(10L, paid.endTime - paid.startTime)
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
            configure(DanmakuStyle())
            setChatListener(ChatOptions(regex = listOf("置顶留言"))) { received.addAll(it) }
            received.clear()
            showDemo(5)
        }
        await { received.isNotEmpty() && activeCount > 0 }
        ui {
            assertTrue(received.all { it.superChat == null })
            assertTrue(received.first().user.isNotBlank())
            setChatListener(null)
            received.clear()
            showDemo(5)
        }
        await { activeCount > 1 }
        ui {
            assertTrue(received.isEmpty())
            stop()
        }
    }

    @Test fun enablingOverlayDuringRowDeliveryDoesNotReplayHiddenMessages() {
        val ticket = TestTicket()
        val batches = mutableListOf<List<ChatLine>>()
        val received = CountDownLatch(1)
        val release = CountDownLatch(1)
        val processed = CountDownLatch(1)
        try {
            ui {
                configure(DanmakuStyle(enabled = false))
                showChat(ticket)
                setChatListener { batches.add(it) }
            }
            val reader = ticket.next()
            await { reader.config?.messages == true }
            val revision = checkNotNull(reader.config).revision
            reader.sendRows(revision) {
                received.countDown()
                check(release.await(10, TimeUnit.SECONDS))
            }
            check(received.await(5, TimeUnit.SECONDS))
            ui { configure(DanmakuStyle(blocked = listOf("普通消息"))) }
            release.countDown()
            reader.sendRows(revision)
            // 第三批只有列表留言。接收线程读到它时，前两批的排版处理都已结束。
            reader.sendRows(revision, normal = false) { processed.countDown() }
            check(processed.await(5, TimeUnit.SECONDS))
            await { batches.size == 3 }
            ui {
                assertEquals(listOf(2, 2, 1), batches.map { it.size })
                assertEquals(1L, blockedCount)
                assertEquals(0, activeCount)
                assertEquals(1, ticket.opened.get())
            }
        } finally {
            release.countDown()
            ui { stop() }
            ticket.close()
        }
    }

    @Test fun independentListFiltersAndVisibilityShareOneSubscription() {
        val ticket = TestTicket()
        val batches = mutableListOf<List<ChatLine>>()
        ui {
            configure(DanmakuStyle(enabled = false))
            showChat(ticket)
            setChatListener(ChatOptions(blocked = listOf("列表屏蔽"))) { batches.add(it) }
        }
        val reader = ticket.next()
        await { reader.config?.messages == true }
        val first = checkNotNull(reader.config)
        assertEquals(listOf("列表屏蔽"), first.blocked)
        reader.sendRows(first.revision)
        await { batches.size == 1 }
        ui {
            assertEquals(0, activeCount)
            assertFalse(frameScheduled)
            assertEquals(listOf("访客", "嘉宾"), batches.single().map { it.user })
            assertEquals(30, batches.single().last().superChat?.price)
            configure(DanmakuStyle(blocked = listOf("普通消息")))
        }
        reader.sendRows(first.revision)
        await { batches.size == 2 && blockedCount == 1L }
        ui {
            assertEquals(0, activeCount)
            setChatListener(ChatOptions(messages = false)) { batches.add(it) }
        }
        val second = checkNotNull(reader.config)
        assertFalse(second.messages)
        reader.sendRows(first.revision)
        reader.sendRows(second.revision, normal = false)
        await { batches.size >= 3 }
        ui {
            assertEquals(3, batches.size)
            assertEquals("付费留言", batches.last().single().text)
            assertEquals(batches.first().first().sequence + 4L, batches.last().single().sequence)
            setChatListener(null)
            configure(DanmakuStyle())
        }
        reader.sendRows(second.revision)
        await { activeCount == 1 }
        ui {
            assertEquals(3, batches.size)
            assertEquals(1, ticket.opened.get())
            configure(DanmakuStyle(enabled = false))
        }
        await { reader.closed && activeCount == 0 && !frameScheduled }
        ui { stop() }
        ticket.close()
    }
}

@RunWith(AndroidJUnit4::class)
class DemoDeviceTest {
    @Test fun remoteCanSelectPressureAndChangeFontSize() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val intent = Intent(instrumentation.targetContext, DanmakuDemoActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        val demo = instrumentation.startActivitySync(intent) as DanmakuDemoActivity
        fun press(key: Int) {
            instrumentation.sendKeyDownUpSync(key)
            instrumentation.waitForIdleSync()
        }
        try {
            instrumentation.waitForIdleSync()
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            instrumentation.runOnMainSync {
                assertTrue((demo.currentFocus as TextView).text.contains("压力序列"))
            }
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            press(KeyEvent.KEYCODE_DPAD_LEFT)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            instrumentation.runOnMainSync {
                assertTrue((demo.currentFocus as TextView).text.contains("28 dp"))
            }
            press(KeyEvent.KEYCODE_DPAD_DOWN)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            instrumentation.runOnMainSync {
                assertEquals("定速 · 12 秒", (demo.currentFocus as TextView).text.toString())
            }
            press(KeyEvent.KEYCODE_DPAD_RIGHT)
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            instrumentation.runOnMainSync {
                assertEquals("诊断 · 关", (demo.currentFocus as TextView).text.toString())
            }
            repeat(3) { press(KeyEvent.KEYCODE_DPAD_RIGHT) }
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            instrumentation.runOnMainSync {
                assertEquals("启动", (demo.currentFocus as TextView).text.toString())
            }
            press(KeyEvent.KEYCODE_DPAD_CENTER)
            instrumentation.runOnMainSync {
                assertEquals("停止", (demo.currentFocus as TextView).text.toString())
            }
        } finally {
            instrumentation.runOnMainSync { demo.finish() }
        }
    }
}
