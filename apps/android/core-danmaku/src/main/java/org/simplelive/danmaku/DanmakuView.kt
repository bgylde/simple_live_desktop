package org.simplelive.danmaku

import android.content.Context
import android.content.res.Configuration
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Typeface
import android.os.Build
import android.os.Looper
import android.os.SystemClock
import android.util.AttributeSet
import android.view.Choreographer
import android.view.View
import uniffi.simple_live_ffi.ChatListConfig
import uniffi.simple_live_ffi.ChatUpdate
import uniffi.simple_live_ffi.OverlayConfig
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.validOverlayPatterns
import uniffi.simple_live_ffi.uniffiEnsureInitialized
import java.util.concurrent.ArrayBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit
import kotlin.math.ceil
import kotlin.math.pow
import kotlin.math.roundToInt

data class DanmakuStyle(
    val enabled: Boolean = true,
    val sizeDp: Float = 22f,
    val speed: Float = 1f,
    val area: Float = 0.5f,
    val opacity: Float = 0.85f,
    val fps: Int = 30,
    val blocked: List<String> = emptyList(),
    val regex: List<String> = emptyList(),
    val colored: Boolean = true,
    val cacheKiB: Int = 96,
    val fontWeight: Int = 400,
) {
    companion object {
        /** 只用于持久化选择，实际帧率由当前显示器决定。 */
        const val FPS_AUTO = 0
    }
}

/** 保存设置前在工作线程检查。旧版不兼容的表达式应保留原文并提示用户。 */
fun validPatterns(regex: List<String>): Boolean {
    uniffiEnsureInitialized()
    return validOverlayPatterns(regex)
}

private fun relativeLuminance(color: Int): Float {
    if (Build.VERSION.SDK_INT >= 24) return Color.luminance(color)
    // Android 6 没有 Color.luminance，按 sRGB 反变换计算相对亮度。
    fun linear(value: Int): Double {
        val s = value / 255.0
        return if (s <= 0.04045) s / 12.92 else ((s + 0.055) / 1.055).pow(2.4)
    }
    return (0.2126 * linear(Color.red(color)) + 0.7152 * linear(Color.green(color)) +
        0.0722 * linear(Color.blue(color))).toFloat()
}

@Suppress("DEPRECATION")
internal fun Paint.applyTextLocales(config: Configuration) {
    if (Build.VERSION.SDK_INT >= 24) textLocales = config.locales else textLocale = config.locale
}

private class Sprite(
    val text: String,
    val argb: Int,
    val fromX: Float,
    val toX: Float,
    val centerY: Float,
    val width: Float,
    val start: Long,
    val duration: Long,
) {
    val darkInk = argb != Color.WHITE && relativeLuminance(argb) < 0.25f
}

// 仅主线程投递。手机旋转会替换 View，历史仍可能保留，列表键不能从 1 重新开始。
private var chatSequence = 0L

