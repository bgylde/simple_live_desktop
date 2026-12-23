import XCTest
@testable import SimpleLive

final class DemuxerTests: XCTestCase {
    func testAnnexBConversionAndParameterSets() {
        let sps = Data([0x00, 0x00, 0x00, 0x01, 0x67, 0x42, 0xc0, 0x1e, 0xd9])
        let pps = Data([0x00, 0x00, 0x00, 0x01, 0x68, 0xce, 0x3c, 0x80])
        XCTAssertEqual(AnnexBConverter.stripStartCode(sps), Data([0x67, 0x42, 0xc0, 0x1e, 0xd9]))

        let idr = Data([0x00, 0x00, 0x01, 0x65, 0x88, 0x84, 0x00, 0x33])
        var combined = Data()
        combined.append(sps)
        combined.append(pps)
        combined.append(idr)

        let avcc = AnnexBConverter.toLengthPrefixed(combined, isHevc: false, stripParameterSets: true)
        XCTAssertEqual(avcc.count, 4 + 5)
        XCTAssertEqual([UInt8](avcc), [0, 0, 0, 5, 0x65, 0x88, 0x84, 0x00, 0x33])

        let asc = AnnexBConverter.makeAudioSpecificConfig(sampleRate: 48000, channels: 2)
        XCTAssertEqual(asc.count, 2)
        XCTAssertEqual([UInt8](asc), [0x11, 0x90])
    }

    func testAacFormatDescriptionCreatesValidEsdsMagicCookie() {
        let asc = AnnexBConverter.makeAudioSpecificConfig(sampleRate: 48000, channels: 2)
        let esds = AnnexBConverter.makeESDSMagicCookie(asc: asc)
        let bytes = [UInt8](esds)
        // ES_Descriptor tag(0x03), DecoderConfigDescriptor tag(0x04), DecoderSpecificInfo tag(0x05), SLConfigDescriptor tag(0x06)
        XCTAssertEqual(bytes.first, 0x03)
        XCTAssertTrue(bytes.contains(0x04))
        XCTAssertTrue(bytes.contains(0x05))
        XCTAssertTrue(bytes.contains(0x06))
        XCTAssertEqual(Array(bytes.suffix(3)), [0x06, 0x01, 0x02])
        // Contains the exact ASC bytes right after tag 0x05 + length(0x02)
        XCTAssertTrue(bytes.contains(0x40)) // MPEG-4 Audio objectTypeIndication
        XCTAssertTrue(bytes.contains(0x15)) // AudioStream streamType

        let descStereo = AnnexBConverter.makeAACFormatDescription(sampleRate: 48000, channels: 2, asc: asc)
        XCTAssertNotNil(descStereo)
        let descMono = AnnexBConverter.makeAACFormatDescription(sampleRate: 44100, channels: 1, asc: Data())
        XCTAssertNotNil(descMono)
    }

    func testMpegTsDemuxerParsesPatPmtAndAacAdts() throws {
        let demuxer = MpegTsDemuxer()

        // Build PAT packet (PID 0 -> PMT PID 0x0100)
        var patPayload = Data([0x00]) // pointer field
        patPayload.append(contentsOf: [
            0x00, 0xb0, 0x0d, // table_id=0, section_length=13
            0x00, 0x01, 0xc1, 0x00, 0x00, // ts_id=1
            0x00, 0x01, 0xe1, 0x00, // program 1 -> PID 0x0100
            0x00, 0x00, 0x00, 0x00, // CRC placeholder
        ])
        let pat = makeTsPacket(pid: 0x0000, pusi: true, payload: patPayload)

        // Build PMT packet (PID 0x0100 -> H.264 0x0101, AAC 0x0102)
        var pmtPayload = Data([0x00]) // pointer field
        pmtPayload.append(contentsOf: [
            0x02, 0xb0, 0x17, // table_id=2, section_length=23
            0x00, 0x01, 0xc1, 0x00, 0x00,
            0xe1, 0x01, 0xf0, 0x00, // PCR PID=0x0101, prog_info_len=0
            0x1b, 0xe1, 0x01, 0xf0, 0x00, // H.264 on 0x0101
            0x0f, 0xe1, 0x02, 0xf0, 0x00, // AAC ADTS on 0x0102
            0x00, 0x00, 0x00, 0x00, // CRC placeholder
        ])
        let pmt = makeTsPacket(pid: 0x0100, pusi: true, payload: pmtPayload)

        // Build AAC ADTS frame (48kHz, stereo, 7-byte header + 4-byte payload = 11 bytes)
        let adtsFrame = Data([0xff, 0xf1, 0x4c, 0x80, 0x01, 0x7f, 0xfc, 0xde, 0x04, 0x00, 0x4c])
        var pes = Data([
            0x00, 0x00, 0x01, 0xc0, // audio PES start code
            0x00, 0x00, 0x80, 0x80, 0x05, // PTS only
            0x21, 0x00, 0x01, 0x00, 0x01, // PTS = 0
        ])
        pes.append(adtsFrame)
        let audioTs = makeTsPacket(pid: 0x0102, pusi: true, payload: pes)

        var stream = Data()
        stream.append(pat)
        stream.append(pmt)
        stream.append(audioTs)

        var events = try demuxer.push(stream)
        events.append(contentsOf: try demuxer.finish())

        let sawHeader = events.contains {
            if case .header(let audio, let video) = $0 { return audio && video }
            return false
        }
        let sawAacConfig = events.contains {
            if case .aacConfig(_, let rate, let ch, _) = $0 { return rate == 48000 && ch == 2 }
            return false
        }
        let sawAudioSample = events.contains {
            if case .sample(let isVideo, _, _, _, _, _, let data, _) = $0 { return !isVideo && data.count == 4 }
            return false
        }
        XCTAssertTrue(sawHeader)
        XCTAssertTrue(sawAacConfig)
        XCTAssertTrue(sawAudioSample)
    }

