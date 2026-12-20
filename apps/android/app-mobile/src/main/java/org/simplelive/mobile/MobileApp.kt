package org.simplelive.mobile

import android.content.Context
import android.content.Intent
import android.graphics.Rect
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.view.Gravity
import android.view.SurfaceView
import android.view.View
import android.widget.FrameLayout
import android.widget.Toast
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.core.content.ContextCompat
import org.simplelive.android.AdaptiveOverlay
import org.simplelive.android.followPlayback
import org.simplelive.android.LiveApp
import org.simplelive.android.RoomLoad
import org.simplelive.android.RoomRequests
import org.simplelive.android.publicMessage
import org.simplelive.bridge.Library
import org.simplelive.danmaku.ChatLine
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.appendChat
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackFailure
import org.simplelive.player.PlaybackState
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo

internal val RoomInfo.key get() = "$site:$id"
internal val RoomInfo.name get() = anchor.ifBlank { title.ifBlank { id } }

class MobileApp : LiveApp() {
    internal val library by lazy {
        Library(filesDir.resolve("library.db").path) { notice(it.publicMessage()) }
    }
    internal var session by mutableStateOf<RoomSession?>(null)
        private set

    internal fun notice(text: String) = Toast.makeText(this, text, Toast.LENGTH_SHORT).show()

    internal fun open(room: RoomInfo?, sample: String? = null) {
        session?.close()
        val next = RoomSession(this, room, sample)
        session = next
        next.start()
    }

    internal fun exit(current: RoomSession) {
        if (session === current) {
            session = null
            current.close()
        }
    }
}

