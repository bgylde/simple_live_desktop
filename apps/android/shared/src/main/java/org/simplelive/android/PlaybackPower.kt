package org.simplelive.android

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import org.simplelive.danmaku.OverlayLoad

/** 仅由前台观看页面持有。主线程启停，初始 NORMAL，只报告临时档位变化。 */
class PlaybackPower internal constructor(
    private val source: PlaybackPowerSource,
    private val timer: PlaybackPowerTimer,
    private val changed: (OverlayLoad) -> Unit,
) {
    constructor(context: Context, changed: (OverlayLoad) -> Unit) :
        this(AndroidPowerSource(context.applicationContext), MainPowerTimer(), changed)

    private var active: Session? = null

    fun start() {
        check(Looper.myLooper() == Looper.getMainLooper())
        if (active != null) return
        val session = Session()
        val subscription = source.subscribe(session::update)
        session.subscription = subscription
        active = session
        session.update(subscription.initial)
    }

    fun stop() {
        check(Looper.myLooper() == Looper.getMainLooper())
        val session = active ?: return
        active = null
        session.cancel()
        if (session.policy.load != OverlayLoad.NORMAL) changed(OverlayLoad.NORMAL)
    }

    private inner class Session {
        val policy = PlaybackPowerPolicy()
        lateinit var subscription: PowerSubscription
        private var pending: Runnable? = null

        fun update(reading: PowerReading?) {
            if (active !== this) return
            val prior = policy.load
            val oldDeadline = policy.deadlineMs
            if (reading == null) policy.elapse(timer.nowMs()) else policy.update(reading, timer.nowMs())
            val deadline = policy.deadlineMs
            if (deadline != oldDeadline || pending == null) {
                pending?.let(timer::cancel)
                pending = null
                if (deadline != null) {
                    val task = object : Runnable {
                        override fun run() {
                            if (active !== this@Session || pending !== this) return
                            pending = null
                            update(null)
                        }
                    }
                    pending = task
                    timer.at(deadline, task)
                }
            }
            if (prior != policy.load) changed(policy.load)
        }

        fun cancel() {
            pending?.let(timer::cancel)
            pending = null
            subscription.cancel()
        }
    }
}

/** 订阅时返回初值，后续变化全部在主线程送达。 */
internal fun interface PlaybackPowerSource {
    fun subscribe(changed: (PowerReading) -> Unit): PowerSubscription
}

internal class PowerSubscription(val initial: PowerReading, val cancel: () -> Unit)

internal interface PlaybackPowerTimer {
    fun nowMs(): Long
    fun at(uptimeMs: Long, task: Runnable)
    fun cancel(task: Runnable)
}

private class MainPowerTimer : PlaybackPowerTimer {
    private val main = Handler(Looper.getMainLooper())
    override fun nowMs() = SystemClock.uptimeMillis()
    override fun at(uptimeMs: Long, task: Runnable) { main.postAtTime(task, uptimeMs) }
    override fun cancel(task: Runnable) = main.removeCallbacks(task)
}
