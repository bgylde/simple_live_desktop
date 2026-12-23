import Foundation

/// Incremental ISO BMFF (fragmented MP4) demuxer supporting H.264 (`avcC`), HEVC (`hvcC`), and AAC (`esds`).
/// Handles repeated `ftyp`/`moov` init segments and sequences of `moof` + `mdat` media fragments.
public final class FragmentedMp4Demuxer: StreamDemuxer {
    private struct TrackState {
        let id: UInt32
        let isVideo: Bool
        var isHevc: Bool = false
        var timescale: UInt32 = 1000
        var defaultDuration: UInt32 = 0
        var defaultSize: UInt32 = 0
        var defaultFlags: UInt32 = 0
        var configId: Int64 = 0
    }

    private let lock = NSLock()
    private var cancelled = false
    private var buffer = Data()
    private var tracks: [UInt32: TrackState] = [:]
    private var nextVideoConfigId: Int64 = 0
    private var nextAudioConfigId: Int64 = 0
    private var timeline: Int64 = -1
    private var pendingMoof: Data?
    private var pendingMoofStartOffset: UInt64 = 0
    private var emittedHeader = false
    private var lastError: String?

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
        var consumed = 0

        while buffer.count - consumed >= 8 {
            let start = buffer.startIndex + consumed
            guard let size32 = readUInt32(buffer, at: start) else { break }
            let boxType = readFourCC(buffer, at: start + 4)
            var boxSize = Int(size32)
            var headerSize = 8
            if boxSize == 1 {
                guard buffer.count - consumed >= 16, let size64 = readUInt64(buffer, at: start + 8) else { break }
                guard size64 <= 64 * 1024 * 1024 else {
                    lastError = "fmp4_box_too_large"
                    throw DemuxError.malformed("fmp4_box_too_large")
                }
                boxSize = Int(size64)
                headerSize = 16
            } else if boxSize == 0 {
                break
            }
            guard boxSize >= headerSize else {
                lastError = "fmp4_invalid_box_size"
                throw DemuxError.malformed("fmp4_invalid_box_size")
            }
            if buffer.count - consumed < boxSize {
                break
            }
            let boxPayload = buffer[(start + headerSize)..<(start + boxSize)]
            switch boxType {
            case "moov":
                parseMoov(Data(boxPayload), into: &events)
            case "moof":
                pendingMoof = Data(boxPayload)
                pendingMoofStartOffset = 0
            case "mdat":
                if let moof = pendingMoof {
                    pendingMoof = nil
                    parseFragment(moof: moof, mdat: Data(boxPayload), moofHeaderBytes: 8, into: &events)
                }
            default:
                break
            }
            consumed += boxSize
        }

