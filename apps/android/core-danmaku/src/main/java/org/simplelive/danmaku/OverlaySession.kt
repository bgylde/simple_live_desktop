package org.simplelive.danmaku

import android.graphics.Paint
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.LruCache
import uniffi.simple_live_ffi.ChatItem
import uniffi.simple_live_ffi.ChatListConfig
import uniffi.simple_live_ffi.ChatReader
import uniffi.simple_live_ffi.ChatUpdate
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.OverlayFrame
import uniffi.simple_live_ffi.OverlayLayout
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.createOverlayLayout
import uniffi.simple_live_ffi.overlaySamples
import uniffi.simple_live_ffi.uniffiEnsureInitialized
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Semaphore
import java.util.concurrent.TimeUnit

internal sealed interface Feed {
    class Live(@Volatile var ticket: PlaybackTicket) : Feed {
        val status = ChatStatus()

        fun open(): ChatReader {
            while (true) {
                val current = ticket
                try {
                    return current.chat()
                } catch (error: IllegalStateException) {
                    // 已交接的新票据先发布，旧票据随后才关闭。只重试尚未取得句柄的交接竞态。
                    if (ticket === current) throw error
                }
            }
        }
    }
    class Replay(val rate: Int?, val seed: Long, val seconds: Int = 0, val probe: ReplayProbe? = null) : Feed
}

/** 本地回放可选的列表源。正式包不提供模拟聊天，直播始终使用 ChatReader。 */
internal fun interface ReplayRows {
    fun batch(config: ChatListConfig, items: List<ChatItem>, seed: Long, first: Long, unixSeconds: Long): ChatUpdate?
}

/** 每个布局代独占字体和测量缓存。字号、语言、样式或视口变化时整体替换。 */
internal class LayoutSpec(
    val config: OverlayConfig,
    val density: Float,
    val paint: Paint,
    val padding: Float,
    val cacheKiB: Int,
    val rasterizer: TextRasterizer? = null,
)

internal class Addition(
    val items: List<ChatItem>,
    val widthsDp: List<Float>,
    val frame: OverlayFrame,
    val motionMs: Long,
    val arrivedMs: Long,
    val rasters: Array<RasterText?>?,
)

private class Measured(val widthDp: Float, val replacement: String?)

private class Measurements(private val spec: LayoutSpec) :
    LruCache<String, Measured>((spec.cacheKiB * 1024).coerceAtLeast(1)) {
    private val hasGlyph = spec.paint::hasGlyph

    // 每条至少占 384 字节预算，最多保留 256 条。降级时还要计入替换文本。
    override fun sizeOf(key: String, value: Measured) =
        maxOf(384, 128 + 2 * key.length + (value.replacement?.let { 48 + 2 * it.length } ?: 0))

    override fun create(key: String): Measured {
        val displayed = overlayEmoji(key, hasGlyph)
        val widthDp = (spec.paint.measureText(displayed) + 2 * spec.padding) / spec.density
        return Measured(widthDp, displayed.takeUnless { it === key })
    }
}

