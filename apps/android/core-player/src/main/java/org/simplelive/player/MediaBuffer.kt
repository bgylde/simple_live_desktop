package org.simplelive.player

import java.util.ArrayDeque
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock

internal class Sample<T>(val timeUs: Long, val format: T, val bytes: ByteArray)

/** 每路只有一个生产者和一个消费者。时间戳以微秒计，允许少量 B 帧重排。 */
internal class MediaBuffer<T>(private val byteLimit: Int, private val durationLimitUs: Long = 2_000_000) {
    private val lock = ReentrantLock()
    private val writable = lock.newCondition()
    private val queue = ArrayDeque<Sample<T>>()
    private var bytes = 0
    private var previousUs: Long? = null
    private var generation = 0L
    private var awaitingKeyframe = false
    @Volatile var disabled = false
        private set
    @Volatile var blocked = false
        private set

    /** 关闭视频时立即解除背压，音频仍能继续解封装。恢复时必须等新的关键帧。 */
    fun setVideoEnabled(enabled: Boolean) = lock.withLock {
        if (disabled == !enabled) return@withLock
        disabled = !enabled
        generation++
        awaitingKeyframe = true
        previousUs = null
        queue.clear()
        bytes = 0
        writable.signalAll()
    }

    fun put(sample: Sample<T>, keyframe: Boolean = false) = lock.withLock {
        if (disabled || (awaitingKeyframe && !keyframe)) return@withLock
        val entered = generation
        require(sample.bytes.size in 1..byteLimit)
        previousUs?.let { require(sample.timeUs - it in -500_000..5_000_000) }
        while (queue.size >= 512 || bytes + sample.bytes.size > byteLimit ||
            queue.isNotEmpty() && sample.timeUs - queue.first.timeUs > durationLimitUs
        ) {
            blocked = true
            try {
                writable.await()
            } finally {
                blocked = false
            }
            if (entered != generation) return@withLock
        }
        awaitingKeyframe = false
        queue.addLast(sample)
        bytes += sample.bytes.size
        previousUs = sample.timeUs
    }

    val durationUs: Long get() = lock.withLock {
        if (queue.isEmpty()) 0L else maxOf(0L, queue.last.timeUs - queue.first.timeUs)
    }

    fun peek(): Sample<T>? = lock.withLock { queue.peekFirst() }

    fun remove() = lock.withLock {
        bytes -= queue.removeFirst().bytes.size
        writable.signal()
    }
}

/** AudioTrack 播放位置为无符号 32 位帧计数。按实际播完的 PCM 帧而非已写入帧推进。 */
internal class AudioClock(private val originUs: Long, private val sampleRate: Int) {
    private var previous = 0
    private var frames = 0L

    fun positionUs(head: Int): Long {
        frames += (head - previous).toLong() and 0xffff_ffffL
        previous = head
        return originUs + frames * 1_000_000L / sampleRate
    }
}
