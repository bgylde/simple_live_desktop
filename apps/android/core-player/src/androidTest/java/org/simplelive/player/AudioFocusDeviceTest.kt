package org.simplelive.player

import android.content.BroadcastReceiver
import android.content.Intent
import android.media.AudioAttributes
import android.media.AudioFocusRequest
import android.media.AudioManager
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.SystemClock
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import org.junit.runner.RunWith
import java.util.concurrent.CountDownLatch
import java.util.concurrent.FutureTask
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** 只播放本地合成 FLV。默认从同一进程另行请求系统焦点，不修改音量、路由和系统设置。 */
@RunWith(AndroidJUnit4::class)
class AudioFocusDeviceTest {
    private val inst = InstrumentationRegistry.getInstrumentation()
    private val args = InstrumentationRegistry.getArguments()
    private val mode = args.getString("focusMode", "system")
    private val backend = Backend.valueOf(args.getString("focusBackend", "MEDIA3"))
    private val events = LinkedBlockingQueue<PlaybackState>()
    private lateinit var activity: PlayerTestActivity
    private lateinit var player: LivePlayer
    private lateinit var control: Handler

    private fun Any.member(name: String): Any? = javaClass.getDeclaredField(name).apply {
        isAccessible = true
    }.get(this)

    /** 监听器把事件异步转交给控制线程。排在事件之后检查，避免把未执行误判为忽略。 */
    private fun <T> inspect(block: () -> T): T {
        val sample = FutureTask { block() }
        check(control.post(sample))
        return sample.get(5, TimeUnit.SECONDS)
    }

    private fun listener() = inspect {
        checkNotNull(player.member("focus")).member("active") as AudioManager.OnAudioFocusChangeListener?
    }

    private fun report(message: String) = inst.sendStatus(0, Bundle().apply {
        putString("stream", "\nSLFOCUS $backend $message\n")
    })

