package org.simplelive.player

enum class HevcDecoderKind { HARDWARE, SOFTWARE, UNVERIFIED }

internal data class HevcStream(val width: Int, val height: Int, val depth: Int) {
    init {
        require(width in 1..4096 && height in 1..4096 && depth in listOf(8, 10))
    }

    val withinSoftwareLimit get() = depth == 8 && maxOf(width, height) <= 1280 && minOf(width, height) <= 720

    /** Android HEVC 要求 csd-0 依次装入带起始码的 VPS、SPS 和 PPS。 */
    fun csd(vps: ByteArray, sps: ByteArray, pps: ByteArray): ByteArray {
        for ((index, nal) in listOf(vps, sps, pps).withIndex()) {
            require(nal.size in 7..65_539)
            require(nal[0].toInt() == 0 && nal[1].toInt() == 0 && nal[2].toInt() == 0 && nal[3].toInt() == 1)
            require((nal[4].toInt() and 255) == (32 + index) * 2 && (nal[5].toInt() and 255) in 1..7)
        }
        return ByteArray(vps.size + sps.size + pps.size).also {
            vps.copyInto(it)
            sps.copyInto(it, vps.size)
            pps.copyInto(it, vps.size + sps.size)
        }
    }
}

internal data class HevcDecoder(val name: String, val kind: HevcDecoderKind)

/** 以视频 PTS 测短窗口。30 帧的毫秒级时间戳有取整误差，窗口端点允许相差 1 ms。 */
internal class HevcRate {
    @Volatile var accepted = false
        private set
    @Volatile var exceeded = false
        private set
    private var baseUs = Long.MIN_VALUE
    private var previousUs = Long.MIN_VALUE
    private var count = 0

    fun packet(ptsUs: Long) {
        if (exceeded) return
        val lastUs = previousUs
        previousUs = ptsUs
        if (lastUs == Long.MIN_VALUE || ptsUs - lastUs !in 1..1_000_000L) {
            baseUs = ptsUs
            count = 0
            accepted = false
            return
        }
        count++
        val span = ptsUs - baseUs
        if (span >= 190_000) {
            exceeded = count * 1_000_000L > (span + 1_000) * 30L
            accepted = !exceeded
            baseUs = ptsUs
            count = 0
        }
    }
}

/** 硬件和软件解码各至多选择一个实例。初次配置前不消费视频包。 */
internal class HevcPolicy(
    stream: HevcStream,
    available: List<HevcDecoder>,
    allowSoftware: Boolean,
    softwareOnly: Boolean,
) {
    val hardware = if (softwareOnly) null else available.firstOrNull { it.kind == HevcDecoderKind.HARDWARE }
    // 无可靠实现类别的解码器也不得绕过用户对软件解码的限制。
    val fallback = if (!allowSoftware || !stream.withinSoftwareLimit) null else
        available.firstOrNull { it.kind == HevcDecoderKind.SOFTWARE }
            ?: available.firstOrNull { it.kind == HevcDecoderKind.UNVERIFIED }
    private var startMs = -1L

    enum class Decision { HARDWARE, SOFTWARE, WAIT, REJECT }

    fun choose(nowMs: Long, rate: HevcRate, blocked: Boolean, thermalSafe: () -> Boolean): Decision {
        if (hardware != null) return Decision.HARDWARE
        if (fallback == null || rate.exceeded) return Decision.REJECT
        if (rate.accepted) return if (thermalSafe()) Decision.SOFTWARE else Decision.REJECT
        if (startMs < 0) startMs = nowMs
        return if (blocked || nowMs - startMs >= 300) Decision.REJECT else Decision.WAIT
    }
}