        if consumed > 0 {
            buffer.removeFirst(consumed)
        }
        return events
    }

    public func finish() throws -> [DemuxEvent] {
        buffer.removeAll()
        pendingMoof = nil
        return []
    }

    private func parseMoov(_ payload: Data, into events: inout [DemuxEvent]) {
        timeline += 1
        var newTracks: [UInt32: TrackState] = [:]
        var trexDefaults: [UInt32: (UInt32, UInt32, UInt32)] = [:]

        for box in childBoxes(payload) {
            if box.type == "mvex" {
                for sub in childBoxes(box.data) where sub.type == "trex" && sub.data.count >= 24 {
                    let tid = readUInt32(sub.data, at: sub.data.startIndex + 4) ?? 0
                    let dur = readUInt32(sub.data, at: sub.data.startIndex + 12) ?? 0
                    let size = readUInt32(sub.data, at: sub.data.startIndex + 16) ?? 0
                    let flags = readUInt32(sub.data, at: sub.data.startIndex + 20) ?? 0
                    trexDefaults[tid] = (dur, size, flags)
                }
            } else if box.type == "trak" {
                if let track = parseTrak(box.data, into: &events) {
                    newTracks[track.id] = track
                }
            }
        }

        for (id, defs) in trexDefaults {
            if var t = newTracks[id] {
                t.defaultDuration = defs.0
                t.defaultSize = defs.1
                t.defaultFlags = defs.2
                newTracks[id] = t
            }
        }
        tracks = newTracks
        if !emittedHeader && !tracks.isEmpty {
            emittedHeader = true
            let hasVideo = tracks.values.contains { $0.isVideo }
            let hasAudio = tracks.values.contains { !$0.isVideo }
            events.append(.header(audio: hasAudio, video: hasVideo))
        }
    }

    private func parseTrak(_ data: Data, into events: inout [DemuxEvent]) -> TrackState? {
        var trackId: UInt32 = 0
        var timescale: UInt32 = 1000
        var handlerType = ""
        var stsdData: Data?

        for box in childBoxes(data) {
            if box.type == "tkhd" {
                let d = box.data
                guard d.count >= 24 else { continue }
                let version = d[d.startIndex]
                trackId = readUInt32(d, at: d.startIndex + (version == 1 ? 20 : 12)) ?? 0
            } else if box.type == "mdia" {
                for mbox in childBoxes(box.data) {
                    if mbox.type == "mdhd" {
                        let d = mbox.data
                        guard d.count >= 20 else { continue }
                        let version = d[d.startIndex]
                        timescale = readUInt32(d, at: d.startIndex + (version == 1 ? 20 : 12)) ?? 1000
                    } else if mbox.type == "hdlr" {
                        let d = mbox.data
                        guard d.count >= 12 else { continue }
                        handlerType = readFourCC(d, at: d.startIndex + 8)
                    } else if mbox.type == "minf" {
                        for minfBox in childBoxes(mbox.data) where minfBox.type == "stbl" {
                            for stblBox in childBoxes(minfBox.data) where stblBox.type == "stsd" {
                                stsdData = stblBox.data
                            }
                        }
                    }
                }
            }
        }

        guard trackId > 0, let stsd = stsdData, stsd.count >= 8 else { return nil }
        let entriesData = Data(stsd.dropFirst(8))

        if handlerType == "vide" {
            var track = TrackState(id: trackId, isVideo: true, timescale: max(1, timescale))
            for entry in childBoxes(entriesData) {
                guard entry.data.count >= 78 else { continue }
                let width = Int32(readUInt16(entry.data, at: entry.data.startIndex + 24) ?? 0)
                let height = Int32(readUInt16(entry.data, at: entry.data.startIndex + 26) ?? 0)
                let codecBoxes = childBoxes(Data(entry.data.dropFirst(78)))
                for cbox in codecBoxes {
                    if cbox.type == "avcC", let (sps, pps) = parseAvcC(cbox.data) {
                        nextVideoConfigId += 1
                        track.isHevc = false
                        track.configId = nextVideoConfigId
                        events.append(.avcConfig(id: track.configId, width: width, height: height, sps: sps, pps: pps))
                        return track
                    } else if cbox.type == "hvcC", let (vps, sps, pps) = parseHvcC(cbox.data) {
                        nextVideoConfigId += 1
                        track.isHevc = true
                        track.configId = nextVideoConfigId
                        events.append(.hevcConfig(id: track.configId, width: width, height: height, bitDepth: 8, vps: vps, sps: sps, pps: pps))
                        return track
                    }
                }
            }
        } else if handlerType == "soun" {
            var track = TrackState(id: trackId, isVideo: false, timescale: max(1, timescale))
            for entry in childBoxes(entriesData) {
                guard entry.data.count >= 28 else { continue }
                let channels = Int32(readUInt16(entry.data, at: entry.data.startIndex + 16) ?? 2)
                let sampleRate = Int32((readUInt32(entry.data, at: entry.data.startIndex + 24) ?? 48000 << 16) >> 16)
                for cbox in childBoxes(Data(entry.data.dropFirst(28))) where cbox.type == "esds" {
                    let asc = parseEsdsAsc(cbox.data) ?? AnnexBConverter.makeAudioSpecificConfig(sampleRate: Int(sampleRate), channels: Int(channels))
                    nextAudioConfigId += 1
                    track.configId = nextAudioConfigId
                    events.append(.aacConfig(id: track.configId, sampleRate: sampleRate, channels: channels, asc: asc))
                    return track
                }
                let asc = AnnexBConverter.makeAudioSpecificConfig(sampleRate: Int(sampleRate), channels: Int(channels))
                nextAudioConfigId += 1
                track.configId = nextAudioConfigId
                events.append(.aacConfig(id: track.configId, sampleRate: sampleRate, channels: channels, asc: asc))
                return track
            }
        }
        return nil
    }

    private func parseFragment(moof: Data, mdat: Data, moofHeaderBytes: Int, into events: inout [DemuxEvent]) {
        let moofTotalBytes = moofHeaderBytes + moof.count
        var mdatCursor = 0

        for box in childBoxes(moof) where box.type == "traf" {
            var trackId: UInt32 = 0
            var defaultDur: UInt32?
            var defaultSize: UInt32?
            var defaultFlags: UInt32?
            var baseDecodeTime: UInt64 = 0
            var trunList: [Data] = []

            for sub in childBoxes(box.data) {
                switch sub.type {
                case "tfhd":
                    let d = sub.data
                    guard d.count >= 8 else { continue }
                    let flags = (readUInt32(d, at: d.startIndex) ?? 0) & 0x00ff_ffff
                    trackId = readUInt32(d, at: d.startIndex + 4) ?? 0
                    var pos = d.startIndex + 8
                    if (flags & 0x01) != 0 { pos += 8 } // base_data_offset
                    if (flags & 0x02) != 0 { pos += 4 } // sample_description_index
                    if (flags & 0x08) != 0, pos + 4 <= d.endIndex { defaultDur = readUInt32(d, at: pos); pos += 4 }
                    if (flags & 0x10) != 0, pos + 4 <= d.endIndex { defaultSize = readUInt32(d, at: pos); pos += 4 }
                    if (flags & 0x20) != 0, pos + 4 <= d.endIndex { defaultFlags = readUInt32(d, at: pos); pos += 4 }
                case "tfdt":
                    let d = sub.data
                    guard d.count >= 8 else { continue }
                    let version = d[d.startIndex]
                    if version == 1 && d.count >= 12 {
                        baseDecodeTime = readUInt64(d, at: d.startIndex + 4) ?? 0
                    } else {
                        baseDecodeTime = UInt64(readUInt32(d, at: d.startIndex + 4) ?? 0)
                    }
                case "trun":
                    trunList.append(sub.data)
                default:
                    break
                }
            }

            guard let track = tracks[trackId], track.configId > 0 else { continue }
            var dtsTicks = baseDecodeTime
            let scale = Double(track.timescale)

            for trun in trunList {
                guard trun.count >= 8 else { continue }
                let version = trun[trun.startIndex]
                let flags = (readUInt32(trun, at: trun.startIndex) ?? 0) & 0x00ff_ffff
                let sampleCount = Int(readUInt32(trun, at: trun.startIndex + 4) ?? 0)
                var pos = trun.startIndex + 8
                if (flags & 0x0001) != 0, pos + 4 <= trun.endIndex {
                    let dataOffset = Int(Int32(bitPattern: readUInt32(trun, at: pos) ?? 0))
                    let rel = dataOffset - moofTotalBytes - 8
                    if rel >= 0 && rel <= mdat.count {
                        mdatCursor = rel
                    }
                    pos += 4
                }
                var firstFlags: UInt32?
                if (flags & 0x0004) != 0, pos + 4 <= trun.endIndex {
                    firstFlags = readUInt32(trun, at: pos)
                    pos += 4
                }

                for i in 0..<sampleCount {
                    let dur: UInt32
                    if (flags & 0x0100) != 0, pos + 4 <= trun.endIndex {
                        dur = readUInt32(trun, at: pos) ?? 0
                        pos += 4
                    } else {
                        dur = defaultDur ?? track.defaultDuration
                    }

                    let size: Int
                    if (flags & 0x0200) != 0, pos + 4 <= trun.endIndex {
                        size = Int(readUInt32(trun, at: pos) ?? 0)
                        pos += 4
                    } else {
                        size = Int(defaultSize ?? track.defaultSize)
                    }

                    let sampleFlags: UInt32
                    if (flags & 0x0400) != 0, pos + 4 <= trun.endIndex {
                        sampleFlags = readUInt32(trun, at: pos) ?? 0
                        pos += 4
                    } else if i == 0, let ff = firstFlags {
                        sampleFlags = ff
                    } else {
                        sampleFlags = defaultFlags ?? track.defaultFlags
                    }

                    var cto: Int64 = 0
                    if (flags & 0x0800) != 0, pos + 4 <= trun.endIndex {
                        let raw = readUInt32(trun, at: pos) ?? 0
                        cto = version == 0 ? Int64(raw) : Int64(Int32(bitPattern: raw))
                        pos += 4
                    }

                    guard size >= 0, mdatCursor + size <= mdat.count else { break }
                    let sampleData = mdat.subdata(in: mdatCursor..<(mdatCursor + size))
                    mdatCursor += size

                    let dtsUs = Int64((Double(dtsTicks) / scale) * 1_000_000.0)
                    let ptsUs = Int64((Double(Int64(dtsTicks) + cto) / scale) * 1_000_000.0)
                    let isNonSync = ((sampleFlags >> 16) & 0x01) != 0
                    let keyframe = !track.isVideo || !isNonSync
                    events.append(.sample(
                        video: track.isVideo,
                        configId: track.configId,
                        timeline: max(0, timeline),
                        dtsUs: dtsUs,
                        ptsUs: ptsUs,
                        keyframe: keyframe,
                        data: sampleData,
                        isAnnexB: false
                    ))
                    dtsTicks &+= UInt64(dur)
                }
            }
        }
    }

    private func parseAvcC(_ data: Data) -> (sps: Data, pps: Data)? {
        let b = [UInt8](data)
        guard b.count >= 7 else { return nil }
        let spsCount = Int(b[5] & 0x1f)
        var pos = 6
        guard spsCount > 0, pos + 2 <= b.count else { return nil }
        let spsLen = (Int(b[pos]) << 8) | Int(b[pos + 1])
        pos += 2
        guard pos + spsLen <= b.count else { return nil }
        let sps = Data(b[pos..<(pos + spsLen)])
        pos += spsLen
        for _ in 1..<spsCount {
            guard pos + 2 <= b.count else { return nil }
            let l = (Int(b[pos]) << 8) | Int(b[pos + 1])
            pos += 2 + l
        }
        guard pos + 1 <= b.count else { return nil }
        let ppsCount = Int(b[pos])
        pos += 1
        guard ppsCount > 0, pos + 2 <= b.count else { return nil }
        let ppsLen = (Int(b[pos]) << 8) | Int(b[pos + 1])
        pos += 2
        guard pos + ppsLen <= b.count else { return nil }
        let pps = Data(b[pos..<(pos + ppsLen)])
        return (sps, pps)
    }

    private func parseHvcC(_ data: Data) -> (vps: Data, sps: Data, pps: Data)? {
        let b = [UInt8](data)
        guard b.count >= 23 else { return nil }
        let numArrays = Int(b[22])
        var pos = 23
        var vps: Data?
        var sps: Data?
        var pps: Data?
        for _ in 0..<numArrays {
            guard pos + 3 <= b.count else { break }
            let naluType = b[pos] & 0x3f
            let numNalus = (Int(b[pos + 1]) << 8) | Int(b[pos + 2])
            pos += 3
            for _ in 0..<numNalus {
                guard pos + 2 <= b.count else { return nil }
                let len = (Int(b[pos]) << 8) | Int(b[pos + 1])
                pos += 2
                guard pos + len <= b.count else { return nil }
                let nalu = Data(b[pos..<(pos + len)])
                pos += len
                if naluType == 32 && vps == nil { vps = nalu }
                if naluType == 33 && sps == nil { sps = nalu }
                if naluType == 34 && pps == nil { pps = nalu }
            }
        }
        guard let v = vps, let s = sps, let p = pps else { return nil }
        return (v, s, p)
    }

    private func parseEsdsAsc(_ data: Data) -> Data? {
        let b = [UInt8](data)
        guard b.count > 4 else { return nil }
        var i = 4
        while i + 2 < b.count {
            if b[i] == 0x05 {
                var idx = i + 1
                var len = 0
                var count = 0
                while idx < b.count && count < 4 {
                    let byte = b[idx]
                    idx += 1
                    count += 1
                    len = (len << 7) | Int(byte & 0x7f)
                    if (byte & 0x80) == 0 { break }
                }
                if len >= 2 && idx + len <= b.count {
                    return Data(b[idx..<(idx + len)])
                }
            }
            i += 1
        }
        return nil
    }

    private struct Box {
        let type: String
        let data: Data
    }

    private func childBoxes(_ data: Data) -> [Box] {
        var result: [Box] = []
        var offset = data.startIndex
        while offset + 8 <= data.endIndex {
            guard let size32 = readUInt32(data, at: offset) else { break }
            let type = readFourCC(data, at: offset + 4)
            var size = Int(size32)
            var header = 8
            if size == 1 {
                guard offset + 16 <= data.endIndex, let s64 = readUInt64(data, at: offset + 8) else { break }
                size = Int(min(s64, UInt64(data.endIndex - offset)))
                header = 16
            } else if size == 0 {
                size = data.endIndex - offset
            }
            guard size >= header, offset + size <= data.endIndex else { break }
            result.append(Box(type: type, data: Data(data[(offset + header)..<(offset + size)])))
            offset += size
        }
        return result
    }

    private func readFourCC(_ data: Data, at index: Int) -> String {
        let slice = data[index..<(index + 4)]
        return String(bytes: slice, encoding: .ascii) ?? "????"
    }

    private func readUInt16(_ data: Data, at index: Int) -> UInt16? {
        guard index + 2 <= data.endIndex else { return nil }
        return (UInt16(data[index]) << 8) | UInt16(data[index + 1])
    }

    private func readUInt32(_ data: Data, at index: Int) -> UInt32? {
        guard index + 4 <= data.endIndex else { return nil }
        return (UInt32(data[index]) << 24) |
               (UInt32(data[index + 1]) << 16) |
               (UInt32(data[index + 2]) << 8) |
               UInt32(data[index + 3])
    }

    private func readUInt64(_ data: Data, at index: Int) -> UInt64? {
        guard let hi = readUInt32(data, at: index), let lo = readUInt32(data, at: index + 4) else { return nil }
        return (UInt64(hi) << 32) | UInt64(lo)
    }
}
