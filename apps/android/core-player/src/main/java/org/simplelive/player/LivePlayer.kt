package org.simplelive.player

import android.content.Context
import android.content.pm.ApplicationInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.SystemClock
import android.view.Surface
import android.view.SurfaceHolder
import android.view.SurfaceView
import uniffi.simple_live_ffi.PlaybackTicket
import kotlin.random.Random

/**
 * 公开方法和页面回调均在主线程。设备、焦点、网络恢复与解码器只由控制线程操作。
 * 票据归房间所有，页面在 stop 后可释放它。播放线程单独取消自己创建的读取句柄。
 */
class LivePlayer internal constructor(
    context: Context,
    private val hevcPlatform: HevcPlatform,
    private val network: PlaybackNetwork = AndroidPlaybackNetwork(context.applicationContext),
    private val muted: Boolean = false,
    private val onChange: (PlaybackState) -> Unit,
) : AutoCloseable {
    constructor(context: Context, onChange: (PlaybackState) -> Unit) :
        this(context, AndroidHevcPlatform(context.applicationContext), onChange = onChange)

    /** 仅静音这个播放器。保留音频解码和播放时钟，重试与切换后端沿用同一设置。 */
    constructor(context: Context, muted: Boolean, onChange: (PlaybackState) -> Unit) :
        this(context, AndroidHevcPlatform(context.applicationContext), muted = muted, onChange = onChange)

    private companion object {
        val hevcSamples = setOf("demo-hevc.flv", "demo-hevc-legacy.flv")
    }
    private val app = context.applicationContext
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("SimpleLive-Player").apply { start() }
    private val control = Handler(thread.looper)
    private var view: SurfaceView? = null
    private var binding: Binding? = null
    @Volatile private var revision = 0L
    private var reportRevision = 0L
    private var closed = false
    /** 页面已关闭、控制线程仍在释放输出时，旧版电视需要暂留原窗口表面。仅主线程读取。 */
    val closingOutput: Boolean get() = closed && thread.isAlive
    // 由控制线程发布不可变快照，主线程只用引用身份排除已过期的诊断请求。
    @Volatile private var state = PlaybackState()

    // 从这里开始的状态由控制线程独占。
    private val plan = PlaybackPlan()
    private val focus = AudioFocus(app, control, ::focusChanged)
    private val priority = SourcePriority()
    private var workerRevision = 0L
    private var surface: Surface? = null
    private var interrupted = false
    private var input: Input? = null
    private var backend = Backend.MEDIA3
    private var hevcSoftware = false
    private var profile = BufferProfile.BALANCED
    private var output: Output? = null
    private val releases = OutputReleases()
    private var startedOutput = false
    private var releaseWait: ReleaseWait? = null
    private var pipe: AttemptInput? = null
    private var metrics: Metrics? = null
    private var monitor = VideoMonitor()
    private var audioMonitor = AudioMonitor()
    private val route = PlaybackRoute()
    private var videoRevision = 0L
    private var diagnostics = false
    private var networkRetry: RetryDelay? = null
    private var networkCallback: NetworkWait? = null
    private var terminal: Fault? = null
    private var blockedRelease: String? = null

    private fun command(replace: Boolean = false, action: () -> Unit) {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (closed) return
        if (replace) revision++
        val version = revision
        control.post {
            workerRevision = version
            action()
        }
    }

    private inner class Binding : SurfaceHolder.Callback {
        override fun surfaceCreated(holder: SurfaceHolder) {
            if (binding !== this) return
            val next = holder.surface
            command {
                if (surface !== next) {
                    surface = next
                    updateRoute(surfaceChanged = true)
                }
            }
        }

        override fun surfaceChanged(holder: SurfaceHolder, format: Int, width: Int, height: Int) {
            surfaceCreated(holder)
        }

        override fun surfaceDestroyed(holder: SurfaceHolder) {
            if (binding !== this) return
            command {
                surface = null
                updateRoute(surfaceChanged = true)
            }
        }
    }

    fun attach(view: SurfaceView) {
        if (closed || this.view === view) return
        this.view?.let(::detach)
        this.view = view
        val callback = Binding()
        binding = callback
        view.holder.addCallback(callback)
        if (view.holder.surface.isValid) callback.surfaceCreated(view.holder)
    }

    fun detach(view: SurfaceView) {
        if (this.view !== view) return
        unbindSurface()
        command {
            surface = null
            updateRoute(surfaceChanged = true)
        }
    }

    private fun unbindSurface() {
        binding?.let { view?.holder?.removeCallback(it) }
        binding = null
        view = null
    }

    /** 听直播服务可预先允许 Surface 先于 onStop 销毁。普通后台仍由 background() 挂起。 */
    fun audioOnly(enabled: Boolean, keepOnSurfaceLoss: Boolean = false) = command {
        route.requested = enabled
        route.keepOnSurfaceLoss = keepOnSurfaceLoss
        updateRoute(surfaceChanged = false)
    }

    private fun updateRoute(surfaceChanged: Boolean) {
        val target = surface?.takeIf { it.isValid }
        val engine = output
        val changed = route.update(target != null, engine != null)
        if (!changed && (!surfaceChanged || route.audioOnly)) return
        if (engine == null || !changed) {
            // 切换显示模式不能跳过退避、网络等待或主动暂停。
            if (state.phase != Phase.RECOVERING || networkRetry != null) reconcile()
            return
        }
        monitor = VideoMonitor()
        audioMonitor = AudioMonitor()
        control.removeCallbacks(timeout)
        try {
            videoRevision++
            engine.videoSurface(if (route.audioOnly) null else checkNotNull(target))
            if (route.audioOnly && metrics?.snapshot()?.hasAudio == false) {
                recover(PlaybackIssue(FailureStage.OUTPUT, FailureReason.NO_AUDIO))
                return
            }
            control.postDelayed(timeout, 15_000)
            publish(Phase.PREPARING, if (route.audioOnly) "正在切换到听直播" else "正在恢复画面")
        } catch (_: Exception) {
            recover(PlaybackIssue(FailureStage.OUTPUT, FailureReason.FORMAT))
        }
    }

    fun play(
        ticket: PlaybackTicket,
        sourceIndex: Int = 0,
        sameRoom: Boolean = false,
        sourceCount: Int = sourceIndex + 1,
        hls: Boolean = false,
        sourceHls: List<Boolean> = emptyList(),
        lowerAfter: PlaybackFailure? = null,
        qualityChange: QualityChange = QualityChange.NONE,
        selection: SourceSelection? = null,
    ) {
        require(sourceIndex in 0 until sourceCount)
        val flags = sourceHls.toList()
        // 迟到的降档响应不能提高 revision，避免吞掉用户刚切换线路或房间的回调。
        command(replace = lowerAfter == null) {
            val options = selection?.takeIf { lowerAfter == null && flags.size == sourceCount }
            if (lowerAfter == null) {
                val order = priority.order(options, flags, backend, sourceIndex)
                plan.open(order.firstOrNull() ?: sourceIndex, sourceCount, sameRoom, qualityChange, order)
            } else if (terminal == null || input !is Input.Room || !plan.lowerQuality(lowerAfter, sourceCount)) {
                return@command
            } else {
                priority.clearActive()
            }
            input = Input.Room(ticket, SourceFormats(plan.index, hls, flags), options)
            networkRetry = null
            // 选线后若仍暂停或等待 Surface，不可将旧尝试的帧和后端报告到新线路。
            metrics = null
            terminal = null
            reconcile()
        }
    }

    fun demo(asset: String = "demo.flv") {
        require(asset == "demo.flv" || asset == "demo.m3u8" ||
            (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0 && asset in hevcSamples))
        command(replace = true) {
            input = Input.Demo(asset)
            networkRetry = null
            plan.open(0, 1)
            metrics = null
            terminal = null
            reconcile()
        }
    }

    /** 调试包本地样本专用。过期对话框、已切换的输入和真实票据都不能作用于当前播放。 */
    fun interruptDemo(session: Long, attempt: Int, waitForRestore: Boolean) = command {
        if (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return@command
        val sample = input as? Input.Demo ?: return@command
        if (!plan.current(Attempt(session, attempt)) || output == null || sample.held ||
            state.phase !in listOf(Phase.PLAYING, Phase.BUFFERING)) return@command
        if (waitForRestore) {
            sample.held = true
            reconcile()
        } else {
            // 主动终止当前管道并复用真实的输出关闭、重试预算与退避。Demo 不监听系统网络。
            recover(PlaybackIssue(FailureStage.DEMO, FailureReason.NETWORK))
        }
    }

    fun restoreDemo(session: Long, attempt: Int) = command {
        if (app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE == 0) return@command
        val sample = input as? Input.Demo ?: return@command
        if (!sample.held || plan.session != session || plan.attempt != attempt) return@command
        sample.held = false
        // 用户暂停和后台标志均保持原值，不能借恢复输入绕过。
        reconcile()
    }

    fun backend(
        value: Backend,
        buffering: BufferProfile = BufferProfile.BALANCED,
        allowHevcSoftware: Boolean = false,
        // 用户明确更改播放配置时，同步使排队的旧终态回调失效。
        restartPlayback: Boolean = false,
    ) = command(replace = restartPlayback) {
        val newSoftware = value == Backend.RUST_FLV && allowHevcSoftware
        val reconfigure = metrics?.custom == true &&
            (profile != buffering || hevcSoftware != newSoftware)
        profile = buffering
        hevcSoftware = newSoftware
        if (restartPlayback || backend != value || reconfigure) {
            val current = input as? Input.Room
            if (backend != value && current?.selection != null) {
                val flags = current.formats.flags
                val order = priority.order(current.selection, flags, value, plan.index)
                if (order.isNotEmpty()) {
                    val start = order.first()
                    plan.open(start, flags.size, sameRoom = true, sourceOrder = order)
                    input = Input.Room(current.ticket, SourceFormats(start, flags[start], flags), current.selection)
                }
            }
            backend = value
            restart()
        }
    }

    fun pause() = command(replace = true) {
        plan.paused = true
        reconcile()
    }

    fun resume() = command {
        if (plan.paused) {
            plan.paused = false
            reconcile()
        }
    }

    fun background() = command {
        if (!plan.background) {
            plan.background = true
            reconcile()
        }
    }

    fun foreground() = command {
        if (plan.background) {
            plan.background = false
            reconcile()
        }
    }

    /** 无输出时只回传报告，不能重发 FAILED 等状态触发刷新、重试或其他页面操作。 */
    fun diagnostics(enabled: Boolean, onInactiveReport: ((String) -> Unit)? = null) {
        check(Looper.myLooper() == Looper.getMainLooper())
        val request = ++reportRevision
        command {
            diagnostics = enabled
            if (!enabled) return@command
            val current = state
            if (output != null) {
                publish(current.phase, current.message)
            } else if (onInactiveReport != null && current.phase != Phase.IDLE) {
                val version = workerRevision
                val report = snapshot(current.phase, current.message).diagnostics
                main.post {
                    if (!closed && version == revision && request == reportRevision && state === current) {
                        onInactiveReport(report)
                    }
                }
            }
        }
    }

    fun retry() = command(replace = true) {
        plan.paused = false
        restart()
    }

    private fun restart() {
        networkRetry = null
        terminal = null
        metrics = null
        plan.restart()
        reconcile()
    }

    fun stop() = command(replace = true) { stopPlayback() }

    private fun stopPlayback() {
        priority.clearActive()
        networkRetry = null
        plan.stop()
        route.stop()
        input = null
        terminal = null
        metrics = null
        reconcile()
    }

    override fun close() {
        if (closed) return
        check(Looper.myLooper() == Looper.getMainLooper())
        // 直接退出不先切换到听直播。新页面无需在主线程等待旧控制线程释放设备。
        unbindSurface()
        closed = true
        revision++
        OutputReleases.shared.track(thread, SystemClock.uptimeMillis(), control = true)
        // 仅最终关闭可以越过待执行的切台与解码任务。未执行的 play 只借用页面的票据，
        // 已打开的 reader、输出、网络监听和焦点都由 stopPlayback 在控制线程统一回收。
        control.postAtFrontOfQueue {
            surface = null
            try {
                stopPlayback()
            } finally {
                releases.publishRemaining()
                thread.quit()
            }
        }
    }

    private fun focusChanged(change: Int) {
        when (change) {
            AudioManager.AUDIOFOCUS_GAIN -> {
                if (!interrupted) return
                interrupted = false
            }
            AudioManager.AUDIOFOCUS_LOSS -> plan.paused = true
            else -> interrupted = true
        }
        reconcile(focusRestored = change == AudioManager.AUDIOFOCUS_GAIN)
    }

    private fun reconcile(networkChecked: Boolean = false, focusRestored: Boolean = false) {
        releaseOutput()
        val target = surface?.takeIf { it.isValid }
        route.update(target != null, active = false)
        val blocked = plan.blocked
        val held = (input as? Input.Demo)?.held == true
        if (blocked != null || (target == null && !route.audioOnly) || terminal != null || held) {
            focus.abandon()
            interrupted = false
            val failure = terminal
            when {
                blocked != null -> publish(blocked, if (blocked == Phase.PAUSED) "已暂停" else "")
                failure != null -> publish(Phase.FAILED, failure.message)
                held -> publish(Phase.RECOVERING, "本地断流，请在故障测试中恢复输入")
                else -> publish(Phase.SUSPENDED)
            }
            return
        }
        if (interrupted) {
            publish(Phase.SUSPENDED, "等待音频焦点")
            return
        }
        // 断网尚未产生读流错误，用户已暂停或 Surface 被回收。恢复旧输入时也要等网，
        // 但没有新的失败，不扣预算。首次开流仍交给票据本身判断。
        if (!networkChecked && networkRetry == null && input is Input.Room && metrics != null && !network.available()) {
            networkRetry = RetryDelay(0)
        }
        if (workerRevision != revision) return
        networkRetry?.let { retry ->
            // 暂停、退后台和丢失 Surface 都会解绑监听，但不撤销这一次恢复的剩余退避。
            val wait = NetworkWait(retry)
            networkCallback = wait
            wait.run()
            return
        }
        // 同一实例只等自己的播放线程。仅首次获取设备时检查前一页面是否仍在退出。
        val gate = if (startedOutput) releases else OutputReleases.shared
        val now = SystemClock.uptimeMillis()
        if (gate.state(now, now) != OutputReleases.State.READY) {
            // 系统刚归还的焦点在同会话短暂等候时仍有效。保留监听器，才能收到再次失焦。
            // 暂停、取消和等待超时仍由上方的停止分支归还焦点。新会话必须等放行后再申请。
            if (!focusRestored) focus.abandon()
            releaseWait = ReleaseWait(gate, now).also { control.post(it) }
            return
        }
        if (!focus.acquire()) {
            plan.paused = true
            publish(Phase.PAUSED, "当前无法获取音频焦点")
            return
        }
        if (workerRevision != revision) return
        val current = checkNotNull(input)
        val custom = backend != Backend.MEDIA3 && !plan.compatible && when (current) {
            is Input.Room -> !current.formats.hls(plan.index)
            is Input.Demo -> current.asset.endsWith(".flv")
        }
        val key = plan.begin()
        val rustFlv = custom && backend == Backend.RUST_FLV
        val stats = Metrics(custom, rustFlv)
        metrics = stats
        monitor = VideoMonitor()
        audioMonitor = AudioMonitor()
        val source = AttemptInput(app, current, plan.index, stats)
        pipe = source
        val events = Events(key)
        publish(Phase.PREPARING, "正在连接")
        startedOutput = true
        try {
            val engine = if (custom) {
                val legacyDemo = Build.VERSION.SDK_INT < 29 && current is Input.Demo &&
                    current.asset in hevcSamples && app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE != 0
                CodecOutput(control, source, stats, events, rustFlv, profile, hevcPlatform,
                    hevcSoftware, plan.softwareOnly, legacyDemo, muted = muted)
            } else {
                val fallback = plan.compatible && backend == Backend.RUST_FLV &&
                    (current !is Input.Room || !current.formats.hlsOnly(plan.index))
                Media3Output(app, source, stats, events, releases, blockHevc = fallback,
                    hardwareHevcOnly = plan.recovery.qualityFallbacks > 0, muted = muted)
            }
            output = engine
            if (workerRevision != revision) return
            engine.start(if (route.audioOnly) null else target)
            control.postDelayed(timeout, 15_000)
            control.postDelayed(checkProgress, 1_000)
        } catch (_: Exception) {
            recover(PlaybackIssue(FailureStage.OUTPUT_START, FailureReason.FORMAT))
        }
    }

    private inner class Events(private val key: Attempt) : OutputEvents {
        private fun deliver(action: () -> Unit) {
            control.post { if (plan.current(key) && output != null) action() }
        }

        // 听直播切换保留同一输入和尝试。旧画面已经入队的回调不能确认新首帧，
        // 也不能改变新画面的缓冲状态。读流错误和结束仍然属于同一输入。
        private fun videoEvent(action: () -> Unit) {
            val version = videoRevision
            deliver { if (version == videoRevision && !route.audioOnly) action() }
        }

        override fun playing() = videoEvent {
            control.removeCallbacks(timeout)
            if (input is Input.Room) priority.presented(plan.index)
            plan.presented()
            publish(Phase.PLAYING)
        }

        override fun buffering() = videoEvent {
            if (state.phase == Phase.PLAYING) {
                monitor.buffering()
                control.postDelayed(timeout, 12_000)
                publish(Phase.BUFFERING, "正在缓冲")
            }
        }

        override fun failed(issue: PlaybackIssue) = deliver { recover(issue) }
        override fun ended() = deliver {
            if (input is Input.Demo) reconcile()
            else recover(PlaybackIssue(FailureStage.END_OF_INPUT, FailureReason.END_OF_INPUT))
        }
    }

    private val timeout = Runnable {
        val engine = output ?: return@Runnable
        val stats = metrics ?: return@Runnable
        if (workerRevision != revision) return@Runnable
        if (!route.audioOnly && surface?.isValid != true) {
            surface = null
            updateRoute(surfaceChanged = true)
            return@Runnable
        }
        recover(watchdogIssue(state.phase, stats.backend, route.audioOnly, stats.keyframeMs >= 0, engine))
    }
    private val reconnect = Runnable { if (workerRevision == revision) reconcile() }
    // 独立于诊断面板。只采样计数与时钟，不读取视频画面，也不参与帧同步。
    private val checkProgress = object : Runnable {
        override fun run() {
            val engine = output ?: return
            val stats = metrics ?: return
            if (!route.audioOnly && surface?.isValid != true) {
                surface = null
                updateRoute(surfaceChanged = true)
                if (engine === output) control.postDelayed(this, 1_000)
                return
            }
            val audioMs = try {
                engine.sample()
            } catch (_: IllegalStateException) {
                recover(PlaybackIssue(FailureStage.OUTPUT, FailureReason.FORMAT))
                return
            }
            val playing = state.phase == Phase.PLAYING
            if (route.audioOnly) {
                when (audioMonitor.sample(stats.elapsedMs(), audioMs)) {
                    AudioMonitor.Signal.PLAYING -> if (!playing) {
                        control.removeCallbacks(timeout)
                        publish(Phase.PLAYING)
                    }
                    AudioMonitor.Signal.BUFFERING -> if (playing) {
                        control.postDelayed(timeout, 12_000)
                        publish(Phase.BUFFERING, "正在缓冲")
                    }
                    AudioMonitor.Signal.STABLE -> plan.stable()
                    AudioMonitor.Signal.NONE -> Unit
                }
                if (diagnostics && playing == (state.phase == Phase.PLAYING)) publish(state.phase, state.message)
                control.postDelayed(this, 1_000)
                return
            }
            val progress = if (playing || state.phase == Phase.BUFFERING) stats.frames.progress() else null
            when (monitor.sample(stats.elapsedMs(), progress, audioMs, playing)) {
                VideoMonitor.Signal.FROZEN -> {
                    recover(PlaybackIssue(FailureStage.WATCHDOG, FailureReason.FROZEN, engine.videoFailure(Fault.FROZEN)))
                    return
                }
                VideoMonitor.Signal.STABLE -> plan.stable()
                VideoMonitor.Signal.NONE -> Unit
            }
            if (diagnostics) publish(state.phase, state.message)
            control.postDelayed(this, 1_000)
        }
    }

    private fun recover(failure: PlaybackIssue) {
        val stats = metrics ?: return
        val issue = failure.forStream(hevc = stats.hevc != null)
        val reason = issue.fault
        val previousIndex = plan.index
        if (input is Input.Room) priority.failed(previousIndex, issue)
        releaseOutput()
        focus.abandon()
        val video = input is Input.Room && !route.audioOnly && !stats.audioOnlySource
        if (!plan.recover(issue, stats.backend, video)) {
            terminal = issue.terminalFault
            publish(Phase.FAILED, issue.terminalFault.message)
            return
        }
        val delay = plan.backoffMs + Random.nextLong(120)
        if (reason == Fault.NETWORK && input is Input.Room) {
            networkRetry = RetryDelay(delay)
            reconcile()
            return
        }
        val message = when (reason) {
            Fault.HEVC_SOFTWARE -> if (plan.softwareOnly) "HEVC 硬解失败，正在尝试软解" else "正在切换兼容线路"
            Fault.HEVC_UNAVAILABLE -> "HEVC 解码不可用，正在切换兼容线路"
            Fault.FROZEN -> when {
                plan.index != previousIndex -> "画面未恢复，正在切换线路"
                issue.stage == FailureStage.VIDEO_OUTPUT -> "首帧输出超时，正在重建播放输出"
                else -> "画面停止更新，正在重建播放输出"
            }
            Fault.FORMAT -> "尝试兼容线路"
            else -> "正在重连"
        }
        publish(Phase.RECOVERING, message)
        control.postDelayed(reconnect, delay)
    }

    /** 一次监听对应唯一的计时器。网络通知和计时到点都在同一控制线程复查，至多放行一次。 */
    private inner class NetworkWait(private val delay: RetryDelay) : Runnable {
        private val registration = network.observe { control.post(this) }

        override fun run() {
            if (networkCallback !== this || workerRevision != revision) return
            control.removeCallbacks(this)
            val available = network.available()
            // 系统服务查询期间主线程可能已经发出切台、暂停或停止命令。
            if (workerRevision != revision) return
            val remaining = delay.update(SystemClock.uptimeMillis(), available)
            if (remaining == 0L || (remaining == null && registration == null)) {
                networkRetry = null
                // 系统明确断网却无法注册通知时停止，避免静默挂起或反复开流。
                if (remaining == null) terminal = Fault.NETWORK
                // 本次放行使用刚核实的结果，避免连续查询结果交替时反复进入网络等待。
                reconcile(networkChecked = true)
                return
            }
            if (remaining != null) control.postDelayed(this, remaining)
            val message = if (remaining == null) "等待网络恢复" else "正在重连"
            if (state.phase != Phase.RECOVERING || state.message != message) publish(Phase.RECOVERING, message)
        }

        fun close() {
            control.removeCallbacks(this)
            delay.update(SystemClock.uptimeMillis(), running = false)
            registration?.close()
        }
    }

    /** 只在设备尚未释放时短暂复查。暂停、切台及关闭都可以立即撤销，不占用开流预算。 */
    private inner class ReleaseWait(private val gate: OutputReleases, private val startMs: Long) : Runnable {
        private var announced = false

        override fun run() {
            if (releaseWait !== this || workerRevision != revision) return
            val now = SystemClock.uptimeMillis()
            when (gate.state(startMs, now)) {
                OutputReleases.State.WAITING -> {
                    if (!announced) {
                        announced = true
                        publish(Phase.PREPARING, "正在等待上一次播放退出")
                    }
                    control.postDelayed(this, 25)
                    return
                }
                OutputReleases.State.TIMEOUT -> {
                    terminal = Fault.OUTPUT_BUSY
                    if ((app.applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0) {
                        blockedRelease = gate.timeoutSummary(startMs, now)
                    }
                }
                OutputReleases.State.READY -> Unit
            }
            releaseWait = null
            reconcile()
        }
    }

    private fun releaseOutput() {
        releaseWait?.let { control.removeCallbacks(it) }
        releaseWait = null
        control.removeCallbacks(checkProgress)
        control.removeCallbacks(timeout)
        control.removeCallbacks(reconnect)
        networkCallback?.let { callback ->
            networkCallback = null
            callback.close()
        }
        val source = pipe
        pipe = null
        val old = output
        output = null
        try {
            source?.cancel()
        } catch (_: IllegalStateException) {
            // 读取句柄已失效也必须继续释放音视频设备。
        }
        try {
            old?.close()
        } catch (_: IllegalStateException) {
            // 设备已回收，先前尝试的回调已失效。
        }
    }

    private fun snapshot(phase: Phase, message: String): PlaybackState {
        val frames = metrics?.frames?.snapshot() ?: FrameTimes()
        val received = metrics?.receivedBytes?.get() ?: 0L
        val audioOnly = route.audioOnly && phase in listOf(Phase.PREPARING, Phase.PLAYING, Phase.BUFFERING)
        val media = metrics?.snapshot() ?: MediaDiagnostics()
        val base = metrics?.describe(frames, audioOnly, received, media).orEmpty()
        val report = plan.recovery.appendDiagnostics(base, diagnostics)
        val wait = if (diagnostics && phase == Phase.FAILED && terminal == Fault.OUTPUT_BUSY) blockedRelease else null
        return PlaybackState(
            phase, message, plan.index, "会话 ${plan.session} · 尝试 ${plan.attempt}   $report" +
                if (wait != null) "\n$wait" else "",
            plan.session, plan.attempt, phase == Phase.FAILED && terminal == Fault.EXPIRED,
            metrics?.aspect ?: 0f, frames, audioOnly, received,
            media, (input as? Input.Demo)?.held == true, plan.recovery,
            canLowerQuality = phase == Phase.FAILED && terminal != null && input is Input.Room &&
                !route.audioOnly && plan.canLowerQuality,
            canRestoreQuality = phase == Phase.FAILED && terminal != null && input is Input.Room &&
                !route.audioOnly && plan.canRestoreQuality,
        )
    }

    private fun publish(phase: Phase, message: String = "") {
        val event = snapshot(phase, message)
        state = event
        val version = workerRevision
        main.post { if (!closed && version == revision) onChange(event) }
    }
}
