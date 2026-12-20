package org.simplelive.mobile

import android.content.Intent
import android.os.Bundle
import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.FutureTask
import java.util.concurrent.TimeUnit
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.android.publicMessage
import org.simplelive.bridge.DouyinCredentials
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackState
import uniffi.simple_live_ffi.LiveLibrary
import uniffi.simple_live_ffi.SiteRequest
import uniffi.simple_live_ffi.biliSignedIn

/** 只在隔离的调试环境显式指定 publicSite 时联网。默认选择推荐页热度最高的公开直播。 */
@RunWith(AndroidJUnit4::class)
class MobileGuestPlaybackTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val app get() = inst.targetContext.applicationContext as MobileApp

    private fun <T> ui(action: () -> T): T {
        val task = FutureTask { action() }
        inst.runOnMainSync(task)
        return task.get(5, TimeUnit.SECONDS)
    }

    private fun report(message: String) {
        inst.sendStatus(0, Bundle().apply { putString("stream", "\nSLMOBILE $message\n") })
    }

    private fun findPlane(view: View): VideoPlane? {
        if (view is VideoPlane) return view
        if (view is ViewGroup) for (i in 0 until view.childCount) {
            findPlane(view.getChildAt(i))?.let { return it }
        }
        return null
    }

    @Test fun guestVideoAndDanmaku() {
        val args = InstrumentationRegistry.getArguments()
        val site = args.getString("publicSite")
        assumeTrue("未指定公开站点，跳过联网检查", site != null)
        require(BuildConfig.DEBUG && site != null && site in setOf("bilibili", "douyu", "huya", "douyin"))
        val ordinal = args.getString("roomIndex")?.let { value ->
            value.toIntOrNull()?.takeIf { it in 1..32 } ?: error("推荐序号应为 1 到 32")
        }
        check(app.packageName == "com.simple_live.app.debug" && app.session == null)
        if (site == "bilibili") check(!biliSignedIn()) { "需要访客会话" }
        if (site == "douyin") check(DouyinCredentials.status(app) == DouyinCredentials.Status.DEFAULT)
        report("site=$site ordinal=${ordinal ?: "popular"}")
        val room = runCatching {
            SiteRequest().use { request ->
                val rooms = request.recommend(site, 1).rooms.asSequence().filter { it.live && it.site == site }
                if (ordinal == null) rooms.maxByOrNull { it.online } else rooms.elementAtOrNull(ordinal - 1)
            }
        }.getOrElse {
            report("recommend=${it.publicMessage()}")
            error("推荐请求失败")
        } ?: error("无可选的公开在播房间")

        // 在当前独立进程内临时使用内存库，避免把站点返回的房间写入真实历史。
        val library = app.library
        val opened = library.javaClass.getDeclaredField("opened").apply { isAccessible = true }
        check(opened.get(library) == null)
        opened.set(library, LiveLibrary(":memory:"))
        var host: MainActivity? = null
        try {
            val session = ui {
                app.open(room)
                checkNotNull(app.session).apply { if (!diagnostics) showDiagnostics() }
            }
            // 已有房间会话，demo 只阻止首页并发加载其他站点，不会启动样本。
            host = inst.startActivitySync(Intent(app, MainActivity::class.java)
                .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
                .putExtra("demo", "flv")) as MainActivity
            observe(host, session)
        } finally {
            ui {
                app.session?.let(app::exit)
                host?.finishAndRemoveTask()
                library.close()
            }
        }
    }

    private fun observe(host: MainActivity, session: RoomSession) {
        val end = SystemClock.elapsedRealtime() + 55_000
        var baseline: PlaybackState? = null
        var start = 0L
        var progress = 0L
        var lines = 0
        var sprites = 0
        var verified = false
        do {
            val done = ui {
                check(app.session === session && !host.isFinishing)
                verified = false
                if (session.phase == Phase.FAILED) return@ui true
                val state = session.playback
                val view = findPlane(host.window.decorView)
                val visible = host.hasWindowFocus() && view?.isShown == true && view.video.holder.surface.isValid
                if (!visible || !session.playing || session.entry?.ticket == null ||
                    state.frames.firstCallbackMs == null || state.media.videoDecoder == null ||
                    state.media.width == null || state.media.height == null) {
                    baseline = null
                    return@ui false
                }
                val now = SystemClock.elapsedRealtime()
                val first = baseline
                if (first == null || first.attempt != state.attempt || first.session != state.session) {
                    baseline = state
                    start = now
                    progress = 0
                } else progress = state.frames.submittedFrames - first.frames.submittedFrames
                lines = maxOf(lines, session.lines.count { it.superChat == null })
                val overlay = checkNotNull(view).overlay
                if (overlay.isShown) {
                    val active = overlay.stats().substringAfter("弹幕 ").substringBefore(' ').toInt()
                    sprites = maxOf(sprites, active)
                }
                verified = now - start >= 3000 && progress >= 3
                verified && (lines > 0 && sprites > 0 || now - start >= 25_000)
            }
            if (done) break
            SystemClock.sleep(250)
        } while (SystemClock.elapsedRealtime() < end)
        ui {
            val state = session.playback
            verified = verified && session.playing && state.session == baseline?.session &&
                state.attempt == baseline?.attempt
            val media = state.media
            val failure = state.recovery.lastFailure
            val codec = when (media.videoMime) {
                "video/avc" -> "AVC"
                "video/hevc" -> "HEVC"
                "video/av01" -> "AV1"
                else -> "OTHER"
            }
            // 仅报告固定枚举、计数以及应用内的错误类型，绝不输出站点文本或异常原文。
            report("phase=${session.phase} backend=${media.backend} video=${media.width}x${media.height} " +
                "codec=$codec firstMs=${state.frames.firstCallbackMs} frames=${state.frames.submittedFrames} " +
                "delta=$progress attempt=${state.attempt} lines=$lines sprites=$sprites")
            report("qualities=${session.entry?.qualities?.size ?: 0} sources=${session.entry?.sources?.size ?: 0} " +
                "open=${session.openProblem ?: "-"} failure=${failure?.stage}/${failure?.reason} " +
                "detail=${failure?.detail ?: "-"} chat=${session.chatStatus ?: "-"}")
        }
        check(verified) { "没有持续提交视频画面" }
        check(lines > 0 && sprites > 0) { "未同时观察到聊天消息和叠加弹幕" }
    }
}
