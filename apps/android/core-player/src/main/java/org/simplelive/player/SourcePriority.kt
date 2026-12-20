package org.simplelive.player

import android.media.MediaFormat
import android.os.SystemClock
import uniffi.simple_live_ffi.SourceVideoCodec

/** 仅用于当前播放器内的选线，不持久化房间、票据或媒体地址。 */
class SourceSelection(
    internal val group: String,
    internal val codecs: List<SourceVideoCodec>,
    internal val manual: Boolean,
)

/** 仅在播放控制线程使用。只调整尝试顺序，保留菜单和读取器的原始下标。 */
internal class SourcePriority(
    private val hardware: (String) -> Boolean = ::hasHardwareDecoder,
    private val now: () -> Long = SystemClock::elapsedRealtime,
) {
    private data class Line(val group: String, val index: Int, val hls: Boolean,
                            val codec: SourceVideoCodec, val backend: Backend)
    private val recent = LinkedHashMap<Line, Long>()
    private var active = emptyList<Line>()
    private var current: SourceSelection? = null
    private val rejected = mutableMapOf<Int, Line>()
    private val avc by lazy { hardware(MediaFormat.MIMETYPE_VIDEO_AVC) }
    private val hevc by lazy { hardware(MediaFormat.MIMETYPE_VIDEO_HEVC) }

    fun clearActive() {
        active = emptyList()
        current = null
        rejected.clear()
    }

    fun order(selection: SourceSelection?, flags: List<Boolean>, backend: Backend, index: Int): List<Int> {
        if (selection == null || flags.size != selection.codecs.size || flags.size < 2) {
            clearActive()
            return emptyList()
        }
        // 切播放器时复用同一个选择对象。重新取票后相同下标可能已是另一个地址。
        if (selection !== current) rejected.clear()
        current = selection
        val time = now()
        recent.entries.removeAll { time - it.value >= 90_000L }
        rejected.values.removeAll { it !in recent }
        active = flags.mapIndexed { i, hls -> Line(selection.group, i, hls, selection.codecs[i], backend) }
        return active.sortedBy { line ->
            if (selection.manual && line.index == index) return@sortedBy -1
            // 未声明编码的线路仍可尝试。HEVC-FLV 仅 Rust 路径支持，HLS 交给 Media3。
            val codec = when (line.codec) {
                SourceVideoCodec.HEVC -> when {
                    !line.hls && (backend != Backend.RUST_FLV || !hevc) -> 7
                    hevc -> 0
                    else -> 4
                }
                SourceVideoCodec.AVC -> if (avc) 0 else 1
                SourceVideoCodec.UNKNOWN -> 1
            }
            val transport = if (backend != Backend.MEDIA3 && line.hls) 2 else 0
            codec + transport + if (line in recent || line.index in rejected) 8 else 0
        }.map { it.index }
    }

    fun failed(index: Int, issue: PlaybackIssue) {
        val line = active.getOrNull(index) ?: return
        when (issue.fault) {
            Fault.FORMAT, Fault.HEVC_UNAVAILABLE, Fault.FROZEN, Fault.NETWORK -> Unit
            else -> return
        }
        val time = now()
        if (issue.rejectedRedirect) rejected[index] = line else rejected.remove(index)
        recent.remove(line)
        recent[line] = time
        if (recent.size > 48) recent.remove(recent.keys.first())
    }

    fun presented(index: Int) {
        active.getOrNull(index)?.let { line ->
            recent.remove(line)
            rejected.remove(index)?.let { recent.remove(it) }
        }
    }
}
