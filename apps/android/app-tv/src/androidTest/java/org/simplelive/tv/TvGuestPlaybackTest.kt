package org.simplelive.tv

import android.content.Intent
import android.os.Bundle
import android.os.Handler
import android.os.SystemClock
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.TextView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleEventObserver
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import org.junit.After
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.bridge.Library
import org.simplelive.bridge.RequestSlot
import org.simplelive.player.Backend
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackFailure
import org.simplelive.player.PlaybackState
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.biliSignedIn

/** 公开房间和受控输入共用同一个观看页、遥控器路径和出画判断。 */
internal abstract class TvPlaybackScenario {
    protected val inst = InstrumentationRegistry.getInstrumentation()
    protected lateinit var host: MainActivity
    protected lateinit var screen: WatchScreen
    private lateinit var player: LivePlayer
    private lateinit var control: Handler
    private lateinit var library: Library
    private var stopped = false
    private val storageFailure = AtomicBoolean()
    private val settings = "instrumentation-guest-tv"

    protected fun Any.field(name: String) = javaClass.getDeclaredField(name).apply { isAccessible = true }.get(this)

    protected fun <T> ui(action: () -> T): T {
        val task = FutureTask { action() }
        inst.runOnMainSync(task)
        return task.get(5, TimeUnit.SECONDS)
    }

    protected fun state(): PlaybackState {
        val task = FutureTask { player.field("state") as PlaybackState }
        check(control.post(task))
        return task.get(5, TimeUnit.SECONDS)
    }

    protected fun waitFor(reason: String, timeoutMs: Long = 6000, done: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + timeoutMs
        do {
            if (done()) return
            SystemClock.sleep(100)
        } while (SystemClock.elapsedRealtime() < end)
        val progress = if (::player.isInitialized) (player.field("state") as PlaybackState).progressSummary() else ""
        error("$reason $progress")
    }

    protected open fun report(message: String) = Unit

