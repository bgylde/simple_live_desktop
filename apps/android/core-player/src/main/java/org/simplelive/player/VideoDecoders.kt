package org.simplelive.player

import android.media.MediaFormat
import android.os.Build
import androidx.annotation.OptIn
import androidx.media3.common.Format
import androidx.media3.common.util.UnstableApi
import androidx.media3.exoplayer.mediacodec.MediaCodecSelector

/** 查询在播放控制线程执行。沿用 Media3 的解码器缓存和厂商顺序，不申请硬件资源。 */
@OptIn(UnstableApi::class)
private fun firstHardwareDecoder(mime: String, format: Format? = null): String? {
    // Android 10 前的 HEVC 无法确认软硬件类别，和 HevcPlatform 同样保守处理。
    if (mime == MediaFormat.MIMETYPE_VIDEO_HEVC && Build.VERSION.SDK_INT < 29) return null
    val candidates = try {
        MediaCodecSelector.DEFAULT.getDecoderInfos(mime, false, false)
    } catch (_: Exception) {
        return null
    }
    for (decoder in candidates) {
        if (!decoder.hardwareAccelerated || decoder.softwareOnly) continue
        try {
            if (format == null || decoder.isFormatSupported(format)) return decoder.name
        } catch (_: Exception) {
            // 个别驱动的能力查询可能失败，继续检查后续实现。
        }
    }
    return null
}

/** 仅用于线路预选。实际解码仍要核对分辨率、位深、解码器初始化和首帧。 */
internal fun hasHardwareDecoder(mime: String) = firstHardwareDecoder(mime) != null

@OptIn(UnstableApi::class)
internal fun preferredAvcDecoder(format: Format): String? =
    firstHardwareDecoder(MediaFormat.MIMETYPE_VIDEO_AVC, format)
