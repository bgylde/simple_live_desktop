package org.simplelive.tv

import android.os.Bundle
import android.os.Handler
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewTreeObserver
import android.widget.TextView
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import org.junit.After
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.RequestSlot
import org.simplelive.danmaku.DanmakuStyle
import org.simplelive.danmaku.DanmakuView
import org.simplelive.player.Backend
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackState
import uniffi.simple_live_ffi.ChatBatch
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.ChatListConfig
import uniffi.simple_live_ffi.ChatReader
import uniffi.simple_live_ffi.ChatUpdate
import uniffi.simple_live_ffi.RichChatUpdate
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.QualityInfo
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.SourceInfo
import uniffi.simple_live_ffi.SourceVideoCodec
import uniffi.simple_live_ffi.StreamReader

/** 仅替换站点请求和字节来源。真实解码、遥控焦点、请求取消及弹幕线程都经过观看页。 */
@RunWith(AndroidJUnit4::class)
internal class TvRoomSwitchTest : TvPlaybackScenario() {
    private val reports = mutableListOf<String>()
    override fun report(message: String) { reports.add(message) }

    private class Ticket(private val video: ByteArray) : PlaybackTicket(NoHandle) {
        var chatRate = 0
        var codecs = emptyList<SourceVideoCodec>()
        override fun videoCodecs() = codecs
        val indices = CopyOnWriteArrayList<Int>()
        val failures = AtomicInteger()
        val unrecognized = AtomicInteger()
        val chats = AtomicInteger()
        val chatClosed = CountDownLatch(1)
        val closed = CountDownLatch(1)

        private fun AtomicInteger.consumeFailure(): Int {
            while (true) {
                val remaining = get()
                if (remaining == 0 || compareAndSet(remaining, remaining - 1)) return remaining
            }
        }

        override fun reader(index: Int): StreamReader {
            check(closed.count > 0)
            indices.add(index)
            val failure = failures.consumeFailure()
            val unsupported = unrecognized.consumeFailure() > 0
            val input = (if (unsupported) ByteArray(128 * 1024) { 0x55 } else video).inputStream()
            return object : StreamReader(NoHandle) {
                override fun open() = when (failure) {
                    3 -> throw LiveException.Expired()
                    2 -> throw LiveException.Unsupported()
                    1 -> throw LiveException.Timeout()
                    else -> "flv"
                }
                override fun failureDetail() = when (failure) {
                    2 -> "redirect_path"
                    1 -> "timeout"
                    else -> null
                }
                override fun read(maxBytes: Int): ByteArray {
                    val bytes = ByteArray(maxBytes)
                    val n = input.read(bytes)
                    return if (n == bytes.size) bytes else bytes.copyOf(n.coerceAtLeast(0))
                }
                override fun cancel() {}
            }
        }

        override fun chat(): ChatReader {
            check(closed.count > 0)
            chats.incrementAndGet()
            return object : ChatReader(NoHandle) {
                private val stop = CountDownLatch(1)
                private var next = 0
                private val started = SystemClock.uptimeMillis()
                override fun configureList(config: ChatListConfig) {}
                override fun androidDouyu() = null
                override fun nextRichUpdate() = RichChatUpdate(nextUpdate(), emptyList(), emptyList())
                override fun nextUpdate(): ChatUpdate {
                    if (chatRate > 0) {
                        val wait = started + next * 1000L / chatRate - SystemClock.uptimeMillis()
                        if (stop.await(wait, TimeUnit.MILLISECONDS)) throw LiveException.Cancelled()
                        // 每条使用不同的汉字，避免 16 句固定回放全部命中字形缓存。
                        val text = String(CharArray(8) { (0x4e00 + (next * 8 + it) % 20000).toChar() })
                        next++
                        val items = listOf(ChatItem(text, -1, "scroll"))
                        return ChatUpdate(ChatBatch(items, 0L), false, 0L, emptyList())
                    }
                    stop.await()
                    throw LiveException.Cancelled()
                }
                override fun cancel() = stop.countDown()
                override fun close() {
                    cancel()
                    super.close()
                    chatClosed.countDown()
                }
            }
        }

