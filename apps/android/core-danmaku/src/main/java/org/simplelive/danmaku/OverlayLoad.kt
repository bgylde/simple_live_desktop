package org.simplelive.danmaku

/** 宿主按设备状态选择的临时绘制档位，独立于用户保存的样式。 */
enum class OverlayLoad(internal val label: String) {
    NORMAL("正常"),
    REDUCED("精简"),
    SAVING("节能");

    // 节能档通过限制帧率与同屏数量省电，不再用黑色底框替代文字描边。
    internal val outline get() = true

    internal fun fps(requested: Int) = if (this == SAVING) minOf(requested, 20) else requested

    internal fun visibleLimit(requestedFps: Int): Int {
        val normal = when {
            requestedFps <= 20 -> 40
            requestedFps <= 30 -> 100
            else -> 200
        }
        return when (this) {
            NORMAL -> normal
            REDUCED -> normal / 2
            SAVING -> minOf(normal / 2, 40)
        }
    }
}
