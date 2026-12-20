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
    private val avc by lazy { hardware(MediaFormat.MIMETYPE_VIDEO_AVC) }
    private val hevc by lazy { hardware(MediaFormat.MIMETYPE_VIDEO_HEVC) }

    fun clearActive() { active = emptyList() }

    fun order(selection: SourceSelection?, flags: List<Boolean>, backend: Backend, index: Int): List<Int> {
        clearActive()
        if (selection == null || flags.size != selection.codecs.size || flags.size < 2) return emptyList()
        val time = now()
        recent.entries.removeAll { time - it.value >= 90_000L }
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
            codec + transport + if (line in recent) 8 else 0
        }.map { it.index }
    }

    fun failed(index: Int, issue: PlaybackIssue) {
        val line = active.getOrNull(index) ?: return
        when (issue.fault) {
            Fault.FORMAT, Fault.HEVC_UNAVAILABLE, Fault.FROZEN, Fault.NETWORK -> Unit
            else -> return
        }
        recent.remove(line)
        recent[line] = now()
        if (recent.size > 48) recent.remove(recent.keys.first())
    }

    fun presented(index: Int) {
        active.getOrNull(index)?.let { recent.remove(it) }
    }
}