/** 每次进房只有一个播放器。Activity 和听直播服务均引用同一会话。 */
internal class RoomSession(
    private val app: MobileApp,
    initial: RoomInfo?,
    private val sample: String?
) {
    private val preferences = app.getSharedPreferences("watch", Context.MODE_PRIVATE)
    private val player = LivePlayer(app, ::changed)
    private val requests = RoomRequests()
    private val main = Handler(Looper.getMainLooper())
    private val expire = Runnable { app.exit(this) }
    private var plane: VideoPlane? = null
    // 同一个 AndroidView 暂时离开窗口时，DanmakuView 也会释放自己的消息源。
    private val window = object : View.OnAttachStateChangeListener {
        override fun onViewAttachedToWindow(v: View) { if (v === plane) updateChat() }
        override fun onViewDetachedFromWindow(v: View) { if (v === plane) unbindChat() }
    }
    private var background = false
    private var pip = false
    private var closed = false
    private var logged = false
    private val resolving get() = requests.pending != null
    private var blocked = emptyList<String>()
    private var showChat = false
    private var boundChat = false
    private var listener: ((List<ChatLine>) -> Unit)? = null

    var room by mutableStateOf(initial)
        private set
    var entry by mutableStateOf<RoomEntry?>(null)
        private set
    var phase by mutableStateOf(Phase.IDLE)
        private set
    var playback = PlaybackState()
        private set
    var status by mutableStateOf("")
        private set
    var chatStatus by mutableStateOf<String?>(null)
        private set
    var lines by mutableStateOf<List<ChatLine>>(emptyList())
        private set
    var followed by mutableStateOf(false)
        private set
    var quality by mutableStateOf(0)
        private set
    var source by mutableStateOf(0)
        private set
    var automaticSource by mutableStateOf(false)
        private set
    var enabled by mutableStateOf(preferences.getBoolean("danmaku", true))
        private set
    var messageSettings by mutableStateOf(MessageSettings.load(preferences))
        private set
    var listening by mutableStateOf(false)
        private set
    var timerAt by mutableStateOf(0L)
        private set
    var metrics by mutableStateOf("")
        private set
    var diagnostics by mutableStateOf(sample != null)
        private set
    var videoAspect = 16f / 9
        private set
    var serviceChanged: (() -> Unit)? = null
    val title get() = room?.let { it.title.ifBlank { it.name } } ?: "本地测试 · ${sample?.uppercase()}"
    val playing get() = phase == Phase.PLAYING

    fun videoBounds(): Rect? = Rect().takeIf { plane?.video?.getGlobalVisibleRect(it) == true }

    fun start() {
        player.diagnostics(diagnostics)
        loadKeywords()
        resolve()
    }

    fun loadKeywords() {
        app.library.run({ it.keywords() }) {
            if (closed || blocked == it) return@run
            blocked = it
            unbindChat()
            plane?.overlay?.configure(style())
            updateChat()
        }
    }

    private fun style() = messageSettings.style(enabled, blocked)

    fun configureMessages(value: MessageSettings) {
        if (closed || value == messageSettings) return
        val oldStyle = style()
        val old = messageSettings.chat(blocked)
        messageSettings = value
        value.save(preferences)
        val options = value.chat(blocked)
        if (old != options) {
            lines = emptyList()
            listener?.let { plane?.overlay?.setChatListener(options, it) }
        }
        val newStyle = style()
        if (oldStyle != newStyle) plane?.overlay?.configure(newStyle)
        updatePower()
    }

    private fun resolve(load: RoomLoad = RoomLoad.Open()) {
        if (closed) return
        val old = entry
        val current = room
        if (sample != null && BuildConfig.DEBUG) {
            player.demo(if (sample == "hls") "demo.m3u8" else "demo.flv")
            return
        }
        if (current == null) return
        val keep = load is RoomLoad.Select
        status = when {
            load.lowering -> "当前画质不兼容，正在尝试较低画质"
            keep -> "正在切换画质"
            else -> "正在进入直播间"
        }
        if (!keep) {
            phase = Phase.PREPARING
            player.stop()
            if (listening) player.audioOnly(background, keepOnSurfaceLoss = true)
            unbindChat()
            entry = null
            old?.ticket?.close()
        }
        requests.run(load, current, old, { error ->
            if (keep && playback.phase == Phase.FAILED && playback.canLowerQuality) {
                phase = Phase.FAILED
                status = error.publicMessage()
                updateChat()
                serviceChanged?.invoke()
            } else if (keep) {
                if (phase == Phase.FAILED) {
                    if (!refreshIfExpired()) {
                        status = if (requests.canRefresh) playback.message else error.publicMessage()
                        serviceChanged?.invoke()
                    }
                } else {
                    app.notice(error.publicMessage())
                    status = playback.message
                }
            } else {
                status = error.publicMessage()
                phase = Phase.FAILED
                serviceChanged?.invoke()
            }
        }) { result ->
            room = result.room
            entry = result
            quality = result.qualities.indexOfFirst { it.id == load.quality }.coerceAtLeast(0)
            app.library.run({ it.followed(result.room.site, result.room.id) }) {
                if (!closed && entry === result) followed = it
            }
            val handle = result.ticket
            if (handle != null) {
                if (keep && boundChat) plane?.overlay?.showChat(handle, previous = old?.ticket)
                switch(0, load !is RoomLoad.Open, (load as? RoomLoad.Select)?.lowerAfter)
                updateChat()
            } else {
                phase = Phase.FAILED
                updatePower()
                status = "请在原站完成验证"
            }
            if (keep) old?.ticket?.close()
        }
    }

    fun selectQuality(expected: RoomEntry, index: Int) {
        if (entry !== expected) return
        expected.qualities.getOrNull(index)?.let { resolve(RoomLoad.Select(it.id)) }
    }

    fun selectSource(expected: RoomEntry, index: Int) {
        if (closed || entry !== expected || index !in expected.sources.indices) return
        requests.cancel()
        switch(index, true)
    }

    private fun switch(index: Int, sameRoom: Boolean, lowerAfter: PlaybackFailure? = null) {
        val e = entry ?: return
        val stream = e.sources.getOrNull(index) ?: return
        val ticket = e.ticket ?: return
        source = index
        automaticSource = false
        phase = Phase.PREPARING
        plane?.overlay?.followPlayback(phase)
        updatePower()
        player.play(ticket, index, sameRoom, e.sources.size, stream.hls,
            sourceHls = e.sources.map { it.hls }, lowerAfter = lowerAfter)
    }

    private fun changed(state: PlaybackState) {
        if (closed || state.phase == Phase.IDLE || resolving && entry == null || requests.superseded(state)) return
        val lower = if (background || state.audioOnly) null else requests.lower(entry, quality, state)
        playback = state
        phase = if (state.phase == Phase.FAILED && (lower != null || requests.pending?.lowering == true))
            Phase.RECOVERING else state.phase
        if (!resolving) status = state.message
        source = state.sourceIndex
        automaticSource = state.recovery.sourceFallbacks > 0 &&
            (state.recovery.qualityFallbacks == 0 || state.sourceIndex != 0)
        if (state.videoAspect > 0 && state.videoAspect.isFinite()) {
            videoAspect = state.videoAspect
            plane?.aspect = videoAspect
        }
        if (diagnostics) metrics = state.diagnostics
        if (playing && !logged) room?.let { r ->
            logged = true
            app.library.run({ it.watched(r) })
        }
        if (phase == Phase.FAILED && refreshIfExpired()) return
        if (lower != null) resolve(lower)
        updateChat()
        serviceChanged?.invoke()
    }

    private fun refreshIfExpired(): Boolean {
        if (!playback.expired || !requests.canRefresh || resolving) return false
        resolve(RoomLoad.Refresh(entry?.qualities?.getOrNull(quality)?.id))
        return true
    }

    fun attach(view: VideoPlane) {
        if (closed || plane === view) return
        plane?.let { detach(it) }
        plane = view
        view.aspect = videoAspect
        player.attach(view.video)
        view.overlay.configure(style())
        view.overlay.onChatStatusChanged = { chatStatus = it }
        view.addOnAttachStateChangeListener(window)
        updateChat()
    }

    fun detach(view: VideoPlane) {
        if (plane !== view) return
        view.removeOnAttachStateChangeListener(window)
        unbindChat()
        view.overlay.onChatStatusChanged = null
        player.detach(view.video)
        plane = null
    }

    fun interactive(chat: Boolean, inPip: Boolean) {
        pip = inPip
        showChat = chat
        updateChat()
    }

    private fun unbindChat() {
        plane?.power?.stop()
        plane?.overlay?.setChatListener(null)
        plane?.overlay?.stop()
        listener = null
        boundChat = false
        chatStatus = null
    }

    private fun updatePower() {
        plane?.power?.playback(
            live = boundChat && sample == null && entry?.ticket != null,
            playing = playing,
            background = background || closed,
            pip = pip,
            listening = listening || playback.audioOnly,
            enabled = enabled,
            adaptive = messageSettings.adaptive,
        )
    }

    private fun updateChat() {
        val view = plane ?: return
        view.keepScreenOn = !background && (playing || phase == Phase.BUFFERING)
        if (background || pip || closed || !view.isAttachedToWindow) {
            if (boundChat) unbindChat()
            return
        }
        val overlay = view.overlay
        if (!boundChat) {
            overlay.setPlaying(false)
            val ticket = entry?.ticket
            when {
                sample != null -> overlay.showDemo(5)
                ticket != null -> overlay.showChat(ticket)
                else -> return
            }
            boundChat = true
        }
        if (showChat && listener == null) {
            val receive: (List<ChatLine>) -> Unit = { batch ->
                if (showChat && !pip && !background && !closed)
                    lines = lines.appendChat(batch, System.currentTimeMillis() / 1000)
            }
            listener = receive
            overlay.setChatListener(messageSettings.chat(blocked), receive)
        } else if (!showChat && listener != null) {
            listener = null
            overlay.setChatListener(null)
        }
        overlay.followPlayback(phase)
        updatePower()
    }

    fun toggleDanmaku() {
        enabled = !enabled
        preferences.edit().putBoolean("danmaku", enabled).apply()
        plane?.overlay?.configure(style())
        updatePower()
    }

    fun showDiagnostics() {
        diagnostics = !diagnostics
        player.diagnostics(diagnostics) { if (!closed && diagnostics) metrics = it }
        if (!diagnostics) metrics = ""
    }

    fun toggleFollow() {
        val current = room ?: return
        val add = !followed
        app.library.run({ it.follow(current, add) }) { if (!closed) followed = add }
    }

    fun togglePlayback() {
        when (phase) {
            Phase.PAUSED -> player.resume()
            Phase.FAILED -> resolve()
            else -> if (!resolving || entry?.ticket != null) player.pause()
        }
    }

    fun setTimer(minutes: Int) {
        scheduleStop(minutes * 60_000L)
    }

    internal fun scheduleStop(delay: Long) {
        if (closed) return
        main.removeCallbacks(expire)
        timerAt = if (delay > 0) SystemClock.elapsedRealtime() + delay else 0L
        if (delay > 0) main.postDelayed(expire, delay)
    }

    fun enableListening(enable: Boolean) {
        if (enable == listening || closed) return
        listening = enable
        val intent = Intent(app, ListeningService::class.java)
        if (enable) {
            try {
                ContextCompat.startForegroundService(app, intent)
                player.audioOnly(background, keepOnSurfaceLoss = true)
            } catch (_: RuntimeException) {
                listening = false
                app.notice("系统未允许后台播放")
            }
        } else {
            app.stopService(intent)
            player.audioOnly(false)
            if (background) player.background()
        }
        updatePower()
    }

    fun serviceEnded() {
        serviceChanged = null
        if (!closed && listening) {
            listening = false
            if (background) player.background()
            player.audioOnly(false)
            updatePower()
        }
    }

    fun prepareToLeave() {
        if (!closed && listening && !background) player.audioOnly(true, keepOnSurfaceLoss = true)
    }

    fun cancelLeave() {
        if (!closed && listening && !background) player.audioOnly(false, keepOnSurfaceLoss = true)
    }

    fun hide() {
        if (closed || background) return
        background = true
        unbindChat()
        plane?.keepScreenOn = false
        if (listening) player.audioOnly(true, keepOnSurfaceLoss = true)
        else {
            requests.suspendLoad()
            player.background()
        }
    }

    fun show() {
        if (closed || !background) return
        if (timerAt != 0L && timerAt <= SystemClock.elapsedRealtime()) return app.exit(this)
        background = false
        if (!listening) requests.pending?.let(::resolve)
        player.audioOnly(false, keepOnSurfaceLoss = listening)
        player.foreground()
        updateChat()
    }

    fun close() {
        if (closed) return
        closed = true
        main.removeCallbacksAndMessages(null)
        requests.cancel()
        plane?.let { detach(it) }
        player.close()
        entry?.ticket?.close()
        entry = null
        lines = emptyList()
        if (listening) app.stopService(Intent(app, ListeningService::class.java))
        listening = false
        serviceChanged = null
    }
}

internal class VideoPlane(context: Context) : FrameLayout(context) {
    val video = SurfaceView(context)
    val overlay = DanmakuView(context)
    val power = AdaptiveOverlay(overlay)
    var aspect = 16f / 9
        set(value) {
            if (field == value) return
            field = value
            requestLayout()
        }

    init {
        setBackgroundColor(android.graphics.Color.BLACK)
        addView(video, LayoutParams(-1, -1, Gravity.CENTER))
        addView(overlay, -1, -1)
    }

    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        power.visibility(isVisible)
    }

    override fun onDetachedFromWindow() {
        power.visibility(false)
        super.onDetachedFromWindow()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        super.onMeasure(widthMeasureSpec, heightMeasureSpec)
        val w = minOf(measuredWidth, (measuredHeight * aspect).toInt())
        val h = minOf(measuredHeight, (measuredWidth / aspect).toInt())
        video.measure(MeasureSpec.makeMeasureSpec(w, MeasureSpec.EXACTLY),
            MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY))
    }
}
