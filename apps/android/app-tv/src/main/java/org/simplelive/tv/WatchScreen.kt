package org.simplelive.tv

import org.simplelive.android.notice
import org.simplelive.android.AdaptiveOverlay
import org.simplelive.android.RoomLoad
import org.simplelive.android.RoomRequests
import org.simplelive.android.followPlayback
import org.simplelive.android.publicMessage

import org.simplelive.bridge.RequestSlot
import org.simplelive.bridge.Library

import android.graphics.Color
import android.os.Build
import android.os.SystemClock
import android.view.Gravity
import android.view.KeyEvent
import android.view.SurfaceView
import android.view.View
import android.view.ViewConfiguration
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.TextView
import androidx.core.view.isVisible
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.OverlayLoad
import org.simplelive.danmaku.overlayEmoji
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackFailure
import org.simplelive.player.PlaybackState
import org.simplelive.player.QualityChange
import org.simplelive.player.SourceSelection
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo

internal fun nextAutoSwitchChannel(channels: List<RoomInfo>, currentKey: String?): RoomInfo? {
    val live = channels.filter { it.live }
    if (live.isEmpty()) return null
    val idx = live.indexOfFirst { it.key == currentKey }
    val candidate = if (idx >= 0) live[(idx + 1) % live.size] else live.first()
    return candidate.takeIf { it.key != currentKey }
}