    @Before fun start() {
        require(mode == "system" || mode == "callback")
        val intent = Intent(inst.targetContext, PlayerTestActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
        activity = inst.startActivitySync(intent) as PlayerTestActivity
        inst.waitForIdleSync()
        inst.runOnMainSync {
            player = LivePlayer(activity) { events.offer(it) }
            control = player.member("control") as Handler
            player.attach(activity.video)
            player.backend(backend)
            player.demo()
        }
    }

    @After fun finish() {
        inst.runOnMainSync {
            if (::player.isInitialized) player.close()
            if (::activity.isInitialized) activity.finish()
        }
    }

    private fun await(phase: Phase): PlaybackState {
        val deadline = SystemClock.elapsedRealtime() + 12_000
        var last: PlaybackState? = null
        while (SystemClock.elapsedRealtime() < deadline) {
            val state = events.poll(300, TimeUnit.MILLISECONDS) ?: continue
            last = state
            if (state.phase != phase) {
                check(state.phase != Phase.FAILED && state.phase != Phase.RECOVERING) { state.diagnostics }
                continue
            }
            if (phase == Phase.SUSPENDED && state.message != "等待音频焦点") continue
            if (phase == Phase.PLAYING && state.frames.firstCallbackMs == null) continue
            return state
        }
        val actual = inspect { player.member("state") as PlaybackState }
        error("$mode 焦点测试未进入 $phase，当前 ${actual.phase}，最近回调 ${last?.phase}")
    }

    private fun playing(previous: PlaybackState? = null): PlaybackState {
        val frame = await(Phase.PLAYING)
        assertEquals(backend, frame.media.backend)
        if (previous != null) {
            assertEquals(previous.session, frame.session)
            assertEquals(previous.attempt + 1, frame.attempt)
        }
        assertNotNull(listener())
        activity.confirmSurfaceFrame()
        return frame
    }

    private fun checkState(phase: Phase, before: PlaybackState, owner: AudioManager.OnAudioFocusChangeListener?) {
        inspect {
            val state = player.member("state") as PlaybackState
            assertEquals(phase, state.phase)
            assertEquals(before.session, state.session)
            assertEquals(before.attempt, state.attempt)
            assertSame(owner, checkNotNull(player.member("focus")).member("active"))
            assertEquals(phase == Phase.PLAYING, player.member("output") != null)
            assertEquals(phase == Phase.PLAYING, player.member("pipe") != null)
        }
    }

    private fun paused(before: PlaybackState) {
        await(Phase.PAUSED)
        checkState(Phase.PAUSED, before, null)
    }

    private fun confirmNoAutomaticResume(before: PlaybackState) {
        // 系统归还焦点可能晚于 abandonAudioFocus 返回。期间不允许重新准备媒体。
        assertNull("意外恢复播放", events.poll(750, TimeUnit.MILLISECONDS))
        checkState(Phase.PAUSED, before, null)
        inst.runOnMainSync { player.resume() }
        playing(before)
    }

    private fun transient(before: PlaybackState, owner: AudioManager.OnAudioFocusChangeListener) {
        await(Phase.SUSPENDED)
        checkState(Phase.SUSPENDED, before, owner)
    }

    @Suppress("DEPRECATION")
    private fun compete(gain: Int, owner: AudioManager.OnAudioFocusChangeListener, during: () -> Unit) {
        if (mode == "callback") {
            val change = when (gain) {
                AudioManager.AUDIOFOCUS_GAIN -> AudioManager.AUDIOFOCUS_LOSS
                AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK -> AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK
                else -> AudioManager.AUDIOFOCUS_LOSS_TRANSIENT
            }
            owner.onAudioFocusChange(change)
            during()
            if (gain != AudioManager.AUDIOFOCUS_GAIN) owner.onAudioFocusChange(AudioManager.AUDIOFOCUS_GAIN)
            return
        }
        val audio = checkNotNull(activity.getSystemService(AudioManager::class.java))
        val rival = object : AudioManager.OnAudioFocusChangeListener {
            override fun onAudioFocusChange(change: Int) = Unit
        }
        val request = if (Build.VERSION.SDK_INT >= 26) {
            AudioFocusRequest.Builder(gain)
                .setAudioAttributes(AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_MEDIA)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setOnAudioFocusChangeListener(rival)
                .build()
        } else null
        val result = if (Build.VERSION.SDK_INT >= 26) {
            audio.requestAudioFocus(checkNotNull(request))
        } else {
            audio.requestAudioFocus(rival, AudioManager.STREAM_MUSIC, gain)
        }
        try {
            assertEquals("系统未授予第二个焦点请求", AudioManager.AUDIOFOCUS_REQUEST_GRANTED, result)
            during()
        } finally {
            if (Build.VERSION.SDK_INT >= 26) audio.abandonAudioFocusRequest(checkNotNull(request))
            else audio.abandonAudioFocus(rival)
        }
    }

    private fun roundTrip(gain: Int) {
        val first = playing()
        val owner = checkNotNull(listener())
        compete(gain, owner) { transient(first, owner) }
        val resumed = playing(first)
        assertSame(owner, listener())
        report("$mode 焦点请求 $gain，挂起后同一会话重新出画，尝试 ${first.attempt} → ${resumed.attempt}")
    }

    @Test fun transientLossAndGainRebuildOutput() = roundTrip(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)

    @Test fun mayDuckAlsoPausesVideoAndAudio() = roundTrip(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT_MAY_DUCK)

    private fun regainWhileWaiting(before: PlaybackState, owner: AudioManager.OnAudioFocusChangeListener) {
        owner.onAudioFocusChange(AudioManager.AUDIOFOCUS_GAIN)
        await(Phase.PREPARING)
        checkState(Phase.PREPARING, before, owner)
        inspect { assertNotNull(player.member("releaseWait")) }
    }

    /** 在真实输出挂起后模拟尚未退出的旧线程。只登记在当前播放器，直接投递焦点回调控制顺序。 */
    private fun withRetiringOutput(
        before: PlaybackState,
        owner: AudioManager.OnAudioFocusChangeListener,
        waiting: (Thread) -> Unit,
    ) {
        owner.onAudioFocusChange(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        transient(before, owner)
        val release = CountDownLatch(1)
        val worker = Thread({ release.await(30, TimeUnit.SECONDS) }, "FocusPendingRelease")
        worker.start()
        try {
            inspect { (player.member("releases") as OutputReleases).track(worker, SystemClock.uptimeMillis()) }
            regainWhileWaiting(before, owner)
            waiting(worker)
        } finally {
            release.countDown()
            worker.join(5_000)
            assertFalse("退出等待测试线程未结束", worker.isAlive)
        }
    }

    @Test fun regainedFocusSurvivesAnotherInterruptionWhileOutputRetires() {
        val first = playing()
        val owner = checkNotNull(listener())
        withRetiringOutput(first, owner) {
            owner.onAudioFocusChange(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT_CAN_DUCK)
            transient(first, owner)
            inspect { assertNull(player.member("releaseWait")) }
            regainWhileWaiting(first, owner)
        }
        playing(first)
        assertSame(owner, listener())
    }

    @Test fun pauseAndReleaseTimeoutAbandonRegainedFocus() {
        val first = playing()
        val owner = checkNotNull(listener())
        withRetiringOutput(first, owner) {
            inst.runOnMainSync { player.pause() }
            paused(first)
            inspect { assertNull(player.member("releaseWait")) }
        }
        owner.onAudioFocusChange(AudioManager.AUDIOFOCUS_GAIN)
        checkState(Phase.PAUSED, first, null)
        inst.runOnMainSync { player.resume() }
        val resumed = playing(first)
        val current = checkNotNull(listener())
        assertNotSame(owner, current)
        withRetiringOutput(resumed, current) { worker ->
            // 让同一个存活线程的退出时间跨过既有上限，由真实的下一次门闩检查触发超时。
            inspect { (player.member("releases") as OutputReleases).track(worker, SystemClock.uptimeMillis() - 3_001L) }
            val failed = await(Phase.FAILED)
            assertEquals(Fault.OUTPUT_BUSY.message, failed.message)
            assertEquals(resumed.recovery, failed.recovery)
            checkState(Phase.FAILED, resumed, null)
            inspect { assertNull(player.member("releaseWait")) }
        }
        current.onAudioFocusChange(AudioManager.AUDIOFOCUS_GAIN)
        checkState(Phase.FAILED, resumed, null)
    }

    @Test fun userPauseDuringLossTakesPrecedenceOverGain() {
        val first = playing()
        val owner = checkNotNull(listener())
        compete(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT, owner) {
            transient(first, owner)
            inst.runOnMainSync { player.pause() }
            paused(first)
        }
        confirmNoAutomaticResume(first)
        report("$mode 暂失焦点时手动暂停，只能主动继续")
    }

    @Test fun permanentLossRequiresExplicitResume() {
        val first = playing()
        compete(AudioManager.AUDIOFOCUS_GAIN, checkNotNull(listener())) { paused(first) }
        confirmNoAutomaticResume(first)
        report("$mode 永久失去焦点，只能主动继续")
    }

    @Test fun noisyCallbackPausesAndUnrelatedIntentIsIgnored() {
        val first = playing()
        val owner = checkNotNull(listener())
        val receiver = owner as BroadcastReceiver
        inst.runOnMainSync { receiver.onReceive(activity, Intent("org.simplelive.test.UNRELATED")) }
        checkState(Phase.PLAYING, first, owner)
        inst.runOnMainSync { receiver.onReceive(activity, Intent(AudioManager.ACTION_AUDIO_BECOMING_NOISY)) }
        paused(first)
        confirmNoAutomaticResume(first)
        report("注入接收器回调，忽略无关事件，拔出耳机事件后保持暂停")
    }

    @Test fun abandonedListenerCannotAffectReplacementSession() {
        val first = playing()
        val old = checkNotNull(listener())
        inst.runOnMainSync { player.stop() }
        await(Phase.IDLE)
        assertNull(listener())
        inst.runOnMainSync { player.demo() }
        val next = playing()
        val current = checkNotNull(listener())
        assertNotSame(old, current)
        assertEquals(first.session + 1, next.session)
        old.onAudioFocusChange(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        old.onAudioFocusChange(AudioManager.AUDIOFOCUS_LOSS)
        checkState(Phase.PLAYING, next, current)
        current.onAudioFocusChange(AudioManager.AUDIOFOCUS_LOSS_TRANSIENT)
        transient(next, current)
        old.onAudioFocusChange(AudioManager.AUDIOFOCUS_GAIN)
        checkState(Phase.SUSPENDED, next, current)
        current.onAudioFocusChange(AudioManager.AUDIOFOCUS_GAIN)
        playing(next)
        report("注入过期监听器回调，旧失焦未中断新会话，旧获焦未提前恢复")
    }
}
