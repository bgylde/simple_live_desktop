import Foundation

/// Incremental 188-byte MPEG-TS demuxer supporting H.264 (0x1B), HEVC (0x24), and AAC-ADTS (0x0F).
/// Handles sync recovery, PAT/PMT discovery, multi-packet PES assembly, and 33-bit 90kHz PTS/DTS unwrap.
public final class MpegTsDemuxer: StreamDemuxer {
    private static let packetSize = 188
    private static let syncByte: UInt8 = 0x47
    private static let ptsMod: Int64 = 1 << 33
    private static let adtsRates = [96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000, 7350]
    private static let maxPendingPes = 4 * 1024 * 1024

    private let lock = NSLock()
    private var cancelled = false
    private var buffer = Data()
    private var emittedHeader = false
    private var lastError: String?

    private var pmtPid: UInt16?
    private var videoPid: UInt16?
    private var videoIsHevc = false
    private var audioPid: UInt16?

    private var videoPes = Data()
    private var videoPesStart = false
    private var audioPes = Data()
    private var audioPesStart = false

    private var videoConfigId: Int64 = 0
    private var audioConfigId: Int64 = 0
    private var lastSps = Data()
    private var lastPps = Data()
    private var lastVps = Data()
    private var lastAudioRate = 0
    private var lastAudioChannels = 0

    private var basePts: Int64?
    private var lastPts90k: Int64 = 0
    private var ptsWrapOffset: Int64 = 0

    public init() {}