        override fun close() {
            super.close()
            closed.countDown()
        }
    }

    private val video by lazy { inst.targetContext.assets.open("demo.flv").use { it.readBytes() } }
    private val first by lazy { Ticket(video) }
    private val next by lazy { Ticket(video) }
    private val reopened by lazy { Ticket(video) }
    private val discarded by lazy { Ticket(video) }
    private val opens = AtomicInteger()
    private val selections = AtomicInteger()
    private val started = CountDownLatch(1)
    private val proceed = CountDownLatch(1)
    private val cancelled = CountDownLatch(1)

    private fun startRoom(sourceCount: Int = 2, reject: (() -> Throwable)? = null,
                          cancelFirstSelection: Boolean = false,
                          measureOverlay: Boolean = false,
                          qualityIds: List<String>? = null): PlaybackState {
        val room = RoomInfo("huya", "1", "本地画质切换", "测试", "", "", 0L, true)
        fun result(handle: Ticket) = RoomEntry(room,
            qualityIds?.map { QualityInfo(it, "画质 $it") }
                ?: listOf(QualityInfo("high", "高清"), QualityInfo("low", "流畅")),
            List(sourceCount) { SourceInfo("线路 ${it + 1}", false) },
            handle.apply { codecs = List(sourceCount) { SourceVideoCodec.AVC } })
        launch(room, RequestSlot {
            object : SiteRequest(NoHandle) {
                override fun openRoom(site: String, id: String) =
                    result(if (opens.incrementAndGet() == 1) first else reopened)
                override fun selectQuality(ticket: PlaybackTicket, qualityId: String): RoomEntry {
                    check(ticket === first && qualityId == (if (qualityIds == null) "low" else "2000"))
                    val order = selections.incrementAndGet()
                    started.countDown()
                    // 即使取消也交付迟到结果，验证 UI 端丢弃并关闭新票据。
                    check(proceed.await(20, TimeUnit.SECONDS))
                    if (cancelFirstSelection && order == 1) return result(discarded)
                    if (reject != null) throw reject()
                    return result(next)
                }
                override fun cancel() = cancelled.countDown()
            }
        }, muted = measureOverlay, backend = if (measureOverlay) Backend.MEDIA_CODEC else Backend.MEDIA3)
        waitFor("本地进房请求未完成", 8000) { ui { !screen.busy } }
        return playing(null, "起播").also {
            waitFor("弹幕订阅未启动") { first.chats.get() == 1 }
            // 冷启动期间可能已有自动恢复。只对稳定出画之后的手动操作断言新增尝试。
            check(it.sourceIndex in 0 until sourceCount && first.indices.last() == it.sourceIndex)
        }
    }

