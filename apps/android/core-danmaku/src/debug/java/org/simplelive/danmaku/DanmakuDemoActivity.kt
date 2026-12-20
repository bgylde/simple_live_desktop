package org.simplelive.danmaku

import android.app.Activity
import android.content.res.ColorStateList
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.StateListDrawable
import android.os.Bundle
import android.os.Process
import android.os.SystemClock
import android.view.Gravity
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.roundToInt

/** 仅调试变体包含此页。和真实直播共用绘制、轨道、缓存与计时。 */
open class DanmakuDemoActivity : Activity() {
    private val ink = 0xff0a1321.toInt()
    private val blue = 0xff67d5ff.toInt()
    private val quiet = 0xffa7b9d2.toInt()
    private val overlay by lazy { DanmakuView(this) }
    private val counters by lazy { label(12, quiet) }
    private val phase by lazy { label(15, blue) }
    private var style = DanmakuStyle()
    private var rate = 20
    private var seed = 42L
    private var scripted = false
    private var windowSeconds = 0
    private var diagnostics = true
    private var video = 0
    private var running = false
    private var trial = 0
    private var startedAt = 0L
    private var sampleInput = false
    private var initialProcessCpu = 0L
    private var initialMainCpu = 0L
    /** 仪器测试按需订阅，普通回放不采集 CPU 时间。 */
    var onInputWindow: ((ReplayWindow) -> Unit)? = null
    private lateinit var stage: FrameLayout
    private lateinit var report: ReplayReport
    private lateinit var stopButton: TextView
    private val duration get() = if (scripted) 12 else windowSeconds

    /** TV 调试页可接入本地样本，独立组件不依赖播放器或网络。 */
    protected open val videos = listOf("无视频")
    protected open val videoInfo = ""
    protected open fun startVideo(stage: FrameLayout, choice: Int, ready: () -> Unit, failed: () -> Unit) = failed()
    protected open fun stopVideo() {}

    private fun snapshot() {
        if (diagnostics) counters.text = listOf(report.summary(), overlay.stats(), videoInfo).joinToString("\n")
    }

    private val complete = object : Runnable {
        override fun run() {
            if (!running || (!sampleInput && overlay.activeCount > 0)) return
            val remaining = startedAt + duration * 1000L - SystemClock.uptimeMillis()
            if (remaining > 0) {
                phase.removeCallbacks(this)
                phase.postDelayed(this, remaining)
                return
            }
            // finished 在最后一个轨迹批次投递后到达。即使工作线程稍晚，也不截断输入。
            if (sampleInput) {
                sampleInput = false
                onInputWindow?.invoke(ReplayWindow(
                    seed, if (scripted) null else rate, duration, style.fps,
                    SystemClock.uptimeMillis() - startedAt,
                    Process.getElapsedCpuTime() - initialProcessCpu,
                    SystemClock.currentThreadTimeMillis() - initialMainCpu,
                    report.total, overlay.blockedCount, report.frameIntervals, report.deliveries,
                    report.visiblePeak, overlay.activeCount, overlay.frameScheduled,
                    report.summary(), overlay.stats().replace('\n', ' '),
                ))
            }
            if (overlay.activeCount == 0) halt("已完成")
        }
    }