    protected fun launch(
        room: RoomInfo,
        request: RequestSlot = RequestSlot(),
        directory: List<RoomInfo> = listOf(room),
        backend: Backend = Backend.MEDIA3,
        muted: Boolean = false,
    ) {
        // 目录仅加载离线样本。观看页使用独立内存库，不把站点返回的房间写入应用历史。
        host = inst.startActivitySync(Intent(inst.targetContext, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demo", "channels")) as MainActivity
        waitFor("窗口未就绪") { ui { host.hasWindowFocus() } }
        inst.prepareRemote(host)
        host.deleteSharedPreferences(settings)
        library = Library(":memory:") { storageFailure.set(true) }
        ui {
            val data = host.getSharedPreferences(settings, 0)
            data.edit().putBoolean("codec", backend == Backend.MEDIA_CODEC)
                .putBoolean("rustFlv", backend == Backend.RUST_FLV).apply()
            val prefs = Preferences(host, library, data)
            screen = WatchScreen(host, library, prefs, room, null, directory, 1, request, muted = muted) {}
            host.lifecycle.addObserver(LifecycleEventObserver { _, event ->
                if (event == Lifecycle.Event.ON_STOP) {
                    stopped = true
                    screen.close()
                }
            })
            // 与 MainActivity.play 一致，避免底层目录卡片参与方向键焦点搜索。
            val root = host.field("root") as ViewGroup
            val home = host.field("home") as View
            home.visibility = View.INVISIBLE
            root.addView(screen, FILL, FILL)
            player = screen.field("player") as LivePlayer
            control = player.field("control") as Handler
            screen.start()
            player.diagnostics(true)
        }
    }

    @After fun close() {
        if (!::host.isInitialized) return
        ui {
            if (::screen.isInitialized) screen.close()
            if (::library.isInitialized) library.close()
            host.finish()
        }
        host.deleteSharedPreferences(settings)
        if (::control.isInitialized) control.awaitPlayerShutdown()
    }

    private fun recovery(stage: String, state: PlaybackState) {
        val stats = state.recovery
        // 单轮最多启动四次。仅回显原菜单序号，恢复原画质时仍报告试播档位的顺序。
        val order = stats.sourceOrder
        if (order.isNotEmpty()) {
            val prefix = order.take(4).joinToString(",") { (it + 1).toString() }
            report("选线 $stage 总数 ${order.size} 顺序 $prefix")
        }
        val last = stats.lastFailure ?: return
        val first = checkNotNull(stats.firstFailure)
        check(first.session == state.session && last.session == state.session &&
            first.attempt <= last.attempt && last.attempt <= state.attempt)
        fun failure(value: PlaybackFailure) =
            "尝试 ${value.attempt} 线路 ${value.sourceIndex + 1} " +
                "${value.backend.name} ${value.stage.name} ${value.reason.name}"
        report("恢复 $stage ${failure(last)} 自动 ${stats.automaticRetries} 换线 ${stats.sourceFallbacks} " +
            "细分 ${last.detail ?: "-"} 首次 ${failure(first)} ${first.detail ?: "-"}")
    }

    protected fun playing(previous: PlaybackState?, stage: String): PlaybackState {
        var baseline: PlaybackState? = null
        var verified: PlaybackState? = null
        waitFor("未观察到新尝试持续提交画面", 45000) {
            check(ui { !stopped && screen.isShown && host.hasWindowFocus() }) { "播放窗口已离开前台" }
            val current = state()
            check(!storageFailure.get()) { "隔离存储不可用" }
            if (ui { screen.field("phase") == Phase.FAILED }) {
                recovery(stage, current)
                // 只回报固定状态，不能把页面上的站点文本带入测试报告。
                val reason = if (current.session != 0L) null else ui {
                    when ((screen.field("status") as TextView).text.toString()) {
                        "站点限制了访问，请检查登录状态" -> "访客受限"
                        "需要在原站完成验证", "当前仅能预览，请在原站完成验证" -> "需要验证"
                        "访问频率受限，请稍后再试" -> "请求限流"
                        "主播暂未开播", "找不到该直播间" -> "房间离线"
                        "当前没有支持的播放线路" -> "没有可用线路"
                        "连接失败，请检查网络", "连接超时，请稍后重试" -> "取票网络错误"
                        "无法识别数据格式" -> "取票格式异常"
                        else -> null
                    }
                }
                error("${reason ?: "房间或播放不可用"} ${current.progressSummary()}")
            }
            if (previous != null) {
                check(current.session == previous.session) { "切换时更换了房间会话" }
                if (current.attempt <= previous.attempt) return@waitFor false
            }
            if (current.phase != Phase.PLAYING || current.frames.firstCallbackMs == null ||
                current.media.videoDecoder == null || current.media.width == null || current.media.height == null) {
                baseline = null
                return@waitFor false
            }
            val start = baseline
            if (start == null || start.attempt != current.attempt) {
                baseline = current
                return@waitFor false
            }
            verified = current
            current.frames.submittedFrames >= start.frames.submittedFrames + 3
        }
        return checkNotNull(verified).also { recovery(stage, it) }
    }

    protected fun key(code: Int) = inst.sendKeyDownUpSync(code)
    protected fun center() = key(KeyEvent.KEYCODE_DPAD_CENTER)
    protected fun entry() = screen.field("ticket") as RoomEntry
    protected fun subscription() = ui { checkNotNull(screen.field("overlay")).field("session") }

    protected fun openOption(quality: Boolean, targetNumber: Int? = null): Int? {
        val name = if (quality) "画质" else "线路"
        val count = ui { if (quality) entry().qualities.size else entry().sources.size }
        if (targetNumber != null) {
            check(count >= 2 && targetNumber in 1..count) { "指定${name}不可选" }
        }
        if (count < 2) {
            report("$name 无备选")
            return null
        }
        center()
        // 控制栏会在首次布局前调用 requestFocus()，此时还不能按坐标查找右侧按钮。
        fun focused() = ui {
            (host.currentFocus as? TextView)
                ?.takeIf { it.isLaidOut && it.width > 0 && it.hasWindowFocus() }
                ?.text?.toString()
        }
        waitFor("控制栏未打开") { focused() == "暂停" }
        for (button in listOf("关注", "画质", "线路")) {
            key(KeyEvent.KEYCODE_DPAD_RIGHT)
            waitFor("目标按钮未获得焦点") { focused() == button }
            if (button == name) break
        }
        center()
        fun list() = screen.dialogs.visibleDialog?.listView
        waitFor("选项未展示") { ui { list()?.run { hasWindowFocus() && selectedItemPosition >= 0 } == true } }
        val before = ui { checkNotNull(list()).checkedItemPosition }
        check(before in 0 until count && ui { list()?.selectedItemPosition == before }) { "当前选项未聚焦" }
        val expected = targetNumber?.minus(1) ?: if (before + 1 < count) before + 1 else before - 1
        check(expected != before) { "指定${name}不可选" }
        val down = expected > before
        val steps = if (down) (before + 1)..expected else (before - 1) downTo expected
        for (position in steps) {
            key(if (down) KeyEvent.KEYCODE_DPAD_DOWN else KeyEvent.KEYCODE_DPAD_UP)
            waitFor("方向键未切至相邻选项") { ui { list()?.selectedItemPosition == position } }
        }
        return expected
    }

    protected fun confirm() {
        center()
        waitFor("选择窗口未关闭") { ui { screen.dialogs.visibleDialog == null && host.hasWindowFocus() } }
    }

    protected fun switch(
        quality: Boolean,
        previous: PlaybackState,
        targetNumber: Int? = null,
        requestedBackend: Backend? = null,
    ): PlaybackState {
        val expected = openOption(quality, targetNumber) ?: return previous
        val name = if (quality) "画质" else "线路"
        val (original, originalQuality) = ui { entry() to (screen.field("qualityIndex") as Int) }
        val initialSubscription = subscription()
        val latest = state()
        check(latest.session == previous.session && latest.attempt == previous.attempt &&
            latest.phase == Phase.PLAYING) { "操作时原线路已变化，不能作为切换对照" }
        confirm()
        waitFor("选择结果未返回", 30000) { ui { !screen.busy } }
        // 新票据可能在轮询到 busy=false 前已失败并恢复原档。以持续出画后的状态判定。
        val selected = ui { entry() }
        if (!quality) {
            check(original.ticket === selected.ticket) { "切换线路时票据已刷新" }
        } else if (selected === original) {
            check(state().attempt > latest.attempt) { "未取得所选画质的新票据" }
        }
        val next = playing(latest, name)
        val (active, activeQuality) = ui { entry() to (screen.field("qualityIndex") as Int) }
        check(selected.room.key == original.room.key && active.room.key == original.room.key) { "房间或票据已变化" }
        val restored = next.recovery.qualityRestored
        if (restored) {
            check(quality && active === original && activeQuality == originalQuality &&
                next.sourceIndex == latest.sourceIndex && next.recovery.lastFailure != null) { "房间或票据已变化" }
        } else {
            check(active === selected) { "房间或票据已变化" }
            if (quality) {
                check(original.ticket !== active.ticket && active.ticket != null &&
                    active.qualities.getOrNull(expected)?.id == original.qualities[expected].id &&
                    activeQuality == expected) { "未取得所选画质的新票据" }
            }
        }
        val after = subscription()
        val continuity = when {
            initialSubscription == null || after == null -> "未观察"
            initialSubscription === after -> "保持"
            else -> "重建"
        }
        report("订阅 $name $continuity")
        check(continuity != "重建") { "同房切换意外重建弹幕订阅" }
        // 自动换线后可能由另一个后端出画。先报告实际测到的帧，再判定切换是否成功。
        describe(name, next, requestedBackend, if (restored) expected + 1 else null)
        if (!quality) {
            check(next.sourceIndex == expected && next.recovery.sourceFallbacks == 0) { "所选线路未生效或已回退" }
        } else if (targetNumber != null) {
            check(next.recovery.sourceFallbacks == 0) { "指定画质阶段发生自动换线" }
        }
        return next
    }

    protected fun describe(stage: String, state: PlaybackState, requestedBackend: Backend? = null,
                           restoredTarget: Int? = null) {
        val m = state.media
        val actual = checkNotNull(m.backend) { "缺少实际播放后端" }
        if (requestedBackend == null) check(actual == Backend.MEDIA3)
        val video = m.videoDecoder?.takeIf { it.matches(Regex("[A-Za-z0-9_.-]{1,128}")) } ?: "未知"
        val format = m.container?.lowercase()?.takeIf { it in setOf("flv", "hls", "mpegts", "fmp4") } ?: "其他"
        val codec = when (m.videoMime) {
            "video/avc" -> "AVC"
            "video/hevc" -> "HEVC"
            "video/av01" -> "AV1"
            else -> "其他"
        }
        val options = ui {
            val q = screen.field("qualityIndex") as Int
            val qualities = entry().qualities.size
            "画质 ${if (qualities == 0) 0 else q + 1}/$qualities 线路 ${state.sourceIndex + 1}/${entry().sources.size}"
        }
        val suffix = if (requestedBackend == null) "" else
            " 后端 ${actual.name} 渲染 ${state.frames.firstRenderedMs ?: "未知"}"
        val restored = restoredTarget?.let { " 恢复原画质 目标 $it" }.orEmpty()
        report("$stage 会话 ${state.session} 尝试 ${state.attempt} $options $format $codec ${m.width}×${m.height} " +
            "$video 首帧回调 ${state.frames.firstCallbackMs}ms 提交 ${state.frames.submittedFrames}$suffix$restored")
        // HLS 直走 Media3 或 FLV 自动回退后仍会出画。先记录实际路径，再终止本轮对照。
        check(requestedBackend == null || actual == requestedBackend) { "实际播放后端与请求不符" }
        check(!state.recovery.qualityRestored) { "所选画质未出画，已恢复原画质" }
        check(state.recovery.qualityFallbacks == 0) { "已自动降档，不能计为原画质成功" }
    }

}

/** 仅显式指定单个站点时联网。使用隔离的 Debug 应用，从推荐页或指定分类只取一个公开房间。 */
@RunWith(AndroidJUnit4::class)
internal class TvGuestPlaybackTest : TvPlaybackScenario() {
    override fun report(message: String) {
        inst.sendStatus(0, Bundle().apply { putString("stream", "\nSLGUEST $message\n") })
    }

    @Test fun guestChangesQualityAndSourceWithRemote() {
        val args = InstrumentationRegistry.getArguments()
        val site = args.getString("publicSite")
        assumeTrue("仅在隔离环境显式传入 publicSite 时联网", site != null)
        require(BuildConfig.DEBUG && site != null && site in sites.keys)
        fun target(key: String) = args.getString(key)?.let {
            require(it.matches(Regex("[1-9]|[12][0-9]|3[0-2]"))) { "指定序号必须为 1 到 32" }
            it.toInt()
        }
        val quality = target("qualityIndex")
        val source = target("sourceIndex")
        val ordinal = target("roomIndex")
        val category = target("categoryIndex")
        val requested = if (!args.containsKey("guestBackend")) null else when (args.getString("guestBackend")) {
            "MEDIA3" -> Backend.MEDIA3
            "RUST_FLV" -> Backend.RUST_FLV
            "MEDIA_CODEC" -> Backend.MEDIA_CODEC
            else -> error("指定播放后端无效")
        }
        check(inst.targetContext.packageName == "com.xycz.simple_live_tv.debug") { "请使用独立的调试包" }
        if (site == "bilibili") check(!biliSignedIn()) { "需要独立访客会话" }
        val selection = if (category != null) " 分类序号 $category 房间序号 ${ordinal ?: 1}"
            else ordinal?.let { " 推荐序号 $it" }.orEmpty()
        report("站点 $site$selection")
        if (quality != null || source != null) report("指定 画质 ${quality ?: 0} 线路 ${source ?: 0}")
        if (requested != null) report("请求后端 ${requested.name}")
        val room = runCatching {
            val area = category?.let { index ->
                SiteRequest().use { it.categories(site).getOrNull(index - 1) } ?: return@runCatching null
            }
            SiteRequest().use { req ->
                val page = if (area == null) req.recommend(site, 1) else req.categoryRooms(site, area, 1)
                page.rooms.asSequence().filter { it.live && it.site == site }
                    .elementAtOrNull((ordinal ?: 1) - 1)
            }
        }.getOrNull() ?: error(if (category == null) "推荐页无可用公开直播，停止该站本轮检查"
            else "分类页无可用公开直播，停止该站本轮检查")
        launch(room, backend = requested ?: Backend.MEDIA3, muted = args.getString("guestMuted", "false").toBooleanStrict())
        val initial = playing(null, "起播")
        describe("起播", initial, requested)
        val changed = switch(true, initial, quality, requested)
        switch(false, changed, source, requested)
    }
}