internal class WatchScreen(
    private val host: MainActivity,
    private val library: Library,
    private val prefs: Preferences,
    private var room: RoomInfo?,
    private val demo: String?,
    private val directory: List<RoomInfo>,
    private val favoritesPage: Int,
    request: RequestSlot = RequestSlot(),
    channelSource: ChannelSource = SavedChannels(library),
    muted: Boolean = false,
    private val exit: () -> Unit
) : FrameLayout(host) {
    private var surface = SurfaceView(host)
    private val overlay = DanmakuView(host, rasterizeText = true)
    private val power = AdaptiveOverlay(host, ::applyOverlayLoad)
    private val controlSummary = host.label("", 14, secondary)
    private val status = host.label("", 17, bold = true)
    private val chatStatus = host.label("", 13, secondary)
    private val report = host.label("", 13)
    private val bar = host.column()
    private val player = LivePlayer(host, muted, ::stateChanged)
    val closingOutput: Boolean get() = player.closingOutput
    private val requests = RoomRequests(request)
    internal val dialogs = TvDialogs(host)
    internal val drawers = WatchDrawerHost(host) { if (!closed && !bar.isVisible) requestFocus() }
    private val ok = ConfirmPress()
    private var ticket: RoomEntry? = null
    private var phase = Phase.IDLE
    // 进房被拒或只能预览时，播放器没有输入，唤醒后的空闲回调无法还原重试入口。
    private val failedBeforePlayback get() = demo == null && ticket?.ticket == null && phase == Phase.FAILED
    private enum class FollowAction(val label: String) {
        CHECKING("关注查询中"), FOLLOW("关注"), REMOVE("取消关注"), SAVING("保存中"), RETRY("重查关注")
    }
    private var followAction = FollowAction.CHECKING
    private var followButton: TextView? = null
    private var pauseButton: TextView? = null
    private val pauseLabel get() = if (phase == Phase.PAUSED) "继续" else "暂停"
    private var historyKey: String? = null
    private var channels = emptyList<RoomInfo>()
    private val scan = FavoriteChannels(channelSource) { channels = it }
    private var freshDirectory = true
    private var channelSnapshot: ChannelSelection? = null
    private var queued: RoomInfo? = null
    private var channelKey: Int? = null
    private var generation = 0
    private var qualityIndex = 0
    private var chosenQuality: String? = null
    private data class PreviousQuality(val entry: RoomEntry, val quality: Int, val source: Int)
    private var previousQuality: PreviousQuality? = null
    private var presentedSource = -1

    private fun discardPreviousQuality() {
        previousQuality?.entry?.ticket?.close()
        previousQuality = null
    }
    private var sourceIndex = 0
    private var automaticSource = false
    private var playback = PlaybackState()
    private var suspended = false
    internal val busy get() = requests.pending != null
    private var closed = false
    private var lastBack = -5000L
    private var blocked = emptyList<String>()
    private var diagnostics = false
    private var demoState: PlaybackState? = null
    private var lastReport = ""
    private var timerAt = 0L
    private var autoSwitchCheckedKey: String? = null
    private val autoSwitchTick = Runnable {
        if (!closed && !suspended && phase == Phase.PLAYING && prefs.autoSwitchInterval > 0) {
            autoSwitchToNext("已自动切换至下一个直播间")
        }
    }
    private val timer = Runnable { exit() }
    private val hide = Runnable { hideControls() }
    private val hold = Runnable {
        if (ok.consume() && hasWindowFocus() && !closed && !suspended && !bar.isVisible) toggleDanmaku()
    }
    private val tune = Runnable {
        clearQueue()?.let { next ->
            room = next
            resolve()
            scan.resume()
        }
    }

    init {
        setBackgroundColor(Color.BLACK)
        isFocusable = true
        addView(surface, LayoutParams(FILL, FILL, Gravity.CENTER))
        addView(overlay, FILL, WRAP)
        chatStatus.apply {
            background = host.box(0xdd0a1423.toInt(), 8)
            setPadding(host.dp(12), host.dp(6), host.dp(12), host.dp(6))
            visibility = GONE
        }
        addView(chatStatus, LayoutParams(WRAP, WRAP, Gravity.TOP or Gravity.END).apply {
            setMargins(host.dp(22), host.dp(18), host.dp(22), 0)
        })
        overlay.onChatStatusChanged = { issue ->
            chatStatus.text = issue.orEmpty()
            chatStatus.visibility = if (issue.isNullOrBlank() || suspended || closed) GONE else VISIBLE
        }
        status.apply {
            background = host.box(0xd2091626.toInt(), 12)
            setPadding(host.dp(22), host.dp(12), host.dp(22), host.dp(12))
        }
        addView(status, LayoutParams(WRAP, WRAP, Gravity.CENTER))
        report.apply {
            background = host.box(0xcf081323.toInt())
            isSingleLine = false
            setPadding(host.dp(12), host.dp(8), host.dp(12), host.dp(8))
            visibility = GONE
        }
        addView(report, LayoutParams(WRAP, WRAP, Gravity.TOP or Gravity.START).apply {
            setMargins(host.dp(24), host.dp(18), host.dp(24), 0)
        })
        bar.apply {
            visibility = GONE
            setPadding(host.dp(30), host.dp(18), host.dp(30), host.dp(20))
            setBackgroundColor(0xee0a1423.toInt())
        }
        addView(bar, LayoutParams(FILL, WRAP, Gravity.BOTTOM))
        addView(drawers, FILL, FILL)
        player.attach(surface)
    }

    fun start() {
        requestFocus()
        style()
        configurePlayer()
        resolve()
        if (demo == null) refreshChannels()
    }

    private fun refreshChannels() {
        // 唤醒后，目录和旧票据里的开播标志都可能过期。重新查询关注，不批量查询原推荐列表。
        val known = HashSet<String>()
        if (freshDirectory) directory.filter { it.live }.mapTo(known) { it.key }
        if (freshDirectory || phase == Phase.PLAYING) {
            ticket?.room?.takeIf { it.live }?.let { known.add(it.key) }
        }
        // 未获准播放的房间只能由用户主动重试，不能借刷新关注再次访问。
        val skip = if (!freshDirectory && (ticket?.ticket == null || playback.phase == Phase.FAILED)) room?.key else null
        scan.refresh(favoritesPage, known, paused = queued != null, skip = skip)
    }

    private fun suspendChannels() {
        scan.cancel()
        if (drawers.side == WatchDrawerHost.Side.LEFT) drawers.close(restore = false)
        if (demo != null) return
        freshDirectory = false
        channels = emptyList()
    }

    private fun style() {
        overlay.configure(prefs.style(blocked))
        updatePower()
        library.run({ it.keywords() }) {
            if (!closed) {
                blocked = it
                overlay.configure(prefs.style(it))
            }
        }
    }

    private fun updatePower() {
        // 首帧后才订阅。诊断样本始终用固定档位，暂停、切台和休眠不保留系统监听。
        power.playback(
            live = !closed && queued == null && demo == null && ticket?.ticket != null,
            playing = phase == Phase.PLAYING,
            background = suspended,
            enabled = prefs.enabled,
            adaptive = prefs.adaptiveOverlay,
        )
    }

    @android.annotation.TargetApi(24)
    override fun onVisibilityAggregated(isVisible: Boolean) {
        super.onVisibilityAggregated(isVisible)
        power.visibility(isVisible)
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        updateLegacyVisibility()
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
            power.visibility(isShown && windowVisibility == VISIBLE)
        }
    }

    override fun onDetachedFromWindow() {
        cancelConfirm()
        power.visibility(false)
        super.onDetachedFromWindow()
    }

    override fun onWindowFocusChanged(hasWindowFocus: Boolean) {
        super.onWindowFocusChanged(hasWindowFocus)
        if (!hasWindowFocus) {
            cancelConfirm()
            // 系统浮窗可能收到原本属于观看页的松键。若随即退到后台，background 会接管待播项。
            if (channelKey != null) releaseChannel()
        }
    }

    private fun stopOverlay() {
        power.stop()
        overlay.stop()
    }

    private fun message(text: String) {
        status.text = text
        status.visibility = if (text.isBlank()) GONE else VISIBLE
    }

    private fun opening() = RoomLoad.Open(room?.takeIf { demo == null }?.let { prefs.quality.read(it.site) })

    private fun resolve(load: RoomLoad = opening()) {
        if (closed || suspended) return
        val target = room.takeIf { demo == null }
        val old = ticket
        val change = load is RoomLoad.Select
        chosenQuality = null
        generation++
        hideControls()
        requests.cancel()
        message(when {
            load.lowering -> "当前画质不兼容，正在尝试较低画质"
            change -> "正在切换画质"
            else -> "正在进入直播间"
        })
        if (!change) {
            discardPreviousQuality()
            presentedSource = -1
            phase = Phase.IDLE
            playback = PlaybackState()
            demoState = null
            keepScreenOn = false
            player.stop()
            stopOverlay()
            ticket?.ticket?.close()
            ticket = null
            sourceIndex = 0
            qualityIndex = 0
        }
        if (target == null) {
            overlay.showDemo(prefs.rate)
            if (demo == "danmaku") {
                overlay.setPlaying(true)
                message("")
                showReport(true)
            } else {
                val hls = demo == "hls" || demo == "channels" && room?.id?.toIntOrNull()?.rem(2) == 0
                player.demo(if (hls) "demo.m3u8" else "demo.flv")
                showReport(true)
            }
            return
        }
        requests.run(load, target, old, { error ->
            if (change && !requests.canRefresh) discardPreviousQuality()
            if (change && restorePreviousQuality(playback)) return@run
            // 手选画质也可能取代在途的降档。失败后不能把旧终态一直显示成恢复中。
            if (change && playback.phase == Phase.FAILED && playback.canLowerQuality) {
                phase = Phase.FAILED
                overlay.followPlayback(phase)
                updatePower()
                message(error.publicMessage())
                controls()
            } else if (change) {
                // 原线路可能已暂停、失效或进入恢复。选档失败后按最新状态继续处理。
                if (phase == Phase.FAILED) {
                    presentPlayback(if (requests.canRefresh) playback.message else error.publicMessage())
                } else {
                    message(playback.message)
                    host.notice(error.publicMessage())
                }
            } else {
                phase = Phase.FAILED
                message(error.publicMessage())
                controls()
            }
        }) { result ->
            // 连续选档时中间档可能从未出画。只保留最后一张真正出画的同房票据。
            if (!change || load.lowering || result.ticket == null || old?.room?.key != result.room.key) {
                discardPreviousQuality()
            } else if (old.ticket != null && presentedSource >= 0 &&
                old.qualities.getOrNull(qualityIndex)?.id != load.quality && phase != Phase.FAILED) {
                discardPreviousQuality()
                previousQuality = PreviousQuality(old, qualityIndex, presentedSource)
            }
            room = result.room
            ticket = result
            readFollow(result)
            val handle = result.ticket
            if (handle == null) {
                phase = Phase.FAILED
                message("当前仅能预览，请在原站完成验证")
                controls()
            } else {
                qualityIndex = result.qualities.indexOfFirst { it.id == load.quality }.coerceAtLeast(0)
                if (change && !load.lowering && prefs.quality.enabled) chosenQuality = load.quality
                switchSource(0, load !is RoomLoad.Open, (load as? RoomLoad.Select)?.lowerAfter,
                    if (previousQuality != null) QualityChange.TRIAL else QualityChange.NONE)
                overlay.showChat(handle, previous = if (change) old?.ticket else null)
            }
            if (change && previousQuality?.entry !== old) old?.ticket?.close()
        }
    }

    private fun switchSource(index: Int, sameRoom: Boolean, lowerAfter: PlaybackFailure? = null,
                             change: QualityChange = QualityChange.NONE, manual: Boolean = false) {
        val entry = ticket ?: return
        val handle = entry.ticket ?: return
        val src = entry.sources.getOrNull(index) ?: return
        if (busy && sameRoom) {
            // 正在选画质时再次手选原票据的线路，以最后一次遥控操作为准。
            generation++
            requests.cancel()
        }
        if (change != QualityChange.TRIAL) discardPreviousQuality()
        presentedSource = -1
        sourceIndex = index
        automaticSource = false
        hideControls()
        phase = Phase.PREPARING
        playback = PlaybackState(phase)
        updatePower()
        overlay.followPlayback(phase)
        val selection = if (entry.sources.size > 1 && lowerAfter == null) {
            val quality = entry.qualities.getOrNull(qualityIndex)?.id.orEmpty()
            SourceSelection("${entry.room.key}:$quality", handle.videoCodecs(),
                manual || change == QualityChange.RESTORE)
        } else null
        player.play(handle, index, sameRoom, entry.sources.size, src.hls,
            sourceHls = entry.sources.map { it.hls }, lowerAfter = lowerAfter, qualityChange = change,
            selection = selection)
    }

    // 同房换档只保留票据，绝不同时持有两条媒体流。旧档恢复沿用原弹幕订阅。
    private fun restorePreviousQuality(event: PlaybackState): Boolean {
        val saved = previousQuality ?: return false
        if (!event.canRestoreQuality || busy) return false
        val failed = ticket?.ticket ?: return false
        previousQuality = null
        generation++
        chosenQuality = null
        ticket = saved.entry
        room = saved.entry.room
        readFollow(saved.entry)
        qualityIndex = saved.quality
        switchSource(saved.source, true, change = QualityChange.RESTORE)
        overlay.showChat(checkNotNull(saved.entry.ticket), previous = failed)
        failed.close()
        host.notice("所选画质不可用，正在恢复原画质")
        return true
    }

    private fun stateChanged(event: PlaybackState) {
        if (closed || suspended || event.phase == Phase.IDLE || queued != null) return
        if (failedBeforePlayback || (busy && ticket == null) || requests.superseded(event)) return
        val pending = (requests.pending as? RoomLoad.Select)?.lowerAfter
        if (pending != null && (event.session != pending.session || event.attempt != pending.attempt ||
                event.recovery.lastFailure != pending)) {
            // 用户切换了播放后端，旧故障对应的选档结果不能替换新尝试。
            requests.cancel()
        }
        if (event.phase == Phase.FAILED) {
            if (restorePreviousQuality(event)) return
            if (!busy || !event.canRestoreQuality) discardPreviousQuality()
        }
        val lower = requests.lower(ticket, qualityIndex, event)
        val changedQuality = event.recovery.qualityFallbacks != playback.recovery.qualityFallbacks
        playback = event
        if (BuildConfig.DEBUG && demo != null) demoState = event
        val fallback = !event.recovery.qualityRestored && event.recovery.sourceFallbacks > 0 &&
            (event.recovery.qualityFallbacks == 0 || event.sourceIndex != 0)
        val sourceChanged = sourceIndex != event.sourceIndex || automaticSource != fallback
        sourceIndex = event.sourceIndex
        automaticSource = fallback
        if ((sourceChanged || changedQuality) && bar.isVisible) updateControlSummary()
        // 先决定是否降档，再通知弹幕层，避免短暂的 FAILED 关闭同房订阅。
        phase = if (event.phase == Phase.FAILED && (lower != null || requests.pending?.lowering == true))
            Phase.RECOVERING else event.phase
        pauseButton?.let { if (it.text != pauseLabel) it.text = pauseLabel }
        if (phase == Phase.PLAYING) {
            autoSwitchCheckedKey = null
            scheduleAutoSwitch()
            presentedSource = event.sourceIndex
            if (bar.isVisible && event.recovery.qualityRestored) updateControlSummary()
            discardPreviousQuality()
            val target = ticket?.room
            if (target != null) chosenQuality?.let {
                chosenQuality = null
                prefs.quality.remember(target.site, it)
            }
            if (target != null && target.key != historyKey) {
                historyKey = target.key
                library.run({ it.watched(target) }) {
                    (host as? MainActivity)?.webDavAutoSync?.scheduleAfterChange()
                }
            }
            resize(event.videoAspect)
        }
        keepScreenOn = phase in listOf(Phase.PLAYING, Phase.PREPARING, Phase.BUFFERING)
        overlay.followPlayback(phase)
        updatePower()
        if (diagnostics) updateReport(event.diagnostics)
        if (lower != null) resolve(lower)
        else if (!busy) presentPlayback(event.message)
    }

    private fun presentPlayback(text: String) {
        message(text)
        if (phase == Phase.FAILED) {
            cancelAutoSwitch()
            if (playback.expired && requests.canRefresh) {
                resolve(RoomLoad.Refresh(ticket?.qualities?.getOrNull(qualityIndex)?.id))
            } else {
                controls()
                maybeAutoSwitchOnOffline()
            }
        } else if (phase == Phase.PAUSED) {
            cancelAutoSwitch()
        }
    }

    private fun resize(aspect: Float) {
        if (!aspect.isFinite() || aspect <= 0 || width <= 0 || height <= 0) return
        val w = minOf(width, (height * aspect).toInt())
        val h = minOf(height, (width / aspect).toInt())
        if (surface.layoutParams.width != w || surface.layoutParams.height != h)
            surface.layoutParams = LayoutParams(w, h, Gravity.CENTER)
    }

    private fun showReport(enabled: Boolean) {
        diagnostics = enabled
        report.visibility = if (enabled) VISIBLE else GONE
        player.diagnostics(enabled, ::updateReport)
    }

    private fun updateReport(text: String) {
        if (closed || suspended || !diagnostics) return
        lastReport = text + "\n" + overlay.stats()
        report.text = lastReport
    }

    internal fun applyOverlayLoad(load: OverlayLoad) {
        overlay.setLoad(load)
        if (bar.isVisible) updateControlSummary()
    }

    private fun updateControlSummary() {
        val load = when (overlay.load) {
            OverlayLoad.NORMAL -> null
            OverlayLoad.REDUCED -> "已减少弹幕特效与密度"
            OverlayLoad.SAVING -> "弹幕节能 ${overlay.effectiveFps} FPS，可手动调低画质"
        }
        val source = ticket?.sources?.getOrNull(sourceIndex)?.label?.let {
            if (automaticSource) "$it（自动换线）" else it
        }
        val quality = ticket?.qualities?.getOrNull(qualityIndex)?.label?.let {
            when {
                playback.recovery.qualityRestored && presentedSource >= 0 -> "$it（已恢复原画质）"
                playback.recovery.qualityFallbacks > 0 -> "$it（自动降档）"
                else -> it
            }
        }
        val line = listOfNotNull(load, room?.name, quality, source)
            .joinToString("   ·   ")
        controlSummary.text = overlayEmoji(line, controlSummary.paint::hasGlyph)
            .ifEmpty { "确认键操作　长按切换弹幕　返回键收起" }
    }

    private fun showFollow(action: FollowAction) {
        followAction = action
        // 保留按钮与焦点。按下确认后若状态发生变化，松键不能触发新操作。
        followButton?.apply {
            isPressed = false
            text = action.label
            isClickable = action != FollowAction.CHECKING && action != FollowAction.SAVING
        }
    }

    private fun readFollow(entry: RoomEntry) {
        showFollow(FollowAction.CHECKING)
        library.run({ it.followed(entry.room.site, entry.room.id) }, failed = {
            if (!closed && ticket === entry) showFollow(FollowAction.RETRY)
        }) { followed ->
            if (!closed && ticket === entry) showFollow(if (followed) FollowAction.REMOVE else FollowAction.FOLLOW)
        }
    }

    private fun changeFollow(entry: RoomEntry) {
        if (closed || suspended || queued != null || ticket !== entry) return
        val enable = when (followAction) {
            FollowAction.FOLLOW -> true
            FollowAction.REMOVE -> false
            FollowAction.RETRY -> return readFollow(entry)
            else -> return
        }
        showFollow(FollowAction.SAVING)
        library.run({ it.follow(entry.room, enable) }, failed = { error ->
            if (!closed && ticket === entry) {
                showFollow(FollowAction.RETRY)
                if (!suspended && queued == null) host.notice(error.publicMessage())
            }
        }) {
            if (closed) return@run
            (host as? MainActivity)?.webDavAutoSync?.scheduleAfterChange()
            if (ticket === entry) {
                showFollow(if (enable) FollowAction.REMOVE else FollowAction.FOLLOW)
                if (!suspended && queued == null) host.notice(if (enable) "已关注" else "已取消关注")
            }
            if (!suspended) refreshChannels()
        }
    }

    private fun controls(preferred: String? = null) {
        if (closed || suspended) return
        cancelConfirm()
        bar.visibility = VISIBLE
        bar.removeAllViews()
        followButton = null
        pauseButton = null
        val current = room
        val target = ticket
        val title = current?.title?.ifBlank { current.name } ?: when (demo) {
            "hls" -> "HLS · 本地测试"
            "hevc" -> "HEVC · 增强 FLV"
            "hevc-legacy" -> "HEVC · 旧式 FLV"
            "danmaku" -> "弹幕回放"
            else -> "FLV · 本地测试"
        }
        bar.addView(host.label("", 20, bold = true).apply { text = overlayEmoji(title, paint::hasGlyph) })
        bar.gap(6)
        updateControlSummary()
        bar.addView(controlSummary)
        bar.gap(14)
        val actions = host.row()
        var focus: View? = null
        var previous: View? = null
        fun addButton(button: TextView) {
            button.id = View.generateViewId()
            previous?.let {
                actions.gap(8)
                it.nextFocusDownId = button.id
                button.nextFocusUpId = it.id
            }
            previous = button
            if (preferred == button.text) focus = button
            actions.addView(button)
        }
        fun button(text: String, click: () -> Unit) = host.action(text, true) {
            hideControls()
            click()
        }.also(::addButton)
        if (phase == Phase.FAILED) button("重试") { resolve(RoomLoad.Open()) }
        else if (demo != "danmaku") pauseButton = button(pauseLabel, ::pauseOrResume)
        if (current != null && target != null) {
            followButton = host.action(followAction.label, true) { changeFollow(target) }.also(::addButton)
            showFollow(followAction)
        }
        if (target?.ticket != null) {
            val epoch = generation
            fun choose(title: String, labels: List<String>, selected: Int, buttonText: String, apply: (Int) -> Unit) {
                if (labels.isEmpty()) return host.notice("暂时没有可选项")
                drawers.openRightMenu(
                    title = title,
                    initialIndex = selected.coerceAtLeast(0),
                    restore = { controls(buttonText) },
                ) {
                    labels.mapIndexed { index, label ->
                        WatchDrawerHost.DrawerEntry(
                            title = label,
                            selected = index == selected,
                        ) {
                            drawers.close(restore = false)
                            if (closed || suspended || queued != null) return@DrawerEntry
                            if (target !== ticket || epoch != generation) {
                                host.notice("播放状态已变化，请重新选择")
                            } else {
                                apply(index)
                            }
                        }
                    }
                }
            }
            button("画质") {
                choose("清晰度", target.qualities.map { it.label }, qualityIndex, "画质") {
                    resolve(RoomLoad.Select(target.qualities[it].id))
                }
            }
            button("线路") {
                choose("播放线路", target.sources.map { it.label }, sourceIndex, "线路") {
                    switchSource(it, true, manual = true)
                }
            }
        }
        button(if (prefs.enabled) "关闭弹幕" else "开启弹幕", ::toggleDanmaku)
        button("设置") { settings { controls("设置") } }
        if (BuildConfig.DEBUG && localVideo() && demoState != null) button("故障测试", ::faults)
        button(if (diagnostics) "收起诊断" else "诊断") { showReport(!diagnostics) }
        if (diagnostics) button("导出") { host.exportMetrics(lastReport) }
        button("定时") { sleepTimer { controls("定时") } }
        button("退出", exit)
        bar.addView(HorizontalScrollView(host).apply {
            isFocusable = false
            isHorizontalScrollBarEnabled = false
            addView(actions)
        }, FILL, WRAP)
        if (!drawers.isOpen) (focus ?: actions.getChildAt(0)).requestFocus()
        extendControls()
    }

    private fun localVideo() = ticket == null && (demo == "flv" || demo == "hls" || demo == "channels")

    private fun configurePlayer(restart: Boolean = false) {
        if (restart) discardPreviousQuality()
        if (restart && requests.pending?.lowering == true) {
            // 先取消旧故障的选档，再投递配置。等待控制线程回调会让迟到票据抢先交接。
            generation++
            requests.cancel()
        }
        player.backend(prefs.backend, prefs.bufferProfile, prefs.allowHevcSoftware, restart)
    }

    private fun faults() {
        if (!BuildConfig.DEBUG || !localVideo() || queued != null || busy) return
        val captured = demoState ?: return
        val epoch = generation
        val options = mutableListOf<Pair<String, () -> Unit>>()
        if (captured.demoInputHeld) {
            options += "恢复输入" to { player.restoreDemo(captured.session, captured.attempt) }
        } else if (phase == Phase.PLAYING || phase == Phase.BUFFERING) {
            options += "断流一次并重连" to { player.interruptDemo(captured.session, captured.attempt, false) }
            options += "断流，等待手动恢复" to { player.interruptDemo(captured.session, captured.attempt, true) }
        }
        options += "重建 Surface" to {
            val old = surface
            val params = LayoutParams(old.layoutParams.width, old.layoutParams.height, Gravity.CENTER)
            player.detach(old)
            removeView(old)
            surface = SurfaceView(host)
            addView(surface, 0, params)
            player.attach(surface)
        }
        drawers.openRightMenu("本地播放故障测试", restore = { controls("故障测试") }) {
            options.map { (label, run) ->
                WatchDrawerHost.DrawerEntry(title = label) {
                    drawers.close(restore = false)
                    if (closed || suspended || queued != null || busy || !localVideo()) return@DrawerEntry
                    val latest = demoState
                    if (epoch != generation || latest?.session != captured.session ||
                        latest.attempt != captured.attempt || latest.demoInputHeld != captured.demoInputHeld
                    ) {
                        host.notice("播放状态已变化，请重新选择")
                        return@DrawerEntry
                    }
                    run()
                }
            }
        }
    }

    private fun extendControls() {
        removeCallbacks(hide)
        if (phase != Phase.FAILED) postDelayed(hide, 7000)
    }

    private fun hideControls() {
        removeCallbacks(hide)
        followButton = null
        pauseButton = null
        bar.visibility = GONE
        if (!drawers.isOpen) requestFocus()
    }

    private fun sleepTimer(restore: (() -> Unit)? = null) {
        val options = listOf(0, 15, 30, 45, 60, 90, 120)
        val left = timerAt - SystemClock.elapsedRealtime()
        val currentMinutes = if (left <= 0) 0 else -1
        val title = if (left <= 0) "定时关闭" else "剩余 ${left / 60000 + 1} 分钟"
        val subtitle = if (left <= 0) "到达设定时间后自动退出直播间" else "选择新的时间或关闭定时"
        drawers.openRightMenu(title, subtitle, restore = restore) {
            options.map { minutes ->
                WatchDrawerHost.DrawerEntry(
                    title = if (minutes == 0) "关闭定时" else "$minutes 分钟",
                    selected = minutes == currentMinutes,
                ) {
                    drawers.close(restore = false)
                    removeCallbacks(timer)
                    val delay = minutes * 60000L
                    timerAt = if (delay == 0L) 0L else SystemClock.elapsedRealtime() + delay
                    if (delay > 0) postDelayed(timer, delay)
                    host.notice(if (delay > 0) "$minutes 分钟后退出" else "已关闭定时")
                }
            }
        }
    }

    private fun settings(parent: (() -> Unit)? = null) {
        var oldRate = prefs.rate
        var oldBackend = prefs.backend
        var oldBuffer = prefs.bufferProfile
        var oldSoftware = prefs.allowHevcSoftware
        fun applyChanged() {
            if (!closed) {
                val restart = demo == null && (oldBackend != prefs.backend ||
                    oldBuffer != prefs.bufferProfile || oldSoftware != prefs.allowHevcSoftware)
                oldRate = prefs.rate
                oldBackend = prefs.backend
                oldBuffer = prefs.bufferProfile
                oldSoftware = prefs.allowHevcSoftware
                configurePlayer(restart = restart)
                style()
                if (demo != null) overlay.showDemo(prefs.rate)
                drawers.refreshCurrent()
            }
        }
        fun buildOptions(): List<PlaybackOption> = prefs.playbackOptions(
            dialogs = dialogs,
            demo = demo != null,
            includeMigration = false,
            onCancel = {},
            pending = dialogs::pending,
            onModalDismiss = { drawers.refreshCurrent() },
            changed = ::applyChanged,
        )
        drawers.openRightMenu(
            title = "播放与弹幕",
            subtitle = "左侧画面与弹幕实时预览，调整不自动关闭",
            restore = parent,
        ) {
            buildOptions().map { opt ->
                val spec = opt.choiceSpec
                WatchDrawerHost.DrawerEntry(
                    title = opt.title,
                    value = opt.value,
                    isSwitch = opt.isSwitch,
                    checked = opt.checked,
                    hasSubmenu = opt.hasSubmenu,
                ) {
                    if (spec != null) {
                        val keyTitle = opt.title
                        drawers.pushPage(
                            title = spec.title,
                            subtitle = spec.subtitle,
                            initialIndex = spec.selected.coerceAtLeast(0),
                        ) {
                            val liveSpec = buildOptions().firstOrNull { it.title == keyTitle }?.choiceSpec ?: spec
                            liveSpec.labels.mapIndexed { idx, label ->
                                WatchDrawerHost.DrawerEntry(
                                    title = label,
                                    selected = idx == liveSpec.selected,
                                ) {
                                    liveSpec.onPick(idx)
                                    drawers.refreshCurrent()
                                }
                            }
                        }
                    } else {
                        opt.select()
                    }
                }
            }
        }
    }

    private fun toggleDanmaku() {
        prefs.toggleDanmaku()
        overlay.configure(prefs.style(blocked))
        updatePower()
        host.notice(if (prefs.enabled) "弹幕已开启" else "弹幕已关闭")
    }

    private fun pauseOrResume() {
        if (phase == Phase.PAUSED) player.resume()
        else if (phase != Phase.FAILED && (!busy || ticket?.ticket != null)) player.pause()
    }

    private fun available() = channels.ifEmpty { if (freshDirectory) directory.filter { it.live } else emptyList() }

    private fun scheduleAutoSwitch() {
        cancelAutoSwitch()
        val minutes = prefs.autoSwitchInterval
        if (minutes <= 0 || demo != null || closed || suspended || phase != Phase.PLAYING) return
        postDelayed(autoSwitchTick, minutes * 60_000L)
    }

    private fun cancelAutoSwitch() {
        removeCallbacks(autoSwitchTick)
    }

    private fun autoSwitchToNext(prefix: String) {
        val next = nextAutoSwitchChannel(available(), room?.key)
        if (next == null) {
            host.notice("暂无其他开播的关注直播间")
            return
        }
        host.notice("$prefix：${next.anchor.ifBlank { next.id }}")
        room = next
        autoSwitchCheckedKey = null
        resolve()
        scan.resume()
    }

    private fun maybeAutoSwitchOnOffline() {
        if (!prefs.autoSwitchOnOffline || demo != null || closed || suspended) return
        val current = room ?: return
        if (autoSwitchCheckedKey == current.key) return
        autoSwitchCheckedKey = current.key
        library.run({
            val req = uniffi.simple_live_ffi.SiteRequest()
            try {
                req.liveStatus(current.site, current.id)
            } finally {
                req.close()
            }
        }, failed = { /* 网络故障不触发自动换台 */ }) { live ->
            if (!closed && !suspended && room?.key == current.key && !live) {
                autoSwitchToNext("当前主播已下播，已自动切换")
            }
        }
    }

    private fun noChannels() = host.notice(
        if (freshDirectory) "没有可切换的频道" else "暂无已确认开播的关注，请稍后重试或返回目录刷新"
    )

    private fun clearQueue(): RoomInfo? {
        removeCallbacks(tune)
        val next = queued
        queued = null
        channelKey = null
        channelSnapshot = null
        return next
    }

    private fun queue(next: RoomInfo, key: Int? = null) {
        if (closed || suspended) return
        requests.cancel()
        removeCallbacks(tune)
        if (queued == null) {
            discardPreviousQuality()
            scan.pause()
            player.stop()
            stopOverlay()
            keepScreenOn = false
        }
        queued = next
        channelKey = key
        val label = if (demo == "channels") next.title else next.name
        message("即将切换到　" + overlayEmoji(label, status.paint::hasGlyph))
        if (key == null) {
            channelSnapshot = null
            post(tune)
        }
    }

    private fun channel(step: Int, key: Int) {
        if (closed || suspended) return
        // 关注开播状态会分批回填。长按和松手后 270 ms 内的连按沿用第一次选台的顺序。
        val selection = channelSnapshot ?: ChannelSelection(available(), queued ?: room)
        val next = selection.move(step) ?: return noChannels()
        channelSnapshot = selection
        queue(next, key)
    }

    private fun channels() {
        val list = available()
        if (list.isEmpty()) return noChannels()
        drawers.openChannels(
            title = if (channels.isEmpty()) "当前列表" else "正在直播的关注",
            rooms = list,
            currentKey = room?.key,
            demo = demo == "channels",
        ) { next ->
            queue(next)
        }
    }

    private fun releaseChannel() {
        channelKey = null
        postDelayed(tune, 270)
    }

    private fun cancelConfirm() {
        removeCallbacks(hold)
        ok.cancel()
    }

    private fun confirm(event: KeyEvent) {
        val timeout = ViewConfiguration.getLongPressTimeout().toLong()
        if (event.action == KeyEvent.ACTION_DOWN) {
            if (event.repeatCount == 0) {
                ok.begin(event.keyCode)
                // 按下到达时已经积压了一个长按周期，松键也可能仍在队列里。
                // 此时只凭系统长按标志或松键时间判定。正常到达的无重复按键仍用计时兜底。
                if (SystemClock.uptimeMillis() - event.eventTime < timeout) postDelayed(hold, timeout)
            }
            if (event.isLongPress && ok.consume(event.keyCode)) {
                removeCallbacks(hold)
                toggleDanmaku()
            }
        } else if (event.action == KeyEvent.ACTION_UP && ok.consume(event.keyCode)) {
            removeCallbacks(hold)
            if (event.isCanceled) return
            // 主线程忙时，松键也可能先于计时任务送达。
            if (event.eventTime - event.downTime >= timeout) toggleDanmaku() else controls()
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent) = key(event) || super.dispatchKeyEvent(event)

    private fun mediaKey(code: Int, first: Boolean): Boolean {
        // 控制栏打开时媒体键仍控制当前视频。排队切台已停掉旧输入，不能再操作它。
        val ready = first && queued == null && (ticket?.ticket != null || localVideo())
        when (code) {
            KeyEvent.KEYCODE_MEDIA_PLAY_PAUSE -> if (ready) pauseOrResume()
            KeyEvent.KEYCODE_MEDIA_PLAY -> if (ready) player.resume()
            KeyEvent.KEYCODE_MEDIA_PAUSE -> if (ready) player.pause()
            KeyEvent.KEYCODE_MEDIA_STOP -> if (first) exit()
            else -> return false
        }
        return true
    }

    private fun key(event: KeyEvent): Boolean {
        if (closed || suspended) return false
        val code = event.keyCode
        val down = event.action == KeyEvent.ACTION_DOWN
        val first = down && event.repeatCount == 0
        if (event.action == KeyEvent.ACTION_UP && code == channelKey) {
            if (event.isCanceled) {
                clearQueue()
                resolve()
                scan.resume()
            } else releaseChannel()
            return true
        }
        if (first) {
            cancelConfirm()
            // 切台时立即打开浮层，先落定最后选中的频道。否则对话框会截走松键，
            // 或延迟切台任务会在用户操作控制栏期间重置焦点。
            if (queued != null) when (code) {
                KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER,
                KeyEvent.KEYCODE_MENU, KeyEvent.KEYCODE_DPAD_LEFT, KeyEvent.KEYCODE_DPAD_RIGHT -> tune.run()
            }
        }
        if (code == KeyEvent.KEYCODE_MENU) {
            if (first) {
                when {
                    drawers.isOpen -> drawers.close(restore = false)
                    bar.isVisible -> hideControls()
                    else -> settings()
                }
            }
            return true
        }
        if (mediaKey(code, first)) return true
        if (drawers.isOpen) return false
        if (bar.isVisible) extendControls()
        if (bar.isVisible) return false
        when (code) {
            KeyEvent.KEYCODE_DPAD_CENTER, KeyEvent.KEYCODE_ENTER, KeyEvent.KEYCODE_NUMPAD_ENTER -> confirm(event)
            KeyEvent.KEYCODE_DPAD_DOWN, KeyEvent.KEYCODE_CHANNEL_DOWN ->
                if (first || down && channelKey == code) channel(1, code)
            KeyEvent.KEYCODE_DPAD_UP, KeyEvent.KEYCODE_CHANNEL_UP ->
                if (first || down && channelKey == code) channel(-1, code)
            KeyEvent.KEYCODE_DPAD_LEFT -> if (first) channels()
            KeyEvent.KEYCODE_DPAD_RIGHT -> if (first) settings()
            else -> return false
        }
        return true
    }

    fun back() {
        cancelConfirm()
        when {
            drawers.back() -> Unit
            bar.isVisible -> hideControls()
            prefs.doubleBack && SystemClock.elapsedRealtime() - lastBack > 2000 -> {
                lastBack = SystemClock.elapsedRealtime()
                host.notice("再按一次返回键退出直播间")
            }
            else -> exit()
        }
    }

    fun background() {
        suspended = true
        cancelConfirm()
        if (!failedBeforePlayback) phase = Phase.SUSPENDED
        chatStatus.visibility = GONE
        generation++
        keepScreenOn = false
        val next = clearQueue()
        if (next != null) {
            room = next
            requests.suspendLoad(opening())
        } else requests.suspendLoad()
        suspendChannels()
        stopOverlay()
        player.background()
    }

    fun foreground() {
        if (!suspended || closed) return
        suspended = false
        if (timerAt > 0) {
            val left = timerAt - SystemClock.elapsedRealtime()
            if (left <= 0) return exit()
            removeCallbacks(timer)
            postDelayed(timer, left)
        }
        val handle = ticket?.ticket
        val load = requests.pending
        if (load != null) resolve(load)
        else if (demo == "danmaku") resolve()
        else if (demo != null) overlay.showDemo(prefs.rate)
        if ((load == null || load is RoomLoad.Select) && handle != null) {
            overlay.setPlaying(false)
            overlay.showChat(handle)
        }
        player.foreground()
        if (demo == null) refreshChannels()
    }

    fun close() {
        if (closed) return
        closed = true
        cancelAutoSwitch()
        cancelConfirm()
        overlay.onChatStatusChanged = null
        drawers.close(restore = false)
        dialogs.close()
        generation++
        removeCallbacks(timer)
        removeCallbacks(hide)
        clearQueue()
        keepScreenOn = false
        requests.cancel()
        scan.cancel()
        stopOverlay()
        player.close()
        discardPreviousQuality()
        ticket?.ticket?.close()
        ticket = null
    }
}
