package org.simplelive.tv

import android.os.Handler
import android.os.Looper
import org.simplelive.player.PlaybackState

/** 只在仪器线程等待当前页面的异步关闭，避免前一用例在下一用例起播时仍在拆除输出。 */
internal fun Handler.awaitPlayerShutdown() {
    check(Looper.myLooper() != Looper.getMainLooper())
    val worker = looper.thread
    worker.join(5_000)
    check(!worker.isAlive) { "播放页退出后控制线程未停止" }
}

/** 外网访客和离线样本共用，只取枚举、计数和存在性，不包含地址、标题或错误正文。 */
internal fun PlaybackState.progressSummary(): String {
    val last = recovery.lastFailure
    return "会话 $session 尝试 $attempt $phase ${media.backend} " +
        "视频解码器 ${media.videoDecoder != null} 音频解码器 ${media.audioDecoder != null} " +
        "关键帧 ${media.firstKeyframeMs} 提交 ${frames.submittedFrames} 首帧 ${frames.firstCallbackMs} " +
        "最近故障 ${last?.stage}/${last?.reason}"
}
