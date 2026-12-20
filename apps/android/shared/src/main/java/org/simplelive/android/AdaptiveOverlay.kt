package org.simplelive.android

import android.content.Context
import org.simplelive.danmaku.DanmakuView
import org.simplelive.danmaku.OverlayLoad

/** 每个播放视图各自持有，只在房间和窗口同时允许时订阅。所有调用均在主线程。 */
internal class AdaptiveOverlay(private val subscribe: () -> (() -> Unit)) {
    constructor(overlay: DanmakuView) : this(overlay.context, overlay::setLoad)

    constructor(context: Context, apply: (OverlayLoad) -> Unit) : this({
        val observer = PlaybackPower(context.applicationContext, apply)
        observer.start()
        observer::stop
    })

    private var visible = false
    private var wanted = false
    private var unsubscribe: (() -> Unit)? = null
    val observing get() = unsubscribe != null

    fun visibility(value: Boolean) {
        visible = value
        sync()
    }

    fun playback(
        live: Boolean,
        playing: Boolean,
        background: Boolean,
        pip: Boolean = false,
        listening: Boolean = false,
        enabled: Boolean,
        adaptive: Boolean,
    ) {
        wanted = live && playing && !background && !pip && !listening && enabled && adaptive
        sync()
    }

    fun stop() {
        wanted = false
        sync()
    }

    private fun sync() {
        if (visible && wanted) {
            if (!observing) unsubscribe = subscribe()
        } else {
            unsubscribe?.invoke()
            unsubscribe = null
        }
    }
}