/** 叠放在 SurfaceView 与控制栏之间。公开方法均从主线程调用。 */
class DanmakuView @JvmOverloads constructor(
    context: Context,
    attrs: AttributeSet? = null,
) : View(context, attrs) {
    private val executor = ThreadPoolExecutor(
        0, 1, 10, TimeUnit.SECONDS, ArrayBlockingQueue(1),
        { task -> Thread(task, "SimpleLive-Danmaku") },
        ThreadPoolExecutor.DiscardOldestPolicy(),
    )
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG or Paint.SUBPIXEL_TEXT_FLAG)
    private val outline = Paint(paint).apply {
        style = Paint.Style.STROKE
        strokeJoin = Paint.Join.ROUND
        color = Color.BLACK
    }
    private val darkBacking = Paint().apply { color = Color.BLACK }
    private val lightBacking = Paint().apply { color = Color.WHITE }
    private var style = DanmakuStyle()
    private var currentLoad = OverlayLoad.NORMAL
    private val sprites = ArrayList<Sprite>()
    private var session: OverlaySession? = null
    private var feed: Feed? = null
    private var showing = false
    private var playing = true
    private var buffering = false
    private var chatLabel: String? = null
    private var listConfig: ChatListConfig? = null
    private var listener: ((List<ChatLine>) -> Unit)? = null
    /** 仅在主线程通知聊天降级与恢复。空值表示隐藏提示，不改变媒体播放状态。 */
    var onChatStatusChanged: ((String?) -> Unit)? = null
    private var clock = MotionClock(0, 1f)
    private var baselineOffset = 0f
    private var halfTextHeight = 0f
    private var frameInterval = 0L
    private var lastDraw = 0L
    private var queueMs = 0L
    private var late = 0L
    private var capped = 0L
    private var trimmed = 0L
    private var scheduled = false
    private var animating = false
    private val cadence = FrameCadence()
    private val refreshRate = OverlayRefresh(this, ::updateCadence)
    private var preferredHz = 0f
    private val animation = Choreographer.FrameCallback { frameNs ->
        scheduled = false
        if (playing && animating && sprites.isNotEmpty()) {
            if (cadence.due(frameNs)) invalidate() else scheduleAnimation()
        }
    }
    private val wake = Runnable {
        scheduled = false
        if (sprites.isNotEmpty() && playing) invalidate()
    }

    internal val activeCount get() = sprites.size
    internal val frameScheduled get() = scheduled
    internal val blockedCount get() = session?.blockedCount ?: 0L

    val load: OverlayLoad get() = currentLoad
    /** 当前动画调度上限。固定项和空屏仍然按需唤醒。 */
    private val targetFps get() = refreshRate.rates.target(style.fps)
    val effectiveFps: Int get() = load.fps(targetFps)
    val visibleLimit: Int get() = load.visibleLimit(targetFps)

    private fun updateCadence() {
        preferredHz = refreshRate.rates.preference(style.fps, load)
        if (sprites.isNotEmpty()) {
            cancelFrame(resetCadence = false)
            trimVisible()
            invalidate()
        }
        cadence.reset()
    }

    /** 仅更改画布负载。保留用户样式、运动时间轴、Rust 排版和聊天订阅。 */
    fun setLoad(value: OverlayLoad) {
        check(Looper.myLooper() == Looper.getMainLooper()) { "弹幕档位只能在主线程更新" }
        if (value == load) return
        currentLoad = value
        updateCadence()
    }

    private fun trimVisible() {
        val limit = visibleLimit
        if (sprites.size <= limit) return
        // 保留已经在读的较早条目，恢复时不补发已撤下的条目。
        trimmed += sprites.size - limit
        sprites.subList(limit, sprites.size).clear()
    }

    fun configure(value: DanmakuStyle) {
        val next = value.copy(
            sizeDp = value.sizeDp.coerceIn(10f, 40f),
            speed = value.speed.coerceIn(0.5f, 3f),
            area = value.area.coerceIn(0.1f, 1f),
            opacity = value.opacity.coerceIn(0.1f, 1f),
            fps = if (value.fps == DanmakuStyle.FPS_AUTO) value.fps else value.fps.coerceAtLeast(10),
            cacheKiB = value.cacheKiB.coerceIn(0, 96),
            fontWeight = value.fontWeight.coerceIn(100, 900),
            blocked = value.blocked.toList(),
            regex = value.regex.toList(),
        )
        val old = style
        style = next
        if (old.fps != next.fps) updateCadence()
        if (!old.enabled && next.enabled) (feed as? Feed.Live)?.status?.enable()
        if (old.enabled != next.enabled || old.sizeDp != next.sizeDp || old.fontWeight != next.fontWeight ||
            old.area != next.area ||
            old.blocked != next.blocked || old.regex != next.regex || old.cacheKiB != next.cacheKiB
        ) {
            refresh()
        } else if (old != next) {
            clock = clock.atSpeed(SystemClock.uptimeMillis(), if (playing) next.speed else 0f)
            session?.clock = clock
            invalidate()
        }
    }

    fun showDemo(rate: Int = 5, seed: Long = 42L) = select(Feed.Replay(rate.coerceIn(0, 1000), seed))

    internal fun showTimedReplay(rate: Int?, seed: Long, seconds: Int, probe: ReplayProbe) =
        select(Feed.Replay(rate, seed, seconds, probe))

    /** 同房选画质成功时，传入派生新票据所用的旧票据，交接完成后页面才可关闭旧票据。 */
    fun showChat(ticket: PlaybackTicket, previous: PlaybackTicket? = null) {
        val live = feed as? Feed.Live
        if (live?.ticket === ticket) return
        if (live != null && previous != null) {
            // 现有 ChatReader 独立持有订阅。只更新暂停后重新订阅所用的票据，保留封禁和退避状态。
            if (live.ticket === previous) live.ticket = ticket
        } else {
            select(Feed.Live(ticket))
        }
    }

    /** 主线程按批次更新。列表隐藏时传 null，停用列表和 SC，不影响屏幕弹幕。 */
    fun setChatListener(listener: ((List<ChatLine>) -> Unit)?) = setChatListener(ChatOptions(), listener)

    fun setChatListener(options: ChatOptions, listener: ((List<ChatLine>) -> Unit)?) {
        val enabled = listener != null && (options.messages || options.superChats)
        if (!enabled && this.listener == null) return
        this.listener = if (enabled) listener else null
        val config = ChatListConfig(
            (listConfig?.revision ?: 0L) + 1,
            enabled && options.messages,
            enabled && options.superChats,
            if (enabled) options.blocked.toList() else emptyList(),
            if (enabled) options.regex.toList() else emptyList(),
        )
        listConfig = config
        if (feed == null || (feed is Feed.Replay && replayRows == null)) return
        val active = session
        if (active != null && (style.enabled || enabled)) active.configureList(config)
        else refresh()
    }

    private fun acceptRows(update: ChatUpdate, arrivedMs: Long) {
        val consume = listener ?: return
        if (update.revision != listConfig?.revision) return
        val rows = update.lines(arrivedMs, System.currentTimeMillis() / 1000) { ++chatSequence }
        if (rows.isNotEmpty()) consume(rows)
    }

    private fun select(source: Feed) {
        endSession()
        feed = source
        refresh()
    }

    fun setPlaying(value: Boolean, buffering: Boolean = false) {
        val hold = !value && buffering && session != null && feed is Feed.Live
        if (playing == value && this.buffering == hold) return
        playing = value
        this.buffering = hold
        if (value) {
            // 直播恢复从新消息开始，暂停期间的内容不补播。
            refresh()
        } else {
            clock = clock.atSpeed(SystemClock.uptimeMillis(), 0f)
            // 缓冲期保留已有聊天，撤销旧布局，跳过测量和绘制。真正暂停时断开连接。
            if (hold) session?.spec = null else endSession()
            cancelFrame()
        }
    }

    fun stop() {
        feed = null
        playing = true
        refresh()
    }

    fun stats(): String =
        "弹幕 ${sprites.size}  帧间隔 ${frameInterval}ms  等待 ${queueMs}ms  " +
            "超时 $late  超量 $capped  收缩 $trimmed  帧回调 ${if (scheduled) 1 else 0}  " +
            "${load.label} $effectiveFps FPS 上限 $visibleLimit\n" +
            listOfNotNull(chatLabel, session?.stats()).joinToString("  ")

    @android.annotation.TargetApi(24)
    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        updateVisibility(isVisible)
    }

    override fun onWindowVisibilityChanged(visibility: Int) {
        super.onWindowVisibilityChanged(visibility)
        updateLegacyVisibility()
    }

    override fun onVisibilityChanged(changedView: View, visibility: Int) {
        super.onVisibilityChanged(changedView, visibility)
        updateLegacyVisibility()
    }

    private fun updateLegacyVisibility() {
        if (Build.VERSION.SDK_INT < 24 && isAttachedToWindow) {
            updateVisibility(isShown && windowVisibility == VISIBLE)
        }
    }

    private fun updateVisibility(isVisible: Boolean) {
        if (showing != isVisible) {
            showing = isVisible
            refresh()
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        refreshRate.attach()
        updateLegacyVisibility()
    }

    override fun onDetachedFromWindow() {
        showing = false
        stop()
        refreshRate.detach()
        super.onDetachedFromWindow()
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = refresh()

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        refreshRate.update()
        refresh()
    }

    private fun showIssue(issue: ChatIssue?) {
        if (chatLabel == issue?.label) return
        chatLabel = issue?.label
        onChatStatusChanged?.invoke(chatLabel)
    }

    private fun endSession() {
        session?.cancel()
        session = null
        executor.queue.clear()
        buffering = false
        (feed as? Feed.Live)?.status?.pause()
        showIssue(null)
    }

    private fun refresh() {
        cancelFrame()
        sprites.clear()
        invalidate()
        lastDraw = 0
        frameInterval = 0
        queueMs = 0
        capped = 0
        trimmed = 0
        late = 0
        val source = feed
        val listEnabled = listener != null && (source is Feed.Live || source is Feed.Replay && replayRows != null)
        if (!showing || (!style.enabled && !listEnabled) || source == null ||
            width == 0 || height == 0 || source is Feed.Replay && source.rate == 0
        ) {
            endSession()
            return
        }
        if (!playing) {
            if (!buffering) endSession()
            return
        }
        val status = (source as? Feed.Live)?.status
        if (status != null && !status.canSubscribe) {
            showIssue(status.issue)
            return
        }
        val spec = if (style.enabled) layoutSpec() else null
        val active = session
        val now = SystemClock.uptimeMillis()
        if (active == null) {
            clock = MotionClock(now, style.speed)
            val next = OverlaySession(source, spec, clock, ::accept, listConfig, ::acceptRows) { issue ->
                if (status != null) {
                    status.update(issue)
                    if (!status.canSubscribe) {
                        session?.cancel()
                        session = null
                    }
                    showIssue(status.issue)
                }
            }
            session = next
            executor.execute(next)
        } else {
            // 视口变化不重建聊天连接，旧布局尚未到达的批次按 spec 身份丢弃。
            clock = clock.atSpeed(now, style.speed)
            active.clock = clock
            active.spec = spec
        }
    }

    private fun layoutSpec(): LayoutSpec {
        val density = resources.displayMetrics.density
        // 同一字重同时用于工作线程测量、填充和描边，旧系统按最相近的系统字体回退。
        val weight = style.fontWeight
        paint.typeface = when {
            weight == 400 -> null
            Build.VERSION.SDK_INT >= 28 -> Typeface.create(Typeface.DEFAULT, weight, false)
            weight <= 200 -> Typeface.create("sans-serif-thin", Typeface.NORMAL)
            weight < 400 -> Typeface.create("sans-serif-light", Typeface.NORMAL)
            weight < 600 -> Typeface.create("sans-serif-medium", Typeface.NORMAL)
            weight < 800 -> Typeface.DEFAULT_BOLD
            else -> Typeface.create("sans-serif-black", Typeface.NORMAL)
        }
        outline.typeface = paint.typeface
        paint.textSize = style.sizeDp * density
        paint.applyTextLocales(resources.configuration)
        outline.applyTextLocales(resources.configuration)
        outline.textSize = paint.textSize
        outline.strokeWidth = density * 2
        val metrics = paint.fontMetrics
        baselineOffset = -(metrics.ascent + metrics.descent) / 2f
        halfTextHeight = (metrics.descent - metrics.ascent) / 2f
        val measuredHeight = (2 * halfTextHeight + outline.strokeWidth) / density
        val config = OverlayConfig(
            width / density, height / density,
            ceil(maxOf(style.sizeDp, measuredHeight / 1.4f)).toInt(),
            (style.area * 100).roundToInt(), style.blocked, style.regex,
        )
        return LayoutSpec(config, density, Paint(paint), outline.strokeWidth / 2f, style.cacheKiB)
    }

    private fun accept(batch: Addition) {
        queueMs = SystemClock.uptimeMillis() - batch.arrivedMs
        (feed as? Feed.Replay)?.probe?.delivered(queueMs)
        if (queueMs > 2000) {
            late += batch.frame.added.size
            return
        }
        val density = resources.displayMetrics.density
        val limit = visibleLimit
        val before = sprites.size
        for (motion in batch.frame.added) {
            if (sprites.size >= limit) {
                capped++
                continue
            }
            val item = batch.items[motion.index]
            sprites.add(
                Sprite(
                    item.text, item.color, motion.fromX * density, motion.toX * density,
                    motion.centerY * density, batch.widthsDp[motion.index] * density,
                    batch.motionMs, motion.durationMs,
                ),
            )
        }
        if (!animating && sprites.size > before) {
            cancelFrame()
            invalidate()
        }
    }

    private fun scheduleAnimation() {
        scheduled = true
        val delay = cadence.delayMs(System.nanoTime(), refreshRate.rates.hz)
        Choreographer.getInstance().postFrameCallbackDelayed(animation, delay)
    }

    private fun cancelFrame(resetCadence: Boolean = true) {
        if (scheduled) {
            if (animating) Choreographer.getInstance().removeFrameCallback(animation)
            else removeCallbacks(wake)
        }
        if (resetCadence) {
            cadence.reset()
            refreshRate.prefer(0f)
        }
        scheduled = false
        animating = false
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        cancelFrame(resetCadence = false)
        if (sprites.isEmpty()) {
            cadence.reset()
            refreshRate.prefer(0f)
            return
        }
        val uptime = SystemClock.uptimeMillis()
        frameInterval = if (lastDraw == 0L) 0 else uptime - lastDraw
        lastDraw = uptime
        val now = clock.now(uptime)
        val alphaByte = (style.opacity * 255).roundToInt()
        val drawOutline = load.outline
        if (drawOutline) {
            outline.alpha = alphaByte
        } else {
            darkBacking.alpha = alphaByte * 3 / 4
            lightBacking.alpha = darkBacking.alpha
        }
        val inset = outline.strokeWidth / 2f
        var earliest = Long.MAX_VALUE
        var i = 0
        while (i < sprites.size) {
            val item = sprites[i]
            val elapsed = (now - item.start).coerceAtLeast(0)
            if (elapsed >= item.duration) {
                sprites.removeAt(i)
                continue
            }
            val left = item.fromX + (item.toX - item.fromX) * elapsed / item.duration
            val x = left + inset
            val baseline = item.centerY + baselineOffset
            paint.color = if (style.colored) item.argb else Color.WHITE
            paint.alpha = alphaByte
            if (drawOutline) {
                canvas.drawText(item.text, x, baseline, outline)
            } else {
                // 宽度已含两侧描边留白。底托紧随文字，共享固定项与滚动项的轨迹。
                val backing = if (style.colored && item.darkInk) lightBacking else darkBacking
                canvas.drawRect(left, item.centerY - halfTextHeight,
                    left + item.width, item.centerY + halfTextHeight, backing)
            }
            canvas.drawText(item.text, x, baseline, paint)
            animating = animating || item.fromX != item.toX
            earliest = minOf(earliest, item.duration - elapsed)
            i++
        }
        (feed as? Feed.Replay)?.probe?.drawn(frameInterval, sprites.size)
        if (sprites.isEmpty()) lastDraw = 0
        refreshRate.prefer(if (playing && animating) preferredHz else 0f)
        if (!playing || sprites.isEmpty()) {
            cadence.reset()
            return
        }
        if (animating) {
            cadence.arm(drawingTime * 1_000_000L, effectiveFps, effectiveFps == refreshRate.rates.current)
            scheduleAnimation()
        } else {
            // 固定项只在最早的到期时间唤醒一次。
            cadence.reset()
            scheduled = true
            postDelayed(wake, clock.delayFor(earliest))
        }
    }
}