    public func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
    }

    public func failureDetail() -> String? {
        lastError
    }

    public func push(_ data: Data) throws -> [DemuxEvent] {
        guard !data.isEmpty else { return [] }
        lock.lock()
        let stop = cancelled
        lock.unlock()
        if stop { throw DemuxError.cancelled }

        buffer.append(data)
        var events: [DemuxEvent] = []
        var offset = 0

        while buffer.count - offset >= Self.packetSize {
            let syncIndex = buffer.index(buffer.startIndex, offsetBy: offset)
            if buffer[syncIndex] != Self.syncByte {
                offset += 1
                continue
            }
            if buffer.count - offset >= Self.packetSize * 2 {
                let nextSync = buffer.index(syncIndex, offsetBy: Self.packetSize)
                if buffer[nextSync] != Self.syncByte {
                    offset += 1
                    continue
                }
            }
            let packet = buffer[syncIndex..<buffer.index(syncIndex, offsetBy: Self.packetSize)]
            offset += Self.packetSize
            parsePacket(packet, into: &events)
        }

        if offset > 0 {
            buffer.removeFirst(offset)
        }
        return events
    }

    public func finish() throws -> [DemuxEvent] {
        var events: [DemuxEvent] = []
        flushPes(isVideo: true, into: &events)
        flushPes(isVideo: false, into: &events)
        buffer.removeAll()
        return events
    }

    private func parsePacket(_ packet: Data.SubSequence, into events: inout [DemuxEvent]) {
        let base = packet.startIndex
        let b1 = packet[base + 1]
        let b2 = packet[base + 2]
        let b3 = packet[base + 3]

        let pusi = (b1 & 0x40) != 0
        let pid = (UInt16(b1 & 0x1f) << 8) | UInt16(b2)
        let afc = (b3 >> 4) & 0x03
        if afc == 0 || afc == 2 { return } // no payload

        var payloadOffset = 4
        if afc == 3 {
            let adaptLen = Int(packet[base + 4])
            payloadOffset = 5 + adaptLen
        }
        guard payloadOffset < Self.packetSize else { return }
        let payload = packet[(base + payloadOffset)..<(base + Self.packetSize)]

        if pid == 0 {
            parsePAT(payload, pusi: pusi)
        } else if let pmt = pmtPid, pid == pmt {
            parsePMT(payload, pusi: pusi, into: &events)
        } else if let vPid = videoPid, pid == vPid {
            if pusi {
                flushPes(isVideo: true, into: &events)
                videoPesStart = true
            }
            if videoPesStart {
                if videoPes.count + payload.count <= Self.maxPendingPes {
                    videoPes.append(payload)
                } else {
                    videoPes.removeAll(keepingCapacity: true)
                    videoPesStart = false
                    lastError = "ts_video_pes_limit"
                }
            }
        } else if let aPid = audioPid, pid == aPid {
            if pusi {
                flushPes(isVideo: false, into: &events)
                audioPesStart = true
            }
            if audioPesStart {
                if audioPes.count + payload.count <= Self.maxPendingPes {
                    audioPes.append(payload)
                } else {
                    audioPes.removeAll(keepingCapacity: true)
                    audioPesStart = false
                    lastError = "ts_audio_pes_limit"
                }
            }
        }
    }

    private func parsePAT(_ payload: Data.SubSequence, pusi: Bool) {
        guard pusi, !payload.isEmpty else { return }
        let start = payload.startIndex
        let pointer = Int(payload[start])
        let sec = start + 1 + pointer
        guard sec + 12 <= payload.endIndex, payload[sec] == 0x00 else { return }
        let sectionLen = Int((UInt16(payload[sec + 1] & 0x0f) << 8) | UInt16(payload[sec + 2]))
        let end = min(sec + 3 + sectionLen - 4, payload.endIndex)
        var pos = sec + 8
        while pos + 4 <= end {
            let programNum = (UInt16(payload[pos]) << 8) | UInt16(payload[pos + 1])
            let pid = (UInt16(payload[pos + 2] & 0x1f) << 8) | UInt16(payload[pos + 3])
            if programNum != 0 {
                pmtPid = pid
                break
            }
            pos += 4
        }
    }

    private func parsePMT(_ payload: Data.SubSequence, pusi: Bool, into events: inout [DemuxEvent]) {
        guard pusi, !payload.isEmpty else { return }
        let start = payload.startIndex
        let pointer = Int(payload[start])
        let sec = start + 1 + pointer
        guard sec + 12 <= payload.endIndex, payload[sec] == 0x02 else { return }
        let sectionLen = Int((UInt16(payload[sec + 1] & 0x0f) << 8) | UInt16(payload[sec + 2]))
        let end = min(sec + 3 + sectionLen - 4, payload.endIndex)
        let progInfoLen = Int((UInt16(payload[sec + 10] & 0x0f) << 8) | UInt16(payload[sec + 11]))
        var pos = sec + 12 + progInfoLen

        var foundVideo: (UInt16, Bool)?
        var foundAudio: UInt16?

        while pos + 5 <= end {
            let streamType = payload[pos]
            let elemPid = (UInt16(payload[pos + 1] & 0x1f) << 8) | UInt16(payload[pos + 2])
            let esInfoLen = Int((UInt16(payload[pos + 3] & 0x0f) << 8) | UInt16(payload[pos + 4]))
            switch streamType {
            case 0x1b: // H.264
                if foundVideo == nil { foundVideo = (elemPid, false) }
            case 0x24: // H.265 / HEVC
                if foundVideo == nil { foundVideo = (elemPid, true) }
            case 0x0f: // AAC ADTS
                if foundAudio == nil { foundAudio = elemPid }
            default:
                break
            }
            pos += 5 + esInfoLen
        }

        if let (vPid, hevc) = foundVideo {
            videoPid = vPid
            videoIsHevc = hevc
        }
        if let aPid = foundAudio {
            audioPid = aPid
        }
        if !emittedHeader && (videoPid != nil || audioPid != nil) {
            emittedHeader = true
            events.append(.header(audio: audioPid != nil, video: videoPid != nil))
        }
    }

    private func flushPes(isVideo: Bool, into events: inout [DemuxEvent]) {
        let data = isVideo ? videoPes : audioPes
        if isVideo {
            videoPes.removeAll(keepingCapacity: true)
            videoPesStart = false
        } else {
            audioPes.removeAll(keepingCapacity: true)
            audioPesStart = false
        }
        guard data.count >= 9 else { return }
        let bytes = [UInt8](data)
        guard bytes[0] == 0 && bytes[1] == 0 && bytes[2] == 1 else { return }
        let flags = bytes[7]
        let headerLen = Int(bytes[8])
        let payloadStart = 9 + headerLen
        guard payloadStart < bytes.count else { return }

        var pts90k: Int64?
        var dts90k: Int64?
        if (flags & 0x80) != 0 && bytes.count >= 14 {
            pts90k = readTimestamp(bytes, offset: 9)
        }
        if (flags & 0x40) != 0 && bytes.count >= 19 {
            dts90k = readTimestamp(bytes, offset: 14)
        }

        guard let rawPts = pts90k else { return }
        let unwrappedPts = unwrapPts(rawPts)
        let unwrappedDts: Int64
        if let rawDts = dts90k {
            var diff = rawDts - rawPts
            if diff > Self.ptsMod / 2 {
                diff -= Self.ptsMod
            } else if diff < -(Self.ptsMod / 2) {
                diff += Self.ptsMod
            }
            unwrappedDts = unwrappedPts + diff
        } else {
            unwrappedDts = unwrappedPts
        }
        let base = basePts ?? unwrappedPts
        if basePts == nil { basePts = base }

        let ptsUs = ((unwrappedPts - base) * 1000) / 90
        let dtsUs = ((unwrappedDts - base) * 1000) / 90
        let payload = Data(bytes[payloadStart...])

        if isVideo {
            handleVideoPayload(payload, dtsUs: dtsUs, ptsUs: ptsUs, into: &events)
        } else {
            handleAudioPayload(payload, ptsUs: ptsUs, into: &events)
        }
    }

    private func handleVideoPayload(_ payload: Data, dtsUs: Int64, ptsUs: Int64, into events: inout [DemuxEvent]) {
        let nalus = AnnexBConverter.splitNALUs(payload)
        guard !nalus.isEmpty else { return }

        var updatedConfig = false
        for nalu in nalus {
            guard let first = nalu.first else { continue }
            if videoIsHevc {
                let type = (first >> 1) & 0x3f
                if type == 32 && nalu != lastVps { lastVps = nalu; updatedConfig = true }
                if type == 33 && nalu != lastSps { lastSps = nalu; updatedConfig = true }
                if type == 34 && nalu != lastPps { lastPps = nalu; updatedConfig = true }
            } else {
                let type = first & 0x1f
                if type == 7 && nalu != lastSps { lastSps = nalu; updatedConfig = true }
                if type == 8 && nalu != lastPps { lastPps = nalu; updatedConfig = true }
            }
        }

        if updatedConfig {
            if videoIsHevc && !lastVps.isEmpty && !lastSps.isEmpty && !lastPps.isEmpty {
                videoConfigId += 1
                events.append(.hevcConfig(
                    id: videoConfigId,
                    width: 0,
                    height: 0,
                    bitDepth: 8,
                    vps: lastVps,
                    sps: lastSps,
                    pps: lastPps
                ))
            } else if !videoIsHevc && !lastSps.isEmpty && !lastPps.isEmpty {
                videoConfigId += 1
                events.append(.avcConfig(
                    id: videoConfigId,
                    width: 0,
                    height: 0,
                    sps: lastSps,
                    pps: lastPps
                ))
            }
        }

        guard videoConfigId > 0 else { return }
        let keyframe = videoIsHevc ? AnnexBConverter.isHEVCKeyframe(nalus) : AnnexBConverter.isH264Keyframe(nalus)
        events.append(.sample(
            video: true,
            configId: videoConfigId,
            timeline: 0,
            dtsUs: dtsUs,
            ptsUs: ptsUs,
            keyframe: keyframe,
            data: payload,
            isAnnexB: true
        ))
    }

    private func handleAudioPayload(_ payload: Data, ptsUs: Int64, into events: inout [DemuxEvent]) {
        let bytes = [UInt8](payload)
        var offset = 0
        var frameIndex = 0
        while offset + 7 <= bytes.count {
            guard bytes[offset] == 0xff && (bytes[offset + 1] & 0xf0) == 0xf0 else {
                offset += 1
                continue
            }
            let protectionAbsent = (bytes[offset + 1] & 0x01) != 0
            let freqIndex = Int((bytes[offset + 2] >> 2) & 0x0f)
            let channels = Int(((bytes[offset + 2] & 0x01) << 2) | ((bytes[offset + 3] >> 6) & 0x03))
            let frameLen = (Int(bytes[offset + 3] & 0x03) << 11) | (Int(bytes[offset + 4]) << 3) | Int((bytes[offset + 5] >> 5) & 0x07)
            let headerLen = protectionAbsent ? 7 : 9
            guard frameLen > headerLen, offset + frameLen <= bytes.count, freqIndex < Self.adtsRates.count, channels > 0 else {
                break
            }
            let sampleRate = Self.adtsRates[freqIndex]
            if sampleRate != lastAudioRate || channels != lastAudioChannels {
                lastAudioRate = sampleRate
                lastAudioChannels = channels
                audioConfigId += 1
                let asc = AnnexBConverter.makeAudioSpecificConfig(sampleRate: sampleRate, channels: channels)
                events.append(.aacConfig(id: audioConfigId, sampleRate: Int32(sampleRate), channels: Int32(channels), asc: asc))
            }
            let framePtsUs = ptsUs + (Int64(frameIndex) * 1024 * 1_000_000) / Int64(sampleRate)
            let rawAac = Data(bytes[(offset + headerLen)..<(offset + frameLen)])
            events.append(.sample(
                video: false,
                configId: audioConfigId,
                timeline: 0,
                dtsUs: framePtsUs,
                ptsUs: framePtsUs,
                keyframe: true,
                data: rawAac,
                isAnnexB: false
            ))
            offset += frameLen
            frameIndex += 1
        }
    }

    private func readTimestamp(_ bytes: [UInt8], offset: Int) -> Int64 {
        let b0 = Int64((bytes[offset] >> 1) & 0x07)
        let b1 = Int64(bytes[offset + 1])
        let b2 = Int64((bytes[offset + 2] >> 1) & 0x7f)
        let b3 = Int64(bytes[offset + 3])
        let b4 = Int64((bytes[offset + 4] >> 1) & 0x7f)
        return (b0 << 30) | (b1 << 22) | (b2 << 15) | (b3 << 7) | b4
    }

    private func unwrapPts(_ raw: Int64) -> Int64 {
        if basePts == nil {
            lastPts90k = raw
            return raw
        }
        let delta = raw - lastPts90k
        if delta < -(Self.ptsMod / 2) {
            ptsWrapOffset += Self.ptsMod
        } else if delta > Self.ptsMod / 2 {
            ptsWrapOffset -= Self.ptsMod
        }
        lastPts90k = raw
        return raw + ptsWrapOffset
    }
}
