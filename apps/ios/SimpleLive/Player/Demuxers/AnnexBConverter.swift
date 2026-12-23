import CoreMedia
import Darwin
import Foundation

/// Converts Annex-B NAL unit streams (3-byte or 4-byte start codes) to 4-byte big-endian length-prefixed
/// AVCC/HVCC format, and constructs CoreMedia video/audio format descriptions.
public enum AnnexBConverter {
    public static func stripStartCode(_ data: Data) -> Data {
        let bytes = [UInt8](data)
        if bytes.count >= 4 && bytes[0] == 0 && bytes[1] == 0 && bytes[2] == 0 && bytes[3] == 1 {
            return Data(bytes[4...])
        }
        if bytes.count >= 3 && bytes[0] == 0 && bytes[1] == 0 && bytes[2] == 1 {
            return Data(bytes[3...])
        }
        return data
    }

    /// Splits an Annex-B byte buffer into raw NAL units without start codes.
    public static func splitNALUs(_ data: Data) -> [Data] {
        guard !data.isEmpty else { return [] }
        return data.withUnsafeBytes { rawBuffer -> [Data] in
            guard let base = rawBuffer.bindMemory(to: UInt8.self).baseAddress else { return [] }
            let count = rawBuffer.count
            var ranges: [(Int, Int)] = []
            var i = 0
            var naluStart: Int? = nil

            while i + 2 < count {
                guard let hit = memchr(base + i, 0, count - 2 - i) else { break }
                let idx = base.distance(to: hit.assumingMemoryBound(to: UInt8.self))
                if idx + 2 < count && base[idx + 1] == 0 {
                    var startCodeLen = 0
                    if base[idx + 2] == 1 {
                        startCodeLen = 3
                    } else if idx + 3 < count && base[idx + 2] == 0 && base[idx + 3] == 1 {
                        startCodeLen = 4
                    }
                    if startCodeLen > 0 {
                        if let start = naluStart, idx > start {
                            ranges.append((start, idx))
                        }
                        i = idx + startCodeLen
                        naluStart = i
                        continue
                    }
                }
                i = idx + 1
            }
            if let start = naluStart, count > start {
                ranges.append((start, count))
            }
            return ranges.compactMap { s, e in
                guard e > s else { return nil }
                return Data(bytes: base + s, count: e - s)
            }
        }
    }

    /// Single-pass `memchr`-accelerated Annex-B to 4-byte length-prefixed AVCC/HVCC conversion.
    /// Allocates a single output buffer with zero intermediate `[Data]` slicing.
    public static func toLengthPrefixed(_ annexB: Data, isHevc: Bool, stripParameterSets: Bool = true) -> Data {
        guard annexB.count >= 4 else { return Data() }
        return annexB.withUnsafeBytes { rawBuffer -> Data in
            guard let base = rawBuffer.bindMemory(to: UInt8.self).baseAddress else { return Data() }
            let count = rawBuffer.count

            var output = Data()
            output.reserveCapacity(count + 16)

            var i = 0
            var naluStart = -1

            @inline(__always)
            func emitNalu(start: Int, end: Int) {
                let len = end - start
                guard len > 0 else { return }
                if stripParameterSets {
                    let first = base[start]
                    if isHevc {
                        let type = (first >> 1) & 0x3f
                        // VPS(32), SPS(33), PPS(34), AUD(35)
                        if type == 32 || type == 33 || type == 34 || type == 35 { return }
                    } else {
                        let type = first & 0x1f
                        // SPS(7), PPS(8), AUD(9)
                        if type == 7 || type == 8 || type == 9 { return }
                    }
                }
                let be = UInt32(len).bigEndian
                withUnsafeBytes(of: be) { output.append(contentsOf: $0) }
                output.append(base + start, count: len)
            }

            while i + 2 < count {
                guard let hit = memchr(base + i, 0, count - 2 - i) else { break }
                let idx = base.distance(to: hit.assumingMemoryBound(to: UInt8.self))
                if idx + 2 < count && base[idx + 1] == 0 {
                    var startCodeLen = 0
                    if base[idx + 2] == 1 {
                        startCodeLen = 3
                    } else if idx + 3 < count && base[idx + 2] == 0 && base[idx + 3] == 1 {
                        startCodeLen = 4
                    }
                    if startCodeLen > 0 {
                        if naluStart >= 0 && idx > naluStart {
                            emitNalu(start: naluStart, end: idx)
                        }
                        i = idx + startCodeLen
                        naluStart = i
                        continue
                    }
                }
                i = idx + 1
            }

            if naluStart >= 0 && count > naluStart {
                emitNalu(start: naluStart, end: count)
            }
            return output
        }
    }

