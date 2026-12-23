package org.simplelive.player

import android.content.Context
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaCodecList
import android.media.MediaFormat
import android.os.Build
import android.os.PowerManager

internal interface HevcPlatform {
    fun candidates(stream: HevcStream): List<HevcDecoder>
    fun create(decoder: HevcDecoder): MediaCodec
    fun thermalSafe(): Boolean
}

/** 在控制线程查询常规、非安全、非隧道式解码器。声明能力通过后仍要实际 configure、start 和出画。 */
internal class AndroidHevcPlatform(context: Context) : HevcPlatform {
    private val power by lazy { context.getSystemService(PowerManager::class.java) }

    override fun create(decoder: HevcDecoder): MediaCodec = MediaCodec.createByCodecName(decoder.name)

    override fun thermalSafe(): Boolean {
        if (Build.VERSION.SDK_INT < 29) return false
        return try {
            val level = power?.currentThermalStatus ?: return false
            level in PowerManager.THERMAL_STATUS_NONE until PowerManager.THERMAL_STATUS_SEVERE
        } catch (_: RuntimeException) {
            false
        }
    }

    override fun candidates(stream: HevcStream): List<HevcDecoder> {
        val required = MediaFormat.createVideoFormat(MediaFormat.MIMETYPE_VIDEO_HEVC, stream.width, stream.height)
        required.setInteger(MediaFormat.KEY_PROFILE, if (stream.depth == 10)
            MediaCodecInfo.CodecProfileLevel.HEVCProfileMain10 else MediaCodecInfo.CodecProfileLevel.HEVCProfileMain)
        val decoders = MediaCodecList(MediaCodecList.REGULAR_CODECS).codecInfos
        return decoders.mapNotNull { codec ->
            try {
                if (codec.isEncoder || (Build.VERSION.SDK_INT >= 29 && codec.isAlias)) return@mapNotNull null
                val name = codec.name
                if (name.endsWith(".secure", true) ||
                    codec.supportedTypes.none { it.equals(MediaFormat.MIMETYPE_VIDEO_HEVC, true) }) return@mapNotNull null
                val caps = codec.getCapabilitiesForType(MediaFormat.MIMETYPE_VIDEO_HEVC)
                if (caps.isFeatureRequired(MediaCodecInfo.CodecCapabilities.FEATURE_SecurePlayback) ||
                    caps.isFeatureRequired(MediaCodecInfo.CodecCapabilities.FEATURE_TunneledPlayback) ||
                    caps.videoCapabilities?.isSizeSupported(stream.width, stream.height) != true ||
                    !caps.isFormatSupported(required)) return@mapNotNull null
                val kind = when {
                    Build.VERSION.SDK_INT >= 29 && codec.isSoftwareOnly -> HevcDecoderKind.SOFTWARE
                    Build.VERSION.SDK_INT >= 29 && codec.isHardwareAccelerated -> HevcDecoderKind.HARDWARE
                    else -> HevcDecoderKind.UNVERIFIED
                }
                HevcDecoder(name, kind)
            } catch (_: RuntimeException) {
                // 单个厂商实现报错时继续检查其他候选。
                null
            }
        }
    }
}
