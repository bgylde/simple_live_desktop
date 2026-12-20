package org.simplelive.player

import android.content.Intent
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader
import java.util.concurrent.CountDownLatch
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicReference

/** 只替换默认网络通知与匿名票据。保留实际控制线程、退避、解码器及 Surface。 */
@RunWith(AndroidJUnit4::class)
class NetworkRetryDeviceTest {
    private class Network : PlaybackNetwork {
        @Volatile var online = false
        @Volatile var canObserve = true
        val loseAfterCheck = AtomicBoolean()
        val checks = AtomicInteger()
        val beforeCheck = AtomicReference<(() -> Unit)?>(null)
        val listener = AtomicReference<(() -> Unit)?>(null)
        val removed = LinkedBlockingQueue<Unit>()

        override fun available(): Boolean {
            checks.incrementAndGet()
            beforeCheck.getAndSet(null)?.invoke()
            val current = online
            if (loseAfterCheck.getAndSet(false)) online = false
            return current
        }

        override fun observe(changed: () -> Unit): AutoCloseable? {
            if (!canObserve) return null
            check(listener.compareAndSet(null, changed))
            return AutoCloseable {
                check(listener.compareAndSet(changed, null))
                removed.add(Unit)
            }
        }

        fun signal(available: Boolean) {
            online = available
            val callback = checkNotNull(listener.get())
            repeat(3) { callback() }
        }
    }

    private val inst = InstrumentationRegistry.getInstrumentation()
    private lateinit var activity: PlayerTestActivity
    private lateinit var player: LivePlayer
    private lateinit var healthy: PlayerMatrixTest.AssetTicket
    private val events = LinkedBlockingQueue<PlaybackState>()
    private val network = Network()
    private val failNext = AtomicBoolean(true)
    private val opened = AtomicInteger()
    private val ticket = object : PlaybackTicket(NoHandle) {
        override fun reader(index: Int): StreamReader {
            opened.incrementAndGet()
            if (failNext.getAndSet(false)) throw LiveException.Network()
            return healthy.reader(index)
        }
    }

    private fun ui(block: () -> Unit) = inst.runOnMainSync(block)