/** 一个工作线程拥有订阅、测量和 Rust 布局句柄。主线程只取消和消费新增轨迹。 */
internal class OverlaySession(
    private val feed: Feed,
    @Volatile var spec: LayoutSpec?,
    @Volatile var clock: MotionClock,
    private val present: (Addition) -> Unit,
    @Volatile private var list: ChatListConfig?,
    private val onRows: (ChatUpdate, Long) -> Unit,
    private val notifyChat: (ChatIssue?) -> Unit,
) : Runnable {
    private val main = Handler(Looper.getMainLooper())
    private val stopped = CountDownLatch(1)
    private val deliveries = Semaphore(4)
    private val rowDeliveries = Semaphore(4)
    @Volatile private var reader: ChatReader? = null
    private var issue: ChatIssue? = null
    @Volatile private var layoutError: String? = null
    @Volatile private var latest: OverlayFrame? = null
    @Volatile private var overflow = 0L
    @Volatile private var rowOverflow = 0L
    @Volatile private var upstream = 0L
    @Volatile private var cacheBytes = 0
    private var current: LayoutSpec? = null
    private var layout: OverlayLayout? = null
    private var measurements: Measurements? = null
    private var batchId = 0L

    private val running get() = stopped.count > 0
    val blockedCount get() = latest?.blocked ?: 0L

    fun configureList(config: ChatListConfig) {
        list = config
        try {
            // 与 nextUpdate 的等待锁独立。仅替换不可变快照，正则由 Rust 接收线程编译。
            reader?.configureList(config)
        } catch (_: IllegalStateException) {
            // 订阅刚关闭，新的订阅读取最新配置。
        }
    }

    fun cancel() {
        stopped.countDown()
        // cancel 只断开订阅，不能在此等待 nextBatch 返回或释放工作线程使用中的句柄。
        try {
            reader?.cancel()
        } catch (_: IllegalStateException) {
            // 读取线程刚好已结束并关闭句柄。
        }
        main.removeCallbacksAndMessages(this)
    }

    fun stats(): String {
        val frame = latest
        val counts = if (frame == null) "" else
            "收 ${frame.received}  入场 ${frame.displayed}  过滤 ${frame.blocked}  " +
                "无效 ${frame.invalid}  过期 ${frame.expired}  限流 ${frame.limited}  " +
                "丢弃 ${overflow + upstream}  缓存 ${cacheBytes / 1024} KiB"
        val chat = if (list?.let { it.messages || it.superChats } == true) "列表丢弃 $rowOverflow" else null
        return listOfNotNull(layoutError, counts, chat).joinToString("  ")
    }

    private fun report(value: ChatIssue?) {
        if (!running || issue == value) return
        issue = value
        main.postAtTime({
            if (running) notifyChat(value)
        }, this, SystemClock.uptimeMillis())
    }

    override fun run() {
        try {
            if (!running) return
            uniffiEnsureInitialized()
            if (!running) return
            when (feed) {
                is Feed.Live -> {
                    val chat = feed.open()
                    reader = chat
                    try {
                        if (running) list?.let(chat::configureList)
                        if (running) chat.androidDouyu()?.let { wire ->
                            Thread(DouyuTransport(wire) { running }, "SimpleLive-Douyu").start()
                        }
                        while (running) {
                            // 连接、退避与重连预算由 Rust 独占。静默房间的状态通知可以没有正文。
                            val update = chat.nextUpdate()
                            // 投递聊天列表后主线程即可切换画布。不能让旧消息使用投递后的新配置。
                            val epoch = spec
                            report(if (update.reconnecting) ChatIssue.RECONNECTING else null)
                            upstream = update.batch.dropped
                            if (update.rows.isNotEmpty()) deliverRows(update)
                            submit(update.batch.items, epoch)
                        }
                    } finally {
                        reader = null
                        chat.cancel()
                        chat.close()
                    }
                }
                is Feed.Replay -> replay(feed)
            }
        } catch (error: LiveException) {
            report(error.chatIssue())
        } catch (_: IllegalStateException) {
            // 切换房间可能与旧票据的 chat 调用交错，禁止重试已经释放的票据。
            report(ChatIssue.UNAVAILABLE)
        } finally {
            releaseLayout()
        }
    }

    private fun releaseLayout() {
        layout?.close()
        current = null
        layout = null
        measurements = null
        cacheBytes = 0
    }

    private fun deliverRows(update: ChatUpdate) {
        if (!running || list?.revision != update.revision) return
        if (!rowDeliveries.tryAcquire()) {
            rowOverflow += update.rows.size
            return
        }
        val arrived = SystemClock.uptimeMillis()
        main.postAtTime({
            rowDeliveries.release()
            if (running && list?.revision == update.revision) onRows(update, arrived)
        }, this, arrived)
    }

    private fun replay(source: Feed.Replay) {
        val schedule = ReplaySchedule(source.rate, source.seconds)
        val origin = SystemClock.uptimeMillis()
        var next = 0L
        while (running && !schedule.finished(next)) {
            val elapsed = SystemClock.uptimeMillis() - origin
            val delay = schedule.delayMs(next, elapsed)
            if (delay > 0) {
                stopped.await(delay.coerceAtLeast(40), TimeUnit.MILLISECONDS)
                continue
            }
            val config = list?.takeIf { replayRows != null && (it.messages || it.superChats) }
            // 每批至多 64 行，付费留言独占一行，不进入画布。
            val count = schedule.due(next, elapsed).coerceAtMost(if (config?.superChats == true) 63 else 64)
            val items = overlaySamples(source.seed, next, count)
            val epoch = spec
            if (config != null && running) {
                replayRows?.batch(config, items, source.seed, next, System.currentTimeMillis() / 1000)
                    ?.let(::deliverRows)
            }
            submit(items, epoch)
            next += count
            source.probe?.input(next, cacheBytes)
        }
        if (running && source.probe != null) {
            // 排在最后一批轨迹后，避免在主线程已有待投递内容时提前宣告空屏。
            main.postAtTime({
                if (running) source.probe.finished()
            }, this, SystemClock.uptimeMillis())
        }
    }

    private fun submit(items: List<ChatItem>, epoch: LayoutSpec?) {
        if (!running || epoch !== spec) return
        if (epoch == null) return releaseLayout()
        if (items.isEmpty()) return
        val arrived = SystemClock.uptimeMillis()
        if (current !== epoch) {
            current = epoch
            layout?.close()
            layout = createOverlayLayout(epoch.config)
            measurements = Measurements(epoch)
            latest = null
            layoutError = if (layout == null) "弹幕配置不支持，请检查屏蔽规则" else null
        }
        val engine = layout ?: return
        val cache = measurements ?: return
        val id = ++batchId
        val accepted = engine.prepare(id, clock.now(arrived), items) ?: return
        val widths = MutableList(items.size) { 0f }
        var displayed: MutableList<ChatItem>? = null
        for (index in accepted) {
            if (!running || epoch !== spec) return
            val item = items[index]
            val measured = cache.get(item.text) ?: continue
            widths[index] = measured.widthDp
            // 原批次与聊天列表共享。仅在确有缺字时复制画布批次，测宽和绘制使用相同文字。
            val replacement = measured.replacement ?: continue
            val batch = displayed ?: items.toMutableList().also { displayed = it }
            batch[index] = item.copy(text = replacement)
        }
        cacheBytes = cache.size()
        val start = clock.now(SystemClock.uptimeMillis())
        val frame = engine.place(id, start, widths) ?: return
        latest = frame
        if (frame.added.isEmpty() || !running || epoch !== spec) return
        if (!deliveries.tryAcquire()) {
            overflow += frame.added.size
            return
        }
        // 排版结束后宽度不再变化，投递同一列表供精简绘制复用。
        val shown = displayed ?: items
        val rasters = epoch.rasterizer?.let { renderer ->
            val result = arrayOfNulls<RasterText>(items.size)
            for (motion in frame.added) {
                if (!running || epoch !== spec) {
                    deliveries.release()
                    return
                }
                val item = shown[motion.index]
                result[motion.index] = renderer.render(item.text, item.color)
            }
            result
        }
        val addition = Addition(shown, widths, frame, start, arrived, rasters)
        main.postAtTime({
            deliveries.release()
            if (running && epoch === spec) present(addition)
        }, this, SystemClock.uptimeMillis())
    }
}
