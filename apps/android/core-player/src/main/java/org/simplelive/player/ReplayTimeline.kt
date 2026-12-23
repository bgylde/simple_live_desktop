package org.simplelive.player

/** 固定 AVC 回放的显示顺序。循环长度含末帧之后的填充，不能由帧间隔反推。 */
internal class ReplayTimeline(ptsUs: List<Long>, val cycleMs: Long) {
    private val cycleUs: Long
    private val offsets: LongArray
    val framesPerCycle: Int get() = offsets.size

    init {
        require(ptsUs.isNotEmpty()) { "回放没有视频帧" }
        require(cycleMs in 1L..(Long.MAX_VALUE / 1_000L)) { "回放周期无效" }
        cycleUs = cycleMs * 1_000L
        offsets = ptsUs.toLongArray()
        offsets.sort()
        val origin = offsets.first()
        require(origin >= 0L) { "回放时间戳为负" }
        require(offsets.last() - origin < cycleUs) { "视频帧超出回放周期" }
        for (i in offsets.indices) {
            offsets[i] -= origin
            require(i == 0 || offsets[i] > offsets[i - 1]) { "回放时间戳重复" }
        }
    }

    /** 只接受精确的样本时间。结束序号减开始序号即为 (start, end] 的应显示帧数。 */
    fun frameIndex(relativePtsUs: Long): Long {
        require(relativePtsUs >= 0L) { "相对时间戳为负" }
        val position = offsets.binarySearch(relativePtsUs % cycleUs)
        require(position >= 0) { "时间戳未对应到回放视频帧" }
        val cycle = relativePtsUs / cycleUs
        // 每个微秒最多一帧，因此绝对序号不会超过 relativePtsUs。
        return cycle * framesPerCycle + position
    }
}