    @Before fun launch() {
        val intent = Intent(inst.targetContext, PlayerTestActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity = inst.startActivitySync(intent) as PlayerTestActivity
        healthy = PlayerMatrixTest.AssetTicket(activity.assets, listOf("demo.flv"), "flv")
        ui {
            player = LivePlayer(activity, AndroidHevcPlatform(activity), network) { events.add(it) }
            player.attach(activity.video)
            player.diagnostics(true)
        }
    }

    @After fun finish() {
        ui {
            if (::player.isInitialized) player.close()
            if (::activity.isInitialized) activity.finish()
        }
        ticket.close()
        if (::healthy.isInitialized) healthy.close()
    }

    private fun await(phase: Phase, message: String? = null): PlaybackState {
        val deadline = SystemClock.elapsedRealtime() + 15_000
        var last: PlaybackState? = null
        while (SystemClock.elapsedRealtime() < deadline) {
            val next = events.poll(300, TimeUnit.MILLISECONDS) ?: continue
            if (next.session == 0L) continue
            last = next
            if (next.phase == phase && (message == null || next.message == message)) return next
            assertNotEquals(next.toString(), Phase.FAILED, next.phase)
        }
        error("未进入 $phase，末次 $last")
    }

    private fun waiting() = await(Phase.RECOVERING, "等待网络恢复").also {
        assertNotNull(network.listener.get())
    }

    @Test fun systemConnectivityObserverRegistersAndReleasesWithoutChangingNetworks() {
        val system = AndroidPlaybackNetwork(inst.targetContext)
        repeat(2) {
            val observer = checkNotNull(system.observe {}) { "系统网络监听未注册" }
            observer.close()
        }
    }

    @Test fun offlinePauseBackgroundAndSurfaceKeepOnePendingRetry() {
        ui { player.play(ticket) }
        val first = waiting()
        assertEquals(1, first.recovery.automaticRetries)
        val stale = checkNotNull(network.listener.get())
        ui { player.pause() }
        await(Phase.PAUSED)
        assertNull(network.listener.get())
        network.online = true
        stale()
        assertNull(events.poll(650, TimeUnit.MILLISECONDS))
        network.online = false
        ui { player.resume() }
        assertEquals(first.recovery, waiting().recovery)
        ui { player.background() }
        await(Phase.SUSPENDED)
        assertNull(network.listener.get())
        ui { player.foreground() }
        assertEquals(first.recovery, waiting().recovery)
        ui { player.detach(activity.video) }
        await(Phase.SUSPENDED)
        assertNull(network.listener.get())
        ui { player.attach(activity.video) }
        assertEquals(first.recovery, waiting().recovery)
        network.signal(false)
        assertNull(events.poll(750, TimeUnit.MILLISECONDS))
        assertEquals(1, opened.get())
        network.signal(true)
        val restored = await(Phase.PLAYING)
        assertEquals(first.session, restored.session)
        assertEquals(2, restored.attempt)
        assertEquals(first.recovery, restored.recovery)
        assertNull(network.listener.get())
        activity.confirmSurfaceFrame()
        assertEquals(2, opened.get())
    }

    @Test fun backoffRechecksNetworkEvenIfLossNotificationWasMissed() {
        network.online = true
        network.loseAfterCheck.set(true)
        ui { player.play(ticket) }
        val reconnecting = await(Phase.RECOVERING, "正在重连")
        assertEquals(reconnecting.recovery, waiting().recovery)
        assertEquals(1, opened.get())
        val stale = checkNotNull(network.listener.get())
        network.signal(true)
        assertEquals(2, await(Phase.PLAYING).attempt)
        repeat(3) { stale() }
        assertEquals(2, await(Phase.PLAYING).attempt)
        assertEquals(2, opened.get())
    }

    @Test fun lossBeforeReadErrorDoesNotReopenOnResumeOrSurfaceReattach() {
        network.online = true
        failNext.set(false)
        ui { player.play(ticket) }
        val initial = await(Phase.PLAYING)
        network.online = false
        ui { player.pause() }
        await(Phase.PAUSED)
        ui { player.resume() }
        assertEquals(PlaybackRecovery(), waiting().recovery)
        assertEquals(1, opened.get())
        val checks = network.checks.get()
        network.signal(true)
        assertEquals(2, await(Phase.PLAYING).attempt)
        assertEquals(checks + 1, network.checks.get())
        network.online = false
        ui { player.detach(activity.video) }
        await(Phase.SUSPENDED)
        ui { player.attach(activity.video) }
        assertEquals(PlaybackRecovery(), waiting().recovery)
        val old = checkNotNull(network.listener.get())
        ui { player.demo() }
        assertEquals(initial.session + 1, await(Phase.PLAYING).session)
        assertNull(network.listener.get())
        network.online = true
        old()
        assertEquals(1, await(Phase.PLAYING).attempt)
        assertEquals(2, opened.get())
    }

    @Test fun stopDuringNetworkQueryCannotStartAnotherAttempt() {
        network.online = true
        failNext.set(false)
        ui { player.play(ticket) }
        val initial = await(Phase.PLAYING)
        network.online = false
        ui { player.pause() }
        await(Phase.PAUSED)
        ui { player.resume() }
        waiting()
        val querying = CountDownLatch(1)
        val release = CountDownLatch(1)
        network.beforeCheck.set {
            querying.countDown()
            check(release.await(5, TimeUnit.SECONDS))
        }
        network.signal(true)
        try {
            assertTrue(querying.await(3, TimeUnit.SECONDS))
            ui { player.stop() }
        } finally {
            release.countDown()
        }
        val stopped = await(Phase.IDLE)
        assertEquals(initial.attempt, stopped.attempt)
        assertEquals(1, opened.get())
        assertNull(network.listener.get())
    }

    @Test fun stopAndCloseCancelNetworkWait() {
        ui { player.play(ticket) }
        waiting()
        val stale = checkNotNull(network.listener.get())
        ui { player.stop() }
        await(Phase.IDLE)
        assertNotNull(network.removed.poll(2, TimeUnit.SECONDS))
        assertNull(network.listener.get())
        failNext.set(true)
        ui { player.play(ticket) }
        waiting()
        network.online = true
        stale()
        assertNull(events.poll(700, TimeUnit.MILLISECONDS))
        ui { player.close() }
        assertNotNull(network.removed.poll(2, TimeUnit.SECONDS))
        assertNull(network.listener.get())
        assertNull(events.poll(700, TimeUnit.MILLISECONDS))
        assertEquals(2, opened.get())
    }

    @Test fun unavailableNotificationCannotSpinOrWaitForever() {
        network.canObserve = false
        ui { player.play(ticket) }
        val state = await(Phase.FAILED)
        assertEquals(FailureReason.NETWORK, state.recovery.lastFailure?.reason)
        assertEquals(1, opened.get())
        assertNull(network.listener.get())
    }
}
