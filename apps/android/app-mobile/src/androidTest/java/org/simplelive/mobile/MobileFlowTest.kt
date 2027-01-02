package org.simplelive.mobile

import android.app.NotificationManager
import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.pm.PackageManager
import android.content.res.Configuration
import android.graphics.Rect
import android.os.Build
import android.os.Bundle
import android.os.ParcelFileDescriptor
import android.os.SystemClock
import android.view.View
import android.view.ViewGroup
import android.view.ViewTreeObserver
import androidx.compose.runtime.mutableStateOf
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.simplelive.danmaku.ChatLine
import org.simplelive.danmaku.appendChat
import org.simplelive.danmaku.lines
import uniffi.simple_live_ffi.ChatBatch
import uniffi.simple_live_ffi.ChatDetail
import uniffi.simple_live_ffi.ChatUpdate
import org.simplelive.danmaku.OverlayLoad
import org.simplelive.player.Phase

/** 只使用调试包合成媒体。通过系统任务和窗口变化检验真实 Surface 与前台服务。 */
@RunWith(AndroidJUnit4::class)
class MobileFlowTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val context = inst.targetContext
    private val app get() = context.applicationContext as MobileApp

    private fun await(reason: String, condition: () -> Boolean) {
        val end = SystemClock.elapsedRealtime() + 15_000
        while (SystemClock.elapsedRealtime() < end) {
            var ready = false
            inst.runOnMainSync { ready = condition() }
            if (ready) return
            SystemClock.sleep(100)
        }
        var snapshot = ""
        inst.runOnMainSync {
            val state = app.session?.playback
            snapshot = "阶段 ${state?.phase}，尝试 ${state?.attempt}，仅音频 ${state?.audioOnly}"
        }
        fail("$reason。$snapshot")
    }

    private fun shell(command: String) {
        ParcelFileDescriptor.AutoCloseInputStream(inst.uiAutomation.executeShellCommand(command)).use {
            val buffer = ByteArray(1024)
            while (it.read(buffer) >= 0) Unit
        }
    }

    private fun restore() {
        shell("am start -W --activity-single-top --activity-clear-top -n ${context.packageName}/org.simplelive.mobile.MainActivity")
    }

    private fun findPlane(view: View): VideoPlane? {
        if (view is VideoPlane) return view
        if (view is ViewGroup) for (i in 0 until view.childCount) {
            findPlane(view.getChildAt(i))?.let { return it }
        }
        return null
    }

    private fun inRoom(sample: String = "flv", check: (MainActivity, RoomSession) -> Unit) {
        val host = inst.startActivitySync(Intent(context, MainActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_CLEAR_TASK)
            .putExtra("demoMuted", true)
            .putExtra("demo", sample)) as MainActivity
        try {
            await("未播放合成媒体") { app.session?.playing == true && host.hasWindowFocus() }
            check(host, checkNotNull(app.session))
        } finally {
            inst.runOnMainSync {
                app.session?.let(app::exit)
                host.finishAndRemoveTask()
            }
            await("离开房间后仍有会话") { host.isDestroyed && app.session == null }
        }
    }

    /** 静音、离线。与系统窗口呈现时间比对，避免把主线程绘制次数当成上屏帧数。 */
    @Test fun fullScreenOverlayCadence() {
        val args = InstrumentationRegistry.getArguments()
        assumeTrue(args.getString("overlayPerf") == "true")
        val rate = args.getString("rate")?.toInt() ?: 1
        require(rate in 1..100)
        inRoom { host, session ->
            inst.runOnMainSync { session.fullscreen.value = true }
            await("未进入全屏") {
                val plane = findPlane(host.window.decorView)
                plane != null && plane.width > plane.height && session.playing
            }
            lateinit var plane: VideoPlane
            inst.runOnMainSync {
                plane = checkNotNull(findPlane(host.window.decorView))
                plane.overlay.configure(MessageSettings().style(true, emptyList()))
                plane.overlay.showDemo(rate)
            }
            SystemClock.sleep(5_000)
            val samples = LongArray(5000)
            var count = 0
            val listener = ViewTreeObserver.OnDrawListener {
                if (count < samples.size) samples[count++] = System.nanoTime()
            }
            lateinit var before: String
            val initial = session.playback
            inst.runOnMainSync {
                before = plane.overlay.stats()
                plane.viewTreeObserver.addOnDrawListener(listener)
            }
            SystemClock.sleep(10_000)
            inst.runOnMainSync {
                plane.viewTreeObserver.removeOnDrawListener(listener)
                val after = plane.overlay.stats()
                check(plane.isShown && session.playing && session.playback.attempt == initial.attempt)
                check(count in 2 until samples.size && "帧回调 1" in before && "帧回调 1" in after)
                val fps = (count - 1) * 1e9 / (samples[count - 1] - samples[0])
                inst.sendStatus(0, Bundle().apply {
                    putString("stream", "\nSLMOBILE at=${samples[0]} to=${samples[count - 1]} rate=$rate " +
                        "fps=$fps backend=${initial.media.backend} height=${plane.overlay.height}/${plane.height} " +
                        "before=${before.substringBefore('\n')} after=${after.substringBefore('\n')}\n")
                })
            }
        }
    }

    @Test fun compactOverlayRespectsMarginsAndLeavesVideoInPlace() = inRoom { host, session ->
        val original = session.messageSettings
        val enabled = session.enabled
        val settings = MessageSettings(size = 12, area = 25, topMargin = 8, bottomMargin = 12)
        lateinit var plane: VideoPlane
        try {
            inst.runOnMainSync {
                plane = checkNotNull(findPlane(host.window.decorView))
                if (!session.enabled) session.toggleDanmaku()
                session.configureMessages(settings)
            }
            val density = host.resources.displayMetrics.density
            fun compact() = plane.overlay.run {
                width == plane.width && top == (settings.topMargin * density).toInt() &&
                    height > 1 && bottom < plane.height - (settings.bottomMargin * density).toInt()
            }
            await("弹幕未按实际轨道收缩或越过边距") { compact() }
            lateinit var bounds: Rect
            inst.runOnMainSync {
                bounds = checkNotNull(session.videoBounds())
                session.toggleDanmaku()
            }
            await("关闭后弹幕区域未收起") { plane.overlay.height == 1 }
            inst.runOnMainSync { session.toggleDanmaku() }
            await("重开弹幕后没有恢复绘制") { compact() }
            inst.runOnMainSync {
                assertEquals(bounds, session.videoBounds())
                assertTrue(plane.video.holder.surface.isValid && session.playing)
            }
        } finally {
            inst.runOnMainSync {
                session.configureMessages(original)
                if (session.enabled != enabled) session.toggleDanmaku()
            }
        }
    }

    @Test fun pinnedTranscriptAndHuyaPriceReachCardsAndExpireWithoutMoreRows() {
        inRoom { host, _ ->
            val ui = MobileUi(host)
            var sequence = 0L
            val lines = mutableStateOf(emptyList<ChatLine>())
            fun send(vararg rows: ChatDetail) {
                val now = System.currentTimeMillis() / 1000
                val update = ChatUpdate(ChatBatch(emptyList(), 0), false, 1, rows.toList())
                val batch = update.lines(SystemClock.uptimeMillis(), now) { ++sequence }
                inst.runOnMainSync { lines.value = lines.value.appendChat(batch, now) }
            }
            try {
                ui.show { PlayerPaidCards(activePaid(lines.value)) }
                ui.waitUntil("置顶卡片宿主窗口未激活") { ui.activeWindowPackage() == context.packageName }
                val now = System.currentTimeMillis() / 1000
                val placeholder = ChatDetail.Pinned("007", "访客", "语音待转写", null, now, now + 30, -1, -2, true)
                send(placeholder, ChatDetail.Pinned("008", "用户", "仅历史", null, now, null, -1, -2, false))
                assertEquals(listOf("007", "008"), lines.value.mapNotNull { it.superChat?.messageId })
                assertEquals(now + 30, lines.value.first { it.superChat?.messageId == "007" }.superChat?.endTime)
                ui.waitForContaining("语音待转写")
                assertFalse(ui.hasContaining("仅历史"))
                send(placeholder.copy(text = "转写完成", priceLabel = "¥1.25", placeholder = false))
                ui.waitForContaining("转写完成")
                ui.waitForContaining("¥1.25")
                val deadline = System.currentTimeMillis() / 1000 + 5
                send(ChatDetail.Pinned("42", "观众", "头条正文", "1.5虎牙币", now, deadline, -1, -2, false))
                ui.waitForContaining("头条正文")
                ui.waitForContaining("1.5虎牙币")
                ui.waitGoneContaining("头条正文")
            } finally {
                ui.close()
            }
        }
    }

    @Test fun fullScreenPaidDetailsFollowMessageWhenCardsAreReused() {
        // 由真实回放产生三条留言，独立挂载卡片，避免系统首次全屏提示遮住测试窗口。
        lateinit var rows: List<ChatLine>
        inRoom { host, session ->
            inst.runOnMainSync { checkNotNull(findPlane(host.window.decorView)).overlay.showDemo(rate = 100) }
            await("置顶留言未到达") { session.lines.count { it.superChat != null } >= 3 }
            inst.runOnMainSync { rows = session.lines.filter { it.superChat != null } }
        }
        val ui = MobileUi()
        val visible = mutableStateOf(listOf(rows[0]))
        try {
            ui.show { PlayerPaidCards(visible.value) }
            ui.tap(rows[0].user)
            ui.waitFor("关闭")
            // 选中的留言移到第二张时保留详情，移出可见区域后收起。
            inst.runOnMainSync { visible.value = listOf(rows[1], rows[0]) }
            inst.waitForIdleSync()
            ui.waitFor("关闭")
            inst.runOnMainSync { visible.value = listOf(rows[2], rows[1]) }
            ui.waitGone("关闭")
        } finally {
            ui.close()
        }
    }

    @Test fun portraitFullscreenKeepsPlaneAndReturnsToRoom() {
        assumeTrue(context.resources.configuration.smallestScreenWidthDp < 600)
        val prefs = context.getSharedPreferences("watch", android.content.Context.MODE_PRIVATE)
        val previous = prefs.getString("fullscreenDirection", null)
        val previousMode = prefs.getString("portraitMessages", null)
        prefs.edit().putString("fullscreenDirection", FullscreenDirection.PORTRAIT.name)
            .putString("portraitMessages", PortraitMessages.CHAT.name).apply()
        try {
            inRoom { host, session ->
                val before = session.playback
                lateinit var initial: VideoPlane
                inst.runOnMainSync {
                    initial = checkNotNull(findPlane(host.window.decorView))
                    session.fullscreen.value = true
                }
                await("未进入竖屏全屏") {
                    host.requestedOrientation == ActivityInfo.SCREEN_ORIENTATION_PORTRAIT &&
                        initial.height > initial.width && initial.scale == session.options.portraitScale &&
                        initial.video.holder.surface.isValid && session.playing
                }
                val last = session.lines.lastOrNull()?.sequence ?: 0L
                await("竖屏全屏未收到新消息") { session.lines.any { it.superChat == null && it.sequence > last } }
                assertEquals(before.attempt, session.playback.attempt)
                inst.runOnMainSync { session.togglePlayback() }
                await("竖屏全屏暂停失败") { session.phase == Phase.PAUSED }
                inst.runOnMainSync { session.togglePlayback() }
                await("竖屏全屏恢复失败") { session.playing }
                val resumed = session.playback
                inst.runOnMainSync { host.onBackPressedDispatcher.onBackPressed() }
                await("返回应退出全屏并还原画面尺寸") {
                    !session.fullscreen.value && initial.height < initial.width &&
                        initial.scale == session.options.scale && session.playing
                }
                inst.runOnMainSync {
                    assertSame(initial, findPlane(host.window.decorView))
                    assertSame(session, app.session)
                    assertEquals(before.session, session.playback.session)
                    assertEquals(resumed.attempt, session.playback.attempt)
                }
            }
        } finally {
            prefs.edit().putString("fullscreenDirection", previous)
                .putString("portraitMessages", previousMode).apply()
        }
    }

    @Test fun rotationKeepsPlaneAndMediaAttempt() = inRoom("hls") { host, session ->
        val before = session.playback
        lateinit var initial: VideoPlane
        inst.runOnMainSync {
            initial = checkNotNull(findPlane(host.window.decorView))
            assertFalse("本地样本不得监听电量或热状态", initial.power.observing)
            host.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
        }
        await("转到横屏时画面未恢复") {
            host.resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE &&
                initial.width > initial.height && initial.video.holder.surface.isValid && session.playing
        }
        inst.runOnMainSync { host.requestedOrientation = ActivityInfo.SCREEN_ORIENTATION_PORTRAIT }
        await("转回竖屏时画面未恢复") {
            host.resources.configuration.orientation == Configuration.ORIENTATION_PORTRAIT &&
                host.window.decorView.height > host.window.decorView.width && session.playing
        }
        inst.runOnMainSync {
            assertSame(initial, findPlane(host.window.decorView))
            assertFalse(initial.power.observing)
            assertEquals(OverlayLoad.NORMAL, initial.overlay.load)
            assertSame(session, app.session)
            assertEquals(before.session, session.playback.session)
            assertEquals(before.attempt, session.playback.attempt)
        }
    }

    @Test fun pictureInPictureRestoresSameStream() {
        assumeTrue(Build.VERSION.SDK_INT >= 26 &&
            context.packageManager.hasSystemFeature(PackageManager.FEATURE_PICTURE_IN_PICTURE))
        inRoom { host, session ->
            val before = session.playback
            val window = host.window.decorView
            val originalArea = window.width * window.height
            inst.runOnMainSync { host.enterPip(session) }
            await("未进入系统画中画") { host.isInPictureInPictureMode && session.playing }
            await("画中画窗口未缩小") {
                window.width * window.height in 1 until originalArea / 2
            }
            SystemClock.sleep(1000)
            restore()
            await("未从画中画展开") { !host.isInPictureInPictureMode }
            await("展开后应用未获得焦点") { host.hasWindowFocus() }
            await("展开后未恢复播放") { session.playing }
            assertSame(session, app.session)
            assertEquals(before.session, session.playback.session)
            assertEquals(before.attempt, session.playback.attempt)
        }
    }

    @Test fun listeningServiceReusesStreamAndHonorsMediaKeys() = inRoom { host, session ->
        val before = session.playback
        inst.runOnMainSync { session.enableListening(true) }
        await("未绑定系统媒体控制") { session.serviceChanged != null }
        shell("input keyevent HOME")
        await("后台未切换为音频输出") { session.playback.audioOnly && session.playing }
        assertEquals("切到后台时重新开流", before.attempt, session.playback.attempt)
        restore()
        await("回前台后未恢复画面") { host.hasWindowFocus() && !session.playback.audioOnly && session.playing }
        assertSame(session, app.session)
        assertEquals(before.session, session.playback.session)
        assertEquals(before.attempt, session.playback.attempt)
        shell("input keyevent MEDIA_PAUSE")
        await("系统暂停失效") { session.phase == Phase.PAUSED }
        shell("input keyevent MEDIA_PLAY")
        await("系统播放失效") { session.playing }
        shell("input keyevent MEDIA_STOP")
        await("系统停止未释放房间") { app.session == null && session.serviceChanged == null }
    }

    @Test fun backgroundSuspendsAndKeepsPauseIntent() = inRoom { host, session ->
        val before = session.playback
        shell("input keyevent HOME")
        await("普通后台未挂起") { session.phase == Phase.SUSPENDED }
        restore()
        await("普通前台未恢复") { host.hasWindowFocus() && session.playing }
        assertEquals(before.session, session.playback.session)
        inst.runOnMainSync { session.togglePlayback() }
        await("没有暂停") { session.phase == Phase.PAUSED }
        shell("input keyevent HOME")
        await("没有进入后台") { !host.hasWindowFocus() }
        restore()
        await("手动暂停在恢复时丢失") { host.hasWindowFocus() && session.phase == Phase.PAUSED }
        assertSame(session, app.session)
    }

    @Test fun chatAndPaidMessagesCanBeDisabledWhileVideoContinues() = inRoom { host, session ->
        val initial = session.messageSettings
        val enabled = session.enabled
        val before = session.playback
        try {
            inst.runOnMainSync {
                if (session.enabled) session.toggleDanmaku()
                session.configureMessages(initial.copy(messages = true, superChats = true, patterns = emptyList()))
            }
            await("关闭弹幕后列表未收到合成聊天和置顶留言") {
                session.lines.any { it.superChat == null } && session.lines.any { it.superChat != null }
            }
            inst.runOnMainSync {
                session.configureMessages(initial.copy(messages = false, superChats = false))
            }
            await("全部关闭后仍有绘制回调") {
                session.lines.isEmpty() && findPlane(host.window.decorView)?.overlay?.stats()?.contains("帧回调 0") == true
            }
            SystemClock.sleep(500)
            assertTrue(session.lines.isEmpty())
            assertTrue(session.playing)
            assertEquals(before.attempt, session.playback.attempt)
        } finally {
            inst.runOnMainSync {
                session.configureMessages(initial)
                if (enabled != session.enabled) session.toggleDanmaku()
            }
        }
    }

    @Test fun cancellingAndRearmingTimerStopsForegroundService() = inRoom { _, session ->
        val notifications = context.getSystemService(NotificationManager::class.java)
        inst.runOnMainSync {
            session.enableListening(true)
            session.scheduleStop(450)
            session.setTimer(0)
        }
        await("听直播没有启动") { session.serviceChanged != null }
        SystemClock.sleep(700)
        assertSame(session, app.session)
        assertEquals(0L, session.timerAt)
        inst.runOnMainSync { session.scheduleStop(650) }
        await("定时关闭后没有释放播放器") { app.session == null && session.serviceChanged == null }
        await("定时关闭后系统媒体通知仍未撤销") { notifications.activeNotifications.isEmpty() }
    }
}
