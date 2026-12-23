package org.simplelive.android

import org.simplelive.danmaku.DanmakuView
import org.simplelive.player.Phase

/** 同房换画质、换线和恢复期间保留现有订阅。未起播的房间不会因此提前订阅。 */
internal fun DanmakuView.followPlayback(phase: Phase) {
    val hold = phase == Phase.PREPARING || phase == Phase.BUFFERING || phase == Phase.RECOVERING
    setPlaying(phase == Phase.PLAYING, buffering = hold)
}