    /** 可选真机短测。全屏播放本地视频，窗口重绘时间另与系统的合成时间交叉核对。 */
    @Test fun fullScreenOverlayCadence() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue(args.getString("overlayPerf") == "true")
        first.chatRate = (args.getString("rate")?.toInt() ?: 20).also { require(it in 1..100) }
        val area = args.getString("area")?.toFloat() ?: 0.5f
        require(area in 0.1f..1f)
        val initial = startRoom(measureOverlay = true)
        check(initial.media.backend == Backend.MEDIA_CODEC)
        val overlay = ui {
            (screen.field("overlay") as DanmakuView).apply {
                configure(DanmakuStyle(sizeDp = 20f, area = area, fps = DanmakuStyle.FPS_AUTO))
            }
        }
        SystemClock.sleep(7_000)
        val samples = LongArray(5000)
        var count = 0
        val listener = ViewTreeObserver.OnDrawListener {
            if (count < samples.size) samples[count++] = System.nanoTime()
        }
        val start = ui {
            check(overlay.isShown && overlay.width == screen.width)
            overlay.viewTreeObserver.addOnDrawListener(listener)
            overlay.stats()
        }
        SystemClock.sleep(10_000)
        val end = ui {
            overlay.viewTreeObserver.removeOnDrawListener(listener)
            overlay.stats()
        }
        val last = state()
        check(last.phase == Phase.PLAYING && last.attempt == initial.attempt && last.session == initial.session)
        check(last.frames.submittedFrames > initial.frames.submittedFrames)
        check(count in 2 until samples.size && "帧回调 1" in start && "帧回调 1" in end)
        val intervals = (1 until count).map { (samples[it] - samples[it - 1]) / 1_000_000.0 }.sorted()
        val fps = (count - 1) * 1e9 / (samples[count - 1] - samples[0])
        inst.sendStatus(0, Bundle().apply {
            putString("stream", "\nSLTV at=${samples[0]} to=${samples[count - 1]} rate=${first.chatRate} area=$area " +
                "fps=$fps p95=${intervals[intervals.size * 95 / 100]} p99=${intervals[intervals.size * 99 / 100]} " +
                "start=$start end=$end\n")
        })
    }

    private fun showControlSummary() {
        waitFor("查看当前线路前观看页没有焦点") { ui { host.hasWindowFocus() && screen.isFocused } }
        val detail = inst.pressWatchCenter(host) { (screen.field("bar") as View).isShown }
        waitFor("确认键未打开控制栏，$detail") { ui { (screen.field("controlSummary") as View).isShown } }
    }

    private fun holdAutomaticLowering(reject: (() -> Throwable)? = null): PlaybackState {
        // 已获配菜单故意不按码率排序。降档应从原画到 2000，不是相邻的 500。
        val initial = startRoom(reject = reject, qualityIds = listOf("0", "500", "2000"))
        ui {
            val quality = (screen.field("prefs") as Preferences).quality
            quality.enabled = true
            quality.remember("huya", "0")
        }
        val index = checkNotNull(openOption(false))
        first.unrecognized.set(2)
        confirm()
        waitFor("未在两条线路都不兼容后请求降档", 12000) {
            started.count == 0L && ui { screen.busy && screen.field("phase") == Phase.RECOVERING }
        }
        val failed = state()
        check(failed.canLowerQuality && failed.session == initial.session && failed.attempt == initial.attempt + 2)
        check(first.indices.takeLast(2) == listOf(index, 1 - index))
        check(failed.recovery.sourceFallbacks == 1 && selections.get() == 1)
        check(first.chatClosed.count == 1L && first.chats.get() == 1)
        return failed
    }

    @Test fun incompatibleSourcesLowerOnceAndKeepChatAndQualityMemory() {
        val failed = holdAutomaticLowering()
        val before = checkNotNull(subscription())
        proceed.countDown()
        val recovered = playing(failed, "降档")
        check(recovered.attempt == failed.attempt + 1 && recovered.sourceIndex == 0)
        check(recovered.recovery.firstFailure == failed.recovery.firstFailure &&
            recovered.recovery.lastFailure == failed.recovery.lastFailure)
        check(recovered.recovery.qualityFallbacks == 1 && recovered.recovery.automaticRetries == 2)
        check(selections.get() == 1 && next.indices == listOf(0) && first.closed.count == 0L)
        check(before === subscription() && first.chatClosed.count == 1L && next.chats.get() == 0)
        showControlSummary()
        waitFor("控制栏未说明当前画质为自动降档") {
            ui { (screen.field("controlSummary") as TextView).text.contains("画质 2000（自动降档）") }
        }
        check(ui { (screen.field("prefs") as Preferences).quality.read("huya") == "0" })
    }

    @Test fun manualSourceCancelsPendingLowerQuality() {
        val failed = holdAutomaticLowering()
        val wanted = checkNotNull(openOption(false))
        confirm()
        check(cancelled.await(5, TimeUnit.SECONDS))
        proceed.countDown()
        check(next.closed.await(5, TimeUnit.SECONDS))
        val restored = playing(failed, "线路")
        check(restored.attempt == failed.attempt + 1 && restored.sourceIndex == wanted)
        check(restored.recovery.firstFailure == null && restored.recovery.qualityFallbacks == 0)
        check(next.indices.isEmpty() && ui { entry().ticket === first && screen.field("qualityIndex") == 0 })
    }

    @Test fun pausedLowerQualityDoesNotOpenUntilResumed() {
        val failed = holdAutomaticLowering()
        pauseDuringSelection()
        proceed.countDown()
        waitFor("暂停时没有接收降档票据") {
            ui { entry().ticket === next && !screen.busy && screen.field("phase") == Phase.PAUSED }
        }
        check(state().attempt == failed.attempt && next.indices.isEmpty())
        key(KeyEvent.KEYCODE_MEDIA_PLAY)
        val resumed = playing(failed, "恢复")
        check(resumed.attempt == failed.attempt + 1 && resumed.recovery.qualityFallbacks == 1)
        check(next.indices == listOf(0) && selections.get() == 1)
    }

    @Test fun lowerQualityDenialStopsRequestsOnWake() {
        holdAutomaticLowering { LiveException.RateLimited() }
        proceed.countDown()
        waitFor("降档限流后未停止并给出手动重试入口") {
            ui { !screen.busy && (host.currentFocus as? TextView)?.text == "重试" }
        }
        check(first.chatClosed.await(5, TimeUnit.SECONDS))
        ui { screen.background() }
        waitFor("没有挂起播放") { state().phase == Phase.SUSPENDED }
        ui { screen.foreground() }
        waitFor("唤醒后应保留失败状态") {
            state().phase == Phase.FAILED && ui { screen.field("phase") == Phase.FAILED }
        }
        check(opens.get() == 1 && selections.get() == 1 && next.indices.isEmpty())
    }

    @Test fun incompatibleLowerQualityStopsAfterFourAttempts() {
        val failed = holdAutomaticLowering()
        next.unrecognized.set(2)
        proceed.countDown()
        waitFor("恢复预算用完后未停止", 15000) {
            state().attempt == failed.attempt + 2 && ui { screen.field("phase") == Phase.FAILED && !screen.busy }
        }
        val terminal = state()
        check(terminal.session == failed.session && !terminal.canLowerQuality)
        check(terminal.recovery.automaticRetries == 3 && terminal.recovery.qualityFallbacks == 1)
        check(next.indices == listOf(0, 1) && selections.get() == 1)
    }

    @Test fun manualQualityDenialEndsPendingRecovery() {
        holdAutomaticLowering { LiveException.RateLimited() }
        check(openOption(true, targetNumber = 3) == 2)
        confirm()
        check(cancelled.await(5, TimeUnit.SECONDS))
        proceed.countDown()
        waitFor("手动改选受限后仍在恢复") {
            ui { !screen.busy && screen.field("phase") == Phase.FAILED &&
                (host.currentFocus as? TextView)?.text == "重试" }
        }
        check(selections.get() == 2 && opens.get() == 1 && first.chatClosed.await(5, TimeUnit.SECONDS))
    }

    private fun whileControlBlocked(action: () -> Unit) {
        val blocked = CountDownLatch(1)
        val release = CountDownLatch(1)
        val control = ui { checkNotNull(screen.field("player")).field("control") as Handler }
        check(control.post {
            blocked.countDown()
            release.await(15, TimeUnit.SECONDS)
        })
        try {
            check(blocked.await(5, TimeUnit.SECONDS))
            action()
        } finally {
            release.countDown()
        }
    }

    @Test fun backendChangeCancelsLowerBeforeControlThreadRestarts() {
        val failed = holdAutomaticLowering()
        fun selected(label: String) = ui {
            screen.drawers.isOpen && screen.drawers.focusedItemLabel()?.startsWith(label) == true
        }
        key(KeyEvent.KEYCODE_DPAD_RIGHT)
        waitFor("设置没有取得焦点") { selected("显示弹幕") }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        waitFor("没有选中播放器") { selected("播放器") }
        center()
        waitFor("没有选中 Media3") { selected("Media3") }
        key(KeyEvent.KEYCODE_DPAD_DOWN)
        waitFor("没有选中 MediaCodec") { selected("MediaCodec") }
        whileControlBlocked {
            center()
            check(cancelled.await(5, TimeUnit.SECONDS))
            proceed.countDown()
            check(next.closed.await(5, TimeUnit.SECONDS))
            check(ui { !screen.busy && entry().ticket === first } && first.closed.count == 1L)
        }
        val restarted = playing(failed, "更换播放器")
        check(restarted.attempt == failed.attempt + 1 && restarted.media.backend == Backend.MEDIA_CODEC)
        check(next.indices.isEmpty() && restarted.recovery.qualityFallbacks == 0)
    }

    @Test fun oldResumeFailureCannotOpenRetryAfterQualityHandoff() {
        val failed = holdAutomaticLowering()
        pauseDuringSelection()
        whileControlBlocked {
            key(KeyEvent.KEYCODE_MEDIA_PLAY)
            proceed.countDown()
            waitFor("暂停恢复过程中降档结果未交接") { ui { entry().ticket === next && !screen.busy } }
        }
        val playing = playing(failed, "恢复")
        check(playing.recovery.qualityFallbacks == 1 && playing.attempt == failed.attempt + 1)
        check(ui { (host.currentFocus as? TextView)?.text != "重试" })
    }

    @Test fun closingWhileLoweringDiscardsLateTicket() {
        holdAutomaticLowering()
        ui { screen.close() }
        check(cancelled.await(5, TimeUnit.SECONDS))
        proceed.countDown()
        check(first.closed.await(5, TimeUnit.SECONDS) && next.closed.await(5, TimeUnit.SECONDS))
        check(first.chatClosed.await(5, TimeUnit.SECONDS) && next.indices.isEmpty())
    }

    private fun holdQuality() {
        check(openOption(true) == 1)
        confirm()
        check(started.await(5, TimeUnit.SECONDS) && ui { screen.busy })
    }

    @After fun unblock() = proceed.countDown()

    private fun pauseDuringSelection() {
        key(KeyEvent.KEYCODE_MEDIA_PAUSE)
        waitFor("等待选档时没有保持暂停") { state().phase == Phase.PAUSED }
    }

    private fun expireDuringSelection() {
        holdQuality()
        pauseDuringSelection()
        first.failures.set(3)
        key(KeyEvent.KEYCODE_MEDIA_PLAY)
        waitFor("原线路未报告过期") {
            state().expired && ui { screen.field("phase") == Phase.FAILED }
        }
        check(opens.get() == 1)
        proceed.countDown()
    }

    @Test fun expiredDuringFailedQualityChangeRefreshesOnlyOnce() {
        startRoom(reject = { LiveException.Timeout() })
        reopened.failures.set(3)
        expireDuringSelection()
        waitFor("选档失败后没有补办原票据的过期刷新") {
            opens.get() == 2 && reopened.indices.isNotEmpty() && state().expired
        }
        waitFor("第二次过期没有停止并提供手动重试") {
            ui { (host.currentFocus as? TextView)?.text == "重试" }
        }
        check(opens.get() == 2 && selections.get() == 1 && reopened.indices.size == 1)
    }

    @Test fun limitedQualityStopsDeferredRefreshAndOffersRemoteRetry() {
        startRoom(reject = { LiveException.RateLimited() })
        expireDuringSelection()
        waitFor("受限后丢失失败提示或重试焦点") {
            ui {
                (screen.field("status") as TextView).text.contains("受限") &&
                    (host.currentFocus as? TextView)?.text == "重试"
            }
        }
        check(opens.get() == 1 && selections.get() == 1 && reopened.indices.isEmpty())
    }

    @Test fun interruptedSelectionKeepsPauseAndDiscardsLateTicket() {
        val original = startRoom(cancelFirstSelection = true)
        holdQuality()
        pauseDuringSelection()
        ui { screen.background() }
        check(cancelled.await(5, TimeUnit.SECONDS))
        ui { screen.foreground() }
        proceed.countDown()
        waitFor("前台没有恢复原选档请求") {
            selections.get() == 2 && ui { entry().ticket === next } && state().phase == Phase.PAUSED
        }
        check(discarded.closed.await(5, TimeUnit.SECONDS))
        check(opens.get() == 1 && discarded.indices.isEmpty() && next.indices.isEmpty())
        key(KeyEvent.KEYCODE_MEDIA_PLAY)
        val resumed = playing(original, "恢复")
        check(resumed.attempt == original.attempt + 1 && next.indices == listOf(0))
        check(ui { screen.field("qualityIndex") == 1 })
    }

    @Test fun sleepingDuringRefreshKeepsQualityByIdAndDoesNotResetRefreshBudget() {
        val room = RoomInfo("huya", "1", "过期刷新", "测试", "", "", 0L, true)
        val high = QualityInfo("high", "高清")
        val low = QualityInfo("low", "流畅")
        val fresh = Ticket(video)
        val choices = CopyOnWriteArrayList<String>()
        fun result(ticket: Ticket, updated: Boolean = false) = RoomEntry(room,
            if (updated) listOf(QualityInfo("ultra", "原画"), high, low) else listOf(high, low),
            listOf(SourceInfo("线路 1", false)), ticket)
        launch(room, RequestSlot {
            object : SiteRequest(NoHandle) {
                override fun openRoom(site: String, id: String) = when (opens.incrementAndGet()) {
                    1 -> result(first)
                    2 -> {
                        started.countDown()
                        check(proceed.await(20, TimeUnit.SECONDS))
                        result(discarded)
                    }
                    3 -> result(fresh, true)
                    else -> error("刷新次数失控")
                }
                override fun selectQuality(ticket: PlaybackTicket, qualityId: String): RoomEntry {
                    if (ticket === discarded) throw LiveException.Cancelled()
                    choices.add(qualityId)
                    return if (ticket === first) result(next) else {
                        check(ticket === fresh)
                        result(reopened, true)
                    }
                }
                override fun cancel() = cancelled.countDown()
            }
        })
        val initial = playing(null, "起播")
        val selected = switch(true, initial)
        pauseDuringSelection()
        next.failures.set(3)
        key(KeyEvent.KEYCODE_MEDIA_PLAY)
        check(started.await(6, TimeUnit.SECONDS))
        ui { screen.background() }
        check(cancelled.await(5, TimeUnit.SECONDS))
        ui { screen.foreground() }
        proceed.countDown()
        waitFor("休眠后未恢复过期刷新") { ui { !screen.busy && entry().ticket === reopened } }
        val refreshed = playing(selected, "恢复")
        check(refreshed.attempt == selected.attempt + 2 && choices == listOf("low", "low"))
        check(ui { screen.field("qualityIndex") == 2 })
        check(discarded.closed.await(5, TimeUnit.SECONDS) && fresh.closed.count == 0L)
        pauseDuringSelection()
        reopened.failures.set(3)
        key(KeyEvent.KEYCODE_MEDIA_PLAY)
        waitFor("新票据失效未给出手动重试入口") {
            ui { (host.currentFocus as? TextView)?.text == "重试" }
        }
        check(opens.get() == 3 && state().expired)
    }

    @Test fun fallbackIsVisibleAndManualSelectionClearsBothFailureRecords() {
        val initial = startRoom()
        val requested = 1 - initial.sourceIndex
        check(openOption(false) == requested)
        first.failures.set(2)
        confirm()
        val fallback = playing(initial, "线路")
        check(fallback.attempt == initial.attempt + 3 && fallback.sourceIndex == initial.sourceIndex)
        check(first.indices.takeLast(3) == listOf(requested, initial.sourceIndex, initial.sourceIndex))
        check(fallback.recovery.firstFailure?.detail == "redirect_path")
        check(fallback.recovery.lastFailure?.detail == "timeout")
        check(reports.last().endsWith("细分 timeout 首次 尝试 ${initial.attempt + 1} " +
            "线路 ${requested + 1} MEDIA3 OPEN UNSUPPORTED redirect_path"))
        fun summary() = ui { (screen.field("controlSummary") as TextView).text.toString() }
        check(openOption(false) == requested)
        check(summary().contains("线路 ${initial.sourceIndex + 1}（自动换线）"))
        confirm()
        val selected = playing(fallback, "线路")
        check(selected.sourceIndex == requested && selected.attempt == fallback.attempt + 1)
        check(selected.recovery.firstFailure == null && selected.recovery.lastFailure == null)
        showControlSummary()
        waitFor("未展示手选线路") { summary().contains("线路 ${requested + 1}") && "自动换线" !in summary() }
        check(first.chats.get() == 1 && first.chatClosed.count == 1L)
    }

    @Test fun rejectedQualityRestoresPreviousPictureWithoutAnotherSiteRequest() {
        proceed.countDown()
        val original = startRoom(sourceCount = 1)
        val chat = subscription()
        next.failures.set(2)
        check(openOption(true) == 1)
        confirm()
        val restored = playing(original, "恢复原画质")
        check(restored.recovery.qualityRestored && restored.attempt == original.attempt + 2)
        check(restored.recovery.lastFailure?.detail == "redirect_path")
        check(first.indices.takeLast(2) == listOf(0, 0) && next.indices == listOf(0))
        check(opens.get() == 1 && selections.get() == 1)
        check(ui { entry().ticket === first && screen.field("qualityIndex") == 0 })
        check(first.closed.count == 1L && next.closed.count == 0L && chat === subscription())
        ui { screen.close() }
        check(first.closed.await(5, TimeUnit.SECONDS))
    }

    @Test fun sameRoomChangesKeepChatAndResumeWithLatestTicket() {
        proceed.countDown()
        val initial = startRoom(sourceCount = 4)
        val changed = switch(true, initial, targetNumber = 2)
        val last = switch(false, changed, targetNumber = 4)
        val selected = switch(false, last, targetNumber = 2)
        check(changed.attempt == initial.attempt + 1 && changed.sourceIndex == 0)
        check(last.attempt == changed.attempt + 1 && last.sourceIndex == 3)
        check(selected.attempt == last.attempt + 1 && selected.sourceIndex == 1)
        check(next.indices == listOf(0, 3, 1))
        check(first.closed.count == 0L && first.chatClosed.count == 1L)
        check(first.chats.get() == 1 && next.chats.get() == 0)
        key(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)
        waitFor("暂停未释放弹幕") { state().phase == Phase.PAUSED && first.chatClosed.count == 0L }
        key(KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE)
        val resumed = playing(selected, "恢复")
        check(resumed.sourceIndex == 1)
        waitFor("恢复未改用最新票据") { next.chats.get() == 1 }
        ui { screen.close() }
        check(next.closed.await(5, TimeUnit.SECONDS) && next.chatClosed.await(5, TimeUnit.SECONDS))
    }

    @Test fun selectingSourceDiscardsLateQualityResponse() {
        val initial = startRoom()
        val opened = first.indices.size
        val expected = 1 - initial.sourceIndex
        holdQuality()
        val selected = switch(false, initial)
        check(cancelled.count == 0L && selected.sourceIndex == expected)
        proceed.countDown()
        check(next.closed.await(5, TimeUnit.SECONDS))
        check(state().attempt == initial.attempt + 1 && ui { entry().ticket === first })
        check(first.indices.drop(opened) == listOf(expected) && next.indices.isEmpty())
        check(first.chats.get() == 1 && first.chatClosed.count == 1L)
    }

    @Test fun openSourceDialogCannotChangeReplacementTicket() {
        val initial = startRoom()
        holdQuality()
        check(openOption(false) == 1 - initial.sourceIndex)
        proceed.countDown()
        waitFor("画质切换未完成") { ui { entry().ticket === next } && state().attempt == initial.attempt + 1 }
        confirm()
        val current = playing(initial, "画质")
        check(current.attempt == initial.attempt + 1 && current.sourceIndex == 0 && next.indices.toList() == listOf(0))
        check(first.chats.get() == 1 && first.chatClosed.count == 1L)
    }
}