    public static func makeH264FormatDescription(sps: Data, pps: Data) -> CMVideoFormatDescription? {
        let rawSps = stripStartCode(sps)
        let rawPps = stripStartCode(pps)
        guard !rawSps.isEmpty, !rawPps.isEmpty else { return nil }
        return rawSps.withUnsafeBytes { spsBuf in
            rawPps.withUnsafeBytes { ppsBuf in
                guard let spsPtr = spsBuf.bindMemory(to: UInt8.self).baseAddress,
                      let ppsPtr = ppsBuf.bindMemory(to: UInt8.self).baseAddress else { return nil }
                var pointers: [UnsafePointer<UInt8>] = [spsPtr, ppsPtr]
                var sizes: [Int] = [rawSps.count, rawPps.count]
                var desc: CMVideoFormatDescription?
                let status = CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault,
                    parameterSetCount: 2,
                    parameterSetPointers: &pointers,
                    parameterSetSizes: &sizes,
                    nalUnitHeaderLength: 4,
                    formatDescriptionOut: &desc
                )
                return status == noErr ? desc : nil
            }
        }
    }

    public static func makeHEVCFormatDescription(vps: Data, sps: Data, pps: Data) -> CMVideoFormatDescription? {
        let rawVps = stripStartCode(vps)
        let rawSps = stripStartCode(sps)
        let rawPps = stripStartCode(pps)
        guard !rawVps.isEmpty, !rawSps.isEmpty, !rawPps.isEmpty else { return nil }
        return rawVps.withUnsafeBytes { vpsBuf in
            rawSps.withUnsafeBytes { spsBuf in
                rawPps.withUnsafeBytes { ppsBuf in
                    guard let vpsPtr = vpsBuf.bindMemory(to: UInt8.self).baseAddress,
                          let spsPtr = spsBuf.bindMemory(to: UInt8.self).baseAddress,
                          let ppsPtr = ppsBuf.bindMemory(to: UInt8.self).baseAddress else { return nil }
                    var pointers: [UnsafePointer<UInt8>] = [vpsPtr, spsPtr, ppsPtr]
                    var sizes: [Int] = [rawVps.count, rawSps.count, rawPps.count]
                    var desc: CMVideoFormatDescription?
                    let status = CMVideoFormatDescriptionCreateFromHEVCParameterSets(
                        allocator: kCFAllocatorDefault,
                        parameterSetCount: 3,
                        parameterSetPointers: &pointers,
                        parameterSetSizes: &sizes,
                        nalUnitHeaderLength: 4,
                        extensions: nil,
                        formatDescriptionOut: &desc
                    )
                    return status == noErr ? desc : nil
                }
            }
        }
    }

    /// Wraps a raw MPEG-4 `AudioSpecificConfig` inside an ISO 14496-1 `ES_Descriptor` (`esds` payload)
    /// required by Apple CoreAudio / `AVSampleBufferAudioRenderer` (`AudioCodecInitialize` fails on raw ASC).
    public static func makeESDSMagicCookie(asc: Data) -> Data {
        func appendDescriptorLength(_ length: Int, to out: inout [UInt8]) {
            if length < 0x80 {
                out.append(UInt8(length))
            } else {
                var bytes: [UInt8] = []
                var remaining = length
                bytes.append(UInt8(remaining & 0x7f))
                remaining >>= 7
                while remaining > 0 {
                    bytes.append(UInt8((remaining & 0x7f) | 0x80))
                    remaining >>= 7
                }
                out.append(contentsOf: bytes.reversed())
            }
        }

        // tag 0x05: DecoderSpecificInfo
        var dsi: [UInt8] = [0x05]
        appendDescriptorLength(asc.count, to: &dsi)
        dsi.append(contentsOf: asc)

        // tag 0x04: DecoderConfigDescriptor
        var decCfgBody: [UInt8] = [
            0x40,                   // objectTypeIndication: Audio ISO/IEC 14496-3 (AAC)
            0x15,                   // streamType: AudioStream (5 << 2) | 1
            0x00, 0x00, 0x00,       // bufferSizeDB
            0x00, 0x00, 0x00, 0x00, // maxBitrate: unspecified (VBR)
            0x00, 0x00, 0x00, 0x00, // avgBitrate: unspecified (VBR)
        ]
        decCfgBody.append(contentsOf: dsi)
        var decCfg: [UInt8] = [0x04]
        appendDescriptorLength(decCfgBody.count, to: &decCfg)
        decCfg.append(contentsOf: decCfgBody)

        // tag 0x06: SLConfigDescriptor
        let slCfg: [UInt8] = [0x06, 0x01, 0x02]

        // tag 0x03: ES_Descriptor
        var esBody: [UInt8] = [
            0x00, 0x01, // ES_ID
            0x00,       // flags
        ]
        esBody.append(contentsOf: decCfg)
        esBody.append(contentsOf: slCfg)

        var esds: [UInt8] = [0x03]
        appendDescriptorLength(esBody.count, to: &esds)
        esds.append(contentsOf: esBody)
        return Data(esds)
    }

    public static func makeAACFormatDescription(sampleRate: Int, channels: Int, asc: Data) -> CMAudioFormatDescription? {
        guard sampleRate > 0, (1...8).contains(channels) else { return nil }
        var asbd = AudioStreamBasicDescription(
            mSampleRate: Float64(sampleRate),
            mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: 0,
            mBytesPerPacket: 0,
            mFramesPerPacket: 1024,
            mBytesPerFrame: 0,
            mChannelsPerFrame: UInt32(channels),
            mBitsPerChannel: 0,
            mReserved: 0
        )

        let effectiveAsc = asc.isEmpty ? makeAudioSpecificConfig(sampleRate: sampleRate, channels: channels) : asc
        let cookie = makeESDSMagicCookie(asc: effectiveAsc)

        var layout = AudioChannelLayout()
        let hasLayout: Bool
        switch channels {
        case 1:
            layout.mChannelLayoutTag = kAudioChannelLayoutTag_Mono
            hasLayout = true
        case 2:
            layout.mChannelLayoutTag = kAudioChannelLayoutTag_Stereo
            hasLayout = true
        default:
            hasLayout = false
        }

        var desc: CMAudioFormatDescription?
        let status: OSStatus = cookie.withUnsafeBytes { raw in
            if hasLayout {
                return withUnsafePointer(to: &layout) { layoutPtr in
                    CMAudioFormatDescriptionCreate(
                        allocator: kCFAllocatorDefault,
                        asbd: &asbd,
                        layoutSize: MemoryLayout<AudioChannelLayout>.size,
                        layout: layoutPtr,
                        magicCookieSize: raw.count,
                        magicCookie: raw.baseAddress,
                        extensions: nil,
                        formatDescriptionOut: &desc
                    )
                }
            } else {
                return CMAudioFormatDescriptionCreate(
                    allocator: kCFAllocatorDefault,
                    asbd: &asbd,
                    layoutSize: 0,
                    layout: nil,
                    magicCookieSize: raw.count,
                    magicCookie: raw.baseAddress,
                    extensions: nil,
                    formatDescriptionOut: &desc
                )
            }
        }
        return status == noErr ? desc : nil
    }

    /// Synthesizes a 2-byte MPEG-4 AudioSpecificConfig for AAC-LC from sampleRate & channelCount.
    public static func makeAudioSpecificConfig(sampleRate: Int, channels: Int) -> Data {
        let rates = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350]
        let freqIndex = rates.firstIndex(of: sampleRate) ?? 3
        let audioObjectType = 2 // AAC-LC
        let byte0 = UInt8(((audioObjectType << 3) | ((freqIndex >> 1) & 0x07)) & 0xff)
        let byte1 = UInt8((((freqIndex & 0x01) << 7) | ((channels & 0x0f) << 3)) & 0xff)
        return Data([byte0, byte1])
    }

    public static func isH264Keyframe(_ nalus: [Data]) -> Bool {
        nalus.contains { ($0.first ?? 0) & 0x1f == 5 }
    }

    public static func isHEVCKeyframe(_ nalus: [Data]) -> Bool {
        nalus.contains {
            guard let first = $0.first else { return false }
            let type = (first >> 1) & 0x3f
            return (16...21).contains(type)
        }
    }
}
