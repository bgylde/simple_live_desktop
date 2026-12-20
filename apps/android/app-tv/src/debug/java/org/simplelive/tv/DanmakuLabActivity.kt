package org.simplelive.tv

import android.view.Gravity
import android.view.SurfaceView
import android.view.ViewGroup
import android.widget.FrameLayout
import org.simplelive.danmaku.DanmakuDemoActivity
import org.simplelive.player.Backend
import org.simplelive.player.LivePlayer
import org.simplelive.player.Phase

/** 调试包内给同一块弹幕画布增加可选的本地视频层。 */
class DanmakuLabActivity : DanmakuDemoActivity() {
    override val videos = listOf("无视频", "Media3 · FLV", "MediaCodec · FLV", "RustFLV")
    private var player: LivePlayer? = null
    private var surface: SurfaceView? = null
    private var details = ""
    override val videoInfo get() = details
    // 保留最后一次播放的结构化结果，即使自动离场已经移除了 Surface。
    internal var actualBackend: Backend? = null
        private set
    internal var uninterrupted = false
        private set

    override fun startVideo(stage: FrameLayout, choice: Int, ready: () -> Unit, failed: () -> Unit) {
        val requested = when (choice) {
            1 -> Backend.MEDIA3
            2 -> Backend.MEDIA_CODEC
            3 -> Backend.RUST_FLV
            else -> return failed()
        }
        actualBackend = null
        uninterrupted = true
        var firstAttempt: Int? = null
        val video = SurfaceView(this)
        val width = minOf(stage.width, stage.height * 16 / 9)
        stage.addView(video, 0, FrameLayout.LayoutParams(width, width * 9 / 16, Gravity.CENTER))
        surface = video
        val engine = LivePlayer(this) { state ->
            if (state.phase == Phase.RECOVERING || firstAttempt != null &&
                (firstAttempt != state.attempt || state.phase != Phase.PLAYING)
            ) uninterrupted = false
            when (state.phase) {
                Phase.PLAYING -> {
                    if (firstAttempt == null) firstAttempt = state.attempt
                    actualBackend = state.media.backend
                    val note = when {
                        actualBackend == null -> "后端未知 · "
                        actualBackend != requested -> "已回退 · "
                        !uninterrupted -> "播放中断过 · "
                        else -> ""
                    }
                    details = note + state.diagnostics.substringBefore('\n')
                    ready()
                }
                Phase.FAILED, Phase.PAUSED -> failed()
                else -> Unit
            }
        }
        player = engine
        engine.attach(video)
        engine.backend(requested)
        engine.demo("demo.flv")
    }

    override fun stopVideo() {
        player?.close()
        player = null
        surface?.let { (it.parent as? ViewGroup)?.removeView(it) }
        surface = null
        details = ""
    }
}
