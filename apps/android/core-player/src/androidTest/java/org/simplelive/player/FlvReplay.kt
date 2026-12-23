package org.simplelive.player

import uniffi.simple_live_ffi.LiveException
import uniffi.simple_live_ffi.NoHandle
import uniffi.simple_live_ffi.PlaybackTicket
import uniffi.simple_live_ffi.StreamReader
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger

/** 仅接受矩阵脚本的 AVC/AAC 输入。循环时保持音视频 PTS 单调，不把 EOS 和固定时长元数据送入直播管道。 */
internal class FlvReplay(private val bytes: ByteArray, private val fault: Fault = Fault.NONE) :
    PlaybackTicket(NoHandle) {
    enum class Fault { NONE, DELAY_VIDEO, DISCONNECT }
    private class Tag(val offset: Int, val size: Int, val timestamp: Int, val video: Boolean, val config: Boolean)

    val opened = AtomicInteger()
    val released = AtomicInteger()
    private val firstFrames = CountDownLatch(1)
    fun confirmPlayback() = firstFrames.countDown()
    private val tags = mutableListOf<Tag>()
    private val cycleMs: Long
    val timeline: ReplayTimeline
    private val delayed: List<Tag>

    init {
        fun u8(offset: Int) = bytes[offset].toInt() and 255
        fun u24(offset: Int) = (u8(offset) shl 16) or (u8(offset + 1) shl 8) or u8(offset + 2)
        require(bytes.decodeToString(0, 3) == "FLV" && u8(4) == 5 && u24(6) == 9)
        var offset = 13
        var audioPackets = 0L
        val videoPtsUs = mutableListOf<Long>()
        while (offset < bytes.size) {
            val type = u8(offset)
            val size = u24(offset + 1) + 15
            require(size >= 17 && offset + size <= bytes.size)
            val timestamp = u24(offset + 4) or (u8(offset + 7) shl 24)
            val payload = u8(offset + 12)
            if (type in 8..9 && payload in 0..1) {
                if (type == 8 && payload == 1) audioPackets++
                if (type == 9 && payload == 1) {
                    // 只计 AVC NALU 标签，跳过序列头与结束标记。CTS 为有符号 24 位。
                    require(size > 20 && (u8(offset + 11) and 15) == 7)
                    val ctsMs = (u24(offset + 13) shl 8) shr 8
                    videoPtsUs.add((timestamp.toLong() + ctsMs) * 1_000L)
                }
                tags.add(Tag(offset, size, timestamp, type == 9, payload == 0))
            }
            offset += size
        }
        // 此固定输入的 AAC-LC 帧各 1024 个采样，48 kHz。包含编码填充的周期为 12032 ms。
        require(audioPackets == 564L && tags.count { it.config } == 2)
        cycleMs = audioPackets * 1024 / 48
        timeline = ReplayTimeline(videoPtsUs, cycleMs)
        // 该合成源没有前导 B 帧，播放器首次收到的视频包即为相对时间原点。
        require(videoPtsUs.first() == videoPtsUs.min())
        // 先发音频再补视频，轨道内部字节和时间戳均不改动。
        val (held, rest) = tags.partition { it.video && it.timestamp in 2_000 until 6_600 }
        val resume = rest.indexOfFirst { it.timestamp >= 6_600 }
        require(resume > 0 && held.isNotEmpty())
        delayed = rest.toMutableList().apply { addAll(resume, held) }
    }

    override fun reader(index: Int): StreamReader {
        check(index == 0)
        val attempt = opened.incrementAndGet()
        return object : StreamReader(NoHandle) {
            override fun failureDetail(): String? = null
            @Volatile private var stopped = false
            private var cycle = 0L
            private var position = -1
            private var cursor = 0
            private val header = Tag(0, 13, 0, false, false)

            override fun open() = "flv"

            override fun read(maxBytes: Int): ByteArray {
                if (stopped) throw LiveException.Cancelled()
                if (position == tags.size) {
                    cycle++
                    position = 0
                }
                val active = if (cycle == 0L && fault == Fault.DELAY_VIDEO) delayed else tags
                if (cycle > 0) while (active[position].config) position++
                val tag = if (position < 0) header else active[position]
                if (fault == Fault.DISCONNECT && attempt == 1 && tag.timestamp >= 8_000) {
                    // 参考后端可能一次预读较多数据。确保故障确实发生在已验证出画之后。
                    check(firstFrames.await(15, TimeUnit.SECONDS))
                    if (stopped) throw LiveException.Cancelled()
                    throw LiveException.Network()
                }
                val count = minOf(maxBytes, tag.size - cursor)
                val begin = tag.offset + cursor
                val chunk = bytes.copyOfRange(begin, begin + count)
                if (cycle > 0 && cursor < 8) {
                    val stamp = tag.timestamp + cycle * cycleMs
                    for (i in maxOf(4, cursor) until minOf(8, cursor + count)) {
                        val shift = if (i == 7) 24 else 8 * (6 - i)
                        chunk[i - cursor] = (stamp ushr shift).toByte()
                    }
                }
                cursor += count
                if (cursor == tag.size) {
                    position++
                    cursor = 0
                }
                return chunk
            }

            override fun cancel() {
                stopped = true
                firstFrames.countDown()
            }

            override fun close() {
                released.incrementAndGet()
                super.close()
            }
        }
    }
}