    private val refresh = object : Runnable {
        override fun run() {
            if (!running) return
            val elapsed = (SystemClock.uptimeMillis() - startedAt) / 1000
            val input = when {
                !scripted && rate == 0 -> "空闲"
                duration > 0 && elapsed >= duration -> "等待离场"
                !scripted -> "每秒 $rate 条"
                elapsed < 2 -> "空闲"
                elapsed < 7 -> "常规 · 每秒 20 条"
                elapsed < 8 -> "突发 · 每秒 1,000 条"
                elapsed < 12 -> "恢复 · 每秒 5 条"
                else -> "输入结束"
            }
            phase.text = if (diagnostics) "$input    $elapsed 秒" else "回放中 · 诊断已关闭"
            snapshot()
            if (diagnostics && (scripted || rate > 0)) {
                phase.postDelayed(this, 1000)
            }
        }
    }

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val root = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(ink)
            setPadding(dp(32), dp(10), dp(32), dp(12))
        }
        val header = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(label(22, Color.WHITE).apply {
                text = "弹幕实验室"
                typeface = Typeface.DEFAULT_BOLD
            }, LinearLayout.LayoutParams(0, -2, 1f))
            addView(phase)
        }
        root.addView(header, -1, dp(38))
        stage = FrameLayout(this).apply {
            background = GradientDrawable(
                GradientDrawable.Orientation.TL_BR,
                intArrayOf(0xff21425c.toInt(), 0xff15263b.toInt(), 0xff25203e.toInt()),
            ).apply { cornerRadius = dp(12).toFloat() }
            clipToOutline = true
            addView(this@DanmakuDemoActivity.overlay, -1, -1)
        }
        root.addView(stage, LinearLayout.LayoutParams(-1, 0, 1f))
        root.addView(counters, -1, dp(74))
        val input = LinearLayout(this)
        input.cycle(listOf(20, 50, 100, 200, 0, 5), { "每秒 $it 条" }) {
            rate = it
            scripted = false
            play()
        }
        input.cycle(listOf(42L, 7L, 2026L), { "种子 $it" }) {
            seed = it
            play()
        }
        input.control("压力序列 · 12 秒") {
            scripted = true
            play()
        }
        input.control("重新播放") { play() }
        input.control("返回") { finish() }
        root.addView(input, -1, dp(42))
        val parameters = LinearLayout(this)
        parameters.cycle(listOf(22f, 28f, 16f), { "字号 ${it.toInt()} dp" }) { update(style.copy(sizeDp = it)) }
        parameters.cycle(listOf(1f, 1.5f, 2f, 0.5f), { "速度 $it×" }) { update(style.copy(speed = it)) }
        parameters.cycle(listOf(50, 100, 25), { "区域 $it%" }) { update(style.copy(area = it / 100f)) }
        parameters.cycle(listOf(30, 60, 20), { "帧率 $it" }) { update(style.copy(fps = it)) }
        parameters.cycle(listOf(96, 0, 16), { "缓存 $it KiB" }) { update(style.copy(cacheKiB = it)) }
        root.addView(parameters, -1, dp(42))
        val run = LinearLayout(this)
        run.cycle(listOf(0, 12, 30, 60, 600, 780), { if (it == 0) "定速 · 持续" else "定速 · $it 秒" }) {
            windowSeconds = it
            scripted = false
            play()
        }
        run.cycle(listOf(true, false), { if (it) "诊断 · 开" else "诊断 · 关" }) {
            diagnostics = it
            play()
        }
        run.cycle(listOf(false, true), { if (it) "过滤全部" else "不过滤" }) {
            style = style.copy(regex = if (it) listOf(".*") else emptyList())
            play()
        }
        run.cycle(listOf(true, false), { if (it) "彩色" else "白色" }) { update(style.copy(colored = it)) }
        if (videos.size > 1) run.cycle(videos.indices.toList(), { videos[it] }) {
            video = it
            play()
        }
        stopButton = run.control("停止") {
            if (running) halt("已停止") else play()
        }
        root.addView(run, -1, dp(42))
        setContentView(root)
        input.getChildAt(0).requestFocus()
    }

    private fun update(next: DanmakuStyle) {
        style = next
        play()
    }

    private fun play() {
        reset()
        val token = trial
        running = true
        stopButton.text = "停止"
        stage.keepScreenOn = true
        phase.text = if (video == 0) "准备回放" else "等待视频首帧"
        counters.text = ""
        val ready: () -> Unit = {
            if (trial == token && startedAt == 0L) {
                report = ReplayReport(diagnostics) {
                    if (trial == token) phase.post(complete)
                }
                overlay.configure(style)
                sampleInput = onInputWindow != null && diagnostics && duration > 0
                if (sampleInput) {
                    initialProcessCpu = Process.getElapsedCpuTime()
                    initialMainCpu = SystemClock.currentThreadTimeMillis()
                }
                startedAt = SystemClock.uptimeMillis()
                overlay.showTimedReplay(if (scripted) null else rate, seed, duration, report)
                if (!scripted && rate == 0 && duration > 0) phase.postDelayed(complete, duration * 1000L)
                refresh.run()
            }
        }
        stage.post {
            if (token == trial) {
                if (video == 0) ready() else startVideo(stage, video, ready) {
                    if (token == trial) halt("视频中断")
                }
            }
        }
    }

    private fun halt(reason: String) {
        if (startedAt != 0L) {
            val elapsed = SystemClock.uptimeMillis() - startedAt
            phase.text = "$reason · $elapsed ms"
            snapshot()
        } else phase.text = reason
        reset()
        stopButton.text = "启动"
    }

    private fun reset() {
        trial++
        running = false
        sampleInput = false
        startedAt = 0L
        phase.removeCallbacks(refresh)
        phase.removeCallbacks(complete)
        overlay.stop()
        stopVideo()
        stage.keepScreenOn = false
    }

    override fun onResume() {
        super.onResume()
        play()
    }

    override fun onPause() {
        reset()
        super.onPause()
    }

    private fun dp(value: Int) = (value * resources.displayMetrics.density).roundToInt()

    private fun label(size: Int, color: Int) = TextView(this).apply {
        setTextColor(color)
        textSize = size.toFloat()
        gravity = Gravity.CENTER_VERTICAL
        includeFontPadding = false
    }

    private fun <T> LinearLayout.cycle(values: List<T>, title: (T) -> String, change: (T) -> Unit) {
        var index = 0
        control(title(values.first())) {
            index = (index + 1) % values.size
            text = title(values[index])
            change(values[index])
        }
    }

    private fun LinearLayout.control(title: String, action: TextView.() -> Unit): TextView {
        val focused = intArrayOf(android.R.attr.state_focused)
        fun box(tint: Int) = GradientDrawable().apply {
            cornerRadius = dp(9).toFloat()
            setColor(tint)
        }
        val button = label(15, Color.WHITE).apply {
            text = title
            isFocusable = true
            gravity = Gravity.CENTER
            background = StateListDrawable().apply {
                addState(focused, box(Color.WHITE))
                addState(intArrayOf(), box(0xff1a2b41.toInt()))
            }
            setTextColor(ColorStateList(arrayOf(focused, intArrayOf()), intArrayOf(ink, Color.WHITE)))
            setOnClickListener { action() }
        }
        addView(button, LinearLayout.LayoutParams(0, -1, 1f).apply {
            setMargins(dp(3), dp(3), dp(3), dp(3))
        })
        return button
    }
}
