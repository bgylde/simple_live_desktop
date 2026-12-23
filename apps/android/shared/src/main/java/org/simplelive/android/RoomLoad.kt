package org.simplelive.android

import org.simplelive.bridge.RequestSlot
import org.simplelive.player.Phase
import org.simplelive.player.PlaybackFailure
import org.simplelive.player.PlaybackState
import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.RoomEntry
import uniffi.simple_live_ffi.RoomInfo
import uniffi.simple_live_ffi.lowerPlaybackQuality

/** 挂起只保留请求意图。当前票据由观看页持有，过期重开时使用原画质 ID。 */
internal sealed class RoomLoad(val quality: String?) {
    class Open(
        preferred: String? = null,
        // 首次进房时可在工作线程根据已获配的菜单选档，先选档再启动播放器。
        val chooseQuality: ((RoomEntry) -> String?)? = null,
    ) : RoomLoad(preferred)
    class Refresh(previous: String?) : RoomLoad(previous)
    class Select(val id: String, val lowerAfter: PlaybackFailure? = null) : RoomLoad(id)

    val lowering get() = this is Select && lowerAfter != null
}

/** 和页面一起在主线程使用。后台取消在途任务，恢复时不重置过期刷新的次数。 */
internal class RoomRequests(private val slot: RequestSlot = RequestSlot()) {
    var pending: RoomLoad? = null
        private set
    var canRefresh = true
        private set
    var selectedQuality: String? = null
        private set
    private var requestedLower: PlaybackFailure? = null
    private var handedOff: PlaybackFailure? = null
    private var restricted = false

    /** 同一终态可能因 Surface、诊断或前后台变化多次送达。选档失败也不能循环请求。 */
    fun lower(entry: RoomEntry?, current: Int, state: PlaybackState): RoomLoad.Select? {
        if (pending != null || restricted || entry?.ticket == null || state.phase != Phase.FAILED ||
            !state.canLowerQuality || state.expired) return null
        val cause = state.recovery.lastFailure ?: return null
        if (cause == requestedLower || cause.session != state.session || cause.attempt != state.attempt) return null
        val active = entry.qualities.getOrNull(current) ?: return null
        requestedLower = cause
        // 只比较已获配的菜单，不查站点。选档仍通过同一张票据异步申请。
        val id = lowerPlaybackQuality(entry.room.site, active.id, entry.qualities.map { it.id }) ?: return null
        return RoomLoad.Select(id, cause)
    }

    /** 暂停或唤醒可在控制线程交接前重新发布旧终态，不能据此关闭新票据的弹幕。 */
    fun superseded(state: PlaybackState): Boolean {
        val cause = handedOff ?: return false
        if (state.recovery.qualityFallbacks == 0 && state.recovery.lastFailure == cause) return true
        handedOff = null
        return false
    }

    fun cancel() {
        slot.cancel()
        pending = null
    }

    fun suspendLoad(resume: RoomLoad? = pending) {
        slot.cancel()
        pending = resume
    }

    fun run(
        load: RoomLoad,
        target: RoomInfo,
        old: RoomEntry?,
        failed: (Throwable) -> Unit,
        done: (RoomEntry) -> Unit,
    ) {
        pending = load
        if (load !is RoomLoad.Select) canRefresh = load is RoomLoad.Open
        slot.run({ req ->
            if (load is RoomLoad.Select) {
                req.selectQuality(checkNotNull(old?.ticket), load.id) to load.id
            } else {
                val opened = req.openRoom(target.site, target.id)
                val ticket = opened.ticket
                val wanted = try {
                    load.quality ?: (load as? RoomLoad.Open)?.chooseQuality?.invoke(opened)
                } catch (error: Throwable) {
                    ticket?.close()
                    throw error
                }
                if (wanted != null && ticket != null && opened.qualities.indexOfFirst { it.id == wanted } > 0)
                    ticket.use { req.selectQuality(it, wanted) to wanted }
                else opened to opened.qualities.firstOrNull()?.id
            }
        }, { error ->
            pending = null
            // 即使旧流同时报告过期，也不能在站点拒绝访问或限流之后自动再发请求。
            if (error !is LiveException.Network && error !is LiveException.Timeout &&
                error !is LiveException.Expired && error !is LiveException.Unsupported
            ) {
                canRefresh = false
                restricted = true
            }
            failed(error)
        }, { it.first.ticket?.close() }) { (result, quality) ->
            pending = null
            selectedQuality = quality
            restricted = result.ticket == null
            handedOff = (load as? RoomLoad.Select)?.lowerAfter?.takeIf { result.ticket != null }
            if (load is RoomLoad.Select && result.ticket != null) canRefresh = true
            done(result)
        }
    }
}
