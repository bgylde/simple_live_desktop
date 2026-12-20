package org.simplelive.player

import android.content.Intent
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

/** 与本地调试页面使用相同的字节，但经房间票据进入。即使会话和尝试编号匹配也必须拒绝断流指令。 */
@RunWith(AndroidJUnit4::class)
class DemoIsolationTest {
    @Test fun ticketInputCannotBeInterruptedByDemoCommands() {
        val inst = InstrumentationRegistry.getInstrumentation()
        val activity = inst.startActivitySync(Intent(inst.targetContext, PlayerTestActivity::class.java)
            .addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) as PlayerTestActivity
        val ticket = PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv")
        val events = LinkedBlockingQueue<PlaybackState>()
        lateinit var player: LivePlayer
        fun playing(after: Long): PlaybackState {
            val deadline = SystemClock.elapsedRealtime() + 15_000
            while (SystemClock.elapsedRealtime() < deadline) {
                val event = events.poll(300, TimeUnit.MILLISECONDS) ?: continue
                assertFalse(event.demoInputHeld)
                assertFalse(event.phase == Phase.FAILED || event.phase == Phase.RECOVERING)
                if (event.phase == Phase.PLAYING && event.frames.firstCallbackMs != null &&
                    event.frames.submittedFrames > after) return event
            }
            error("票据输入未持续播放")
        }
        inst.waitForIdleSync()
        inst.runOnMainSync {
            player = LivePlayer(activity) { events.offer(it) }
            player.attach(activity.video)
            player.diagnostics(true)
            player.play(ticket)
        }
        try {
            val first = playing(2)
            inst.runOnMainSync {
                player.interruptDemo(first.session, first.attempt, waitForRestore = false)
                player.interruptDemo(first.session, first.attempt, waitForRestore = true)
                player.restoreDemo(first.session, first.attempt)
            }
            val later = playing(first.frames.submittedFrames + 25)
            assertEquals(first.session, later.session)
            assertEquals(first.attempt, later.attempt)
            assertEquals(1, ticket.opened.get())
            activity.confirmSurfaceFrame()
        } finally {
            inst.runOnMainSync {
                player.close()
                activity.finish()
            }
            ticket.close()
        }
    }
}