    func testFragmentedMp4DemuxerParsesMoovAndFragment() throws {
        let demuxer = FragmentedMp4Demuxer()

        // Minimal ftyp + moov (audio track id=1, timescale=48000) + moof + mdat
        let ftyp = makeBox("ftyp", payload: Data("isom\0\0\0\u{1}".utf8))
        let tkhd = makeFullBox("tkhd", version: 0, flags: 3, payload: {
            var d = Data(count: 80)
            writeUInt32(&d, 1, at: 8) // track_id at offset 12 from box start -> offset 8 in payload after ver/flags
            return d
        }())
        let mdhd = makeFullBox("mdhd", version: 0, flags: 0, payload: {
            var d = Data(count: 20)
            writeUInt32(&d, 48000, at: 8) // timescale
            return d
        }())
        let hdlr = makeFullBox("hdlr", version: 0, flags: 0, payload: {
            var d = Data(count: 20)
            let soun = Array("soun".utf8)
            for i in 0..<4 { d[4 + i] = soun[i] }
            return d
        }())
        let mp4a = makeBox("mp4a", payload: {
            var d = Data(count: 28)
            d[16] = 0; d[17] = 2 // 2 channels
            writeUInt32(&d, 48000 << 16, at: 24)
            return d
        }())
        let stsd = makeFullBox("stsd", version: 0, flags: 0, payload: {
            var d = Data(count: 4)
            writeUInt32(&d, 1, at: 0)
            d.append(mp4a)
            return d
        }())
        let stbl = makeBox("stbl", payload: stsd)
        let minf = makeBox("minf", payload: stbl)
        let mdia = makeBox("mdia", payload: mdhd + hdlr + minf)
        let trak = makeBox("trak", payload: tkhd + mdia)
        let trex = makeFullBox("trex", version: 0, flags: 0, payload: {
            var d = Data(count: 20)
            writeUInt32(&d, 1, at: 0) // track id
            writeUInt32(&d, 1024, at: 8) // default duration
            return d
        }())
        let mvex = makeBox("mvex", payload: trex)
        let moov = makeBox("moov", payload: trak + mvex)

        let tfhd = makeFullBox("tfhd", version: 0, flags: 0, payload: {
            var d = Data(count: 4)
            writeUInt32(&d, 1, at: 0)
            return d
        }())
        let tfdt = makeFullBox("tfdt", version: 0, flags: 0, payload: {
            var d = Data(count: 4)
            writeUInt32(&d, 48000, at: 0) // 1s
            return d
        }())
        let trun = makeFullBox("trun", version: 0, flags: 0x0200, payload: {
            var d = Data(count: 8)
            writeUInt32(&d, 1, at: 0) // 1 sample
            writeUInt32(&d, 4, at: 4) // size = 4
            return d
        }())
        let traf = makeBox("traf", payload: tfhd + tfdt + trun)
        let moof = makeBox("moof", payload: traf)
        let mdat = makeBox("mdat", payload: Data([0xaa, 0xbb, 0xcc, 0xdd]))

        let events = try demuxer.push(ftyp + moov + moof + mdat)
        XCTAssertTrue(events.contains {
            if case .aacConfig(_, let rate, let ch, _) = $0 { return rate == 48000 && ch == 2 }
            return false
        })
        XCTAssertTrue(events.contains {
            if case .sample(let isVideo, _, _, _, let ptsUs, _, let data, let isAnnexB) = $0 {
                return !isVideo && !isAnnexB && ptsUs == 1_000_000 && data == Data([0xaa, 0xbb, 0xcc, 0xdd])
            }
            return false
        })
    }

    private func makeTsPacket(pid: UInt16, pusi: Bool, payload: Data) -> Data {
        var packet = Data(count: 188)
        packet[0] = 0x47
        packet[1] = (pusi ? 0x40 : 0x00) | UInt8((pid >> 8) & 0x1f)
        packet[2] = UInt8(pid & 0xff)
        packet[3] = 0x10 // payload only
        let copyLen = min(184, payload.count)
        for i in 0..<copyLen {
            packet[4 + i] = payload[payload.startIndex + i]
        }
        for i in (4 + copyLen)..<188 {
            packet[i] = 0xff
        }
        return packet
    }

    private func makeBox(_ type: String, payload: Data) -> Data {
        var data = Data(count: 8)
        writeUInt32(&data, UInt32(8 + payload.count), at: 0)
        let chars = Array(type.utf8)
        for i in 0..<4 { data[4 + i] = chars[i] }
        data.append(payload)
        return data
    }

    private func makeFullBox(_ type: String, version: UInt8, flags: UInt32, payload: Data) -> Data {
        var body = Data([version, UInt8((flags >> 16) & 0xff), UInt8((flags >> 8) & 0xff), UInt8(flags & 0xff)])
        body.append(payload)
        return makeBox(type, payload: body)
    }

    private func writeUInt32(_ data: inout Data, _ value: UInt32, at offset: Int) {
        data[offset] = UInt8((value >> 24) & 0xff)
        data[offset + 1] = UInt8((value >> 16) & 0xff)
        data[offset + 2] = UInt8((value >> 8) & 0xff)
        data[offset + 3] = UInt8(value & 0xff)
    }
}
