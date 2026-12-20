import AudioToolbox
import CoreMedia
import Foundation

/// 样本封装只依赖压缩流读取。票据与流的取消由持有它们的播放会话管理。
protocol SampleInput: AnyObject {
    func open() throws -> String
    func read(maxBytes: Int32) throws -> Data
}

extension StreamReader: SampleInput {}

/// 本地样例严格校验规格。直播只从票据对应的 Rust 读取器接收压缩字节。
final class SampleReader {
    enum Failure: Error { case format, buffer, unsupportedHEVC }
    struct Packet {
        let video: Bool
        let sample: CMSampleBuffer
    }

    private let parser: FlvDemuxer
    private let file: FileHandle?
    private let stream: (any SampleInput)?
    private var origin: Int64?
    private var pending = ArraySlice<FlvEvent>()
    private var more = false
    private var video: CMFormatDescription?
    private var audio: CMFormatDescription?

    init(url: URL, parser: FlvDemuxer) throws {
        file = try FileHandle(forReadingFrom: url)
        stream = nil
        self.parser = parser
    }

    init(stream: any SampleInput, parser: FlvDemuxer) throws {
        guard try stream.open() == "flv" else { throw LiveError.Unsupported }
        self.stream = stream
        file = nil
        self.parser = parser
    }

    deinit { try? file?.close() }

    private func read() throws -> Data? {
        if let stream { return try stream.read(maxBytes: 65536) }
        return try file?.read(upToCount: 65536)
    }

    func next() throws -> Packet? {
        while true {
            if pending.isEmpty {
                let batch: FlvBatch
                if more {
                    batch = try parser.drain()
                } else if let bytes = try read(), !bytes.isEmpty {
                    batch = try parser.push(data: bytes)
                } else {
                    try parser.finish()
                    return nil
                }
                pending = batch.events[...]
                more = batch.more
            }
            guard let event = pending.popFirst() else { continue }
            switch event {
            case let .header(hasAudio, hasVideo):
                guard hasAudio && hasVideo else { throw Failure.format }
            case let .avcConfig(id, width, height, sps, pps):
                guard id == 1, width > 0, height > 0,
                      stream != nil || (width == 640 && height == 360) else { throw Failure.format }
                video = try Self.avc(sps, pps)
            case .hevcConfig:
                throw Failure.unsupportedHEVC
            case let .aacConfig(id, rate, channels, asc):
                guard id == 1, (8000...96000).contains(rate), (1...2).contains(channels),
                      stream != nil || (rate == 48000 && channels == 2) else { throw Failure.format }
                audio = try Self.aac(asc, rate: rate, channels: channels)
            case let .sample(isVideo, id, timeline, dts, pts, keyframe, data):
                guard id == 1, timeline == 0, !data.isEmpty,
                      let format = isVideo ? video : audio else { throw Failure.format }
                // 站点可从任意时间戳开始。跳过首个视频关键帧之前的音频，防止单轨填满。
                if stream != nil && origin == nil {
                    guard isVideo && keyframe else { continue }
                    origin = dts
                }
                let offset = origin ?? 0
                if !isVideo && pts < offset { continue }
                let time = CMTime(value: pts - offset, timescale: 1_000_000)
                var sample: CMSampleBuffer?
                let status: OSStatus
                if isVideo {
                    let block = try Self.block(Self.lengthPrefixed(data))
                    var length = data.count
                    var timing = CMSampleTimingInfo(duration: CMTime(value: 1, timescale: 25),
                        presentationTimeStamp: time, decodeTimeStamp: CMTime(value: dts - offset, timescale: 1_000_000))
                    status = CMSampleBufferCreateReady(allocator: kCFAllocatorDefault,
                        dataBuffer: block, formatDescription: format, sampleCount: 1,
                        sampleTimingEntryCount: 1, sampleTimingArray: &timing,
                        sampleSizeEntryCount: 1, sampleSizeArray: &length, sampleBufferOut: &sample)
                } else {
                    var description = AudioStreamPacketDescription(mStartOffset: 0,
                        mVariableFramesInPacket: 0, mDataByteSize: UInt32(data.count))
                    status = CMAudioSampleBufferCreateReadyWithPacketDescriptions(
                        allocator: kCFAllocatorDefault, dataBuffer: try Self.block(data),
                        formatDescription: format, sampleCount: 1, presentationTimeStamp: time,
                        packetDescriptions: &description, sampleBufferOut: &sample)
                }
                guard status == noErr, let sample else { throw Failure.buffer }
                if isVideo && !keyframe {
                    guard let entries = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
                          let flags = (entries as NSArray).firstObject as? NSMutableDictionary
                    else { throw Failure.buffer }
                    flags[kCMSampleAttachmentKey_NotSync as String] = true
                }
                return Packet(video: isVideo, sample: sample)
            case .videoEnd:
                video = nil
            }
        }
    }

    private static let start = Data([0, 0, 0, 1])

    private static func avc(_ sps: Data, _ pps: Data) throws -> CMFormatDescription {
        guard sps.starts(with: start), pps.starts(with: start), sps.count > 4, pps.count > 4
        else { throw Failure.format }
        var result: CMFormatDescription?
        let status = sps.withUnsafeBytes { (s: UnsafeRawBufferPointer) in
            pps.withUnsafeBytes { (p: UnsafeRawBufferPointer) in
                let first = s.bindMemory(to: UInt8.self).baseAddress!.advanced(by: 4)
                let second = p.bindMemory(to: UInt8.self).baseAddress!.advanced(by: 4)
                return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                    allocator: kCFAllocatorDefault, parameterSetCount: 2,
                    parameterSetPointers: [first, second], parameterSetSizes: [s.count - 4, p.count - 4],
                    nalUnitHeaderLength: 4, formatDescriptionOut: &result)
            }
        }
        guard status == noErr, let result else { throw Failure.format }
        return result
    }

    private static func aac(_ asc: Data, rate: Int32, channels: Int32) throws -> CMFormatDescription {
        var stream = AudioStreamBasicDescription(mSampleRate: Double(rate), mFormatID: kAudioFormatMPEG4AAC,
            mFormatFlags: 2, mBytesPerPacket: 0, mFramesPerPacket: 1024, mBytesPerFrame: 0,
            mChannelsPerFrame: UInt32(channels), mBitsPerChannel: 0, mReserved: 0)
        var result: CMAudioFormatDescription?
        let status = asc.withUnsafeBytes { (cookie: UnsafeRawBufferPointer) in
            CMAudioFormatDescriptionCreate(allocator: kCFAllocatorDefault, asbd: &stream,
                layoutSize: 0, layout: nil, magicCookieSize: cookie.count, magicCookie: cookie.baseAddress,
                extensions: nil, formatDescriptionOut: &result)
        }
        guard status == noErr, let result else { throw Failure.format }
        return result
    }

    /// Rust 已输出四字节 Annex B 起始码，Core Media 要求四字节大端 NAL 长度。
    private static func lengthPrefixed(_ data: Data) throws -> Data {
        guard data.starts(with: start) else { throw Failure.format }
        var output = data
        var offset = data.startIndex
        while offset < data.endIndex {
            let from = offset + start.count
            guard from < data.endIndex else { throw Failure.format }
            let end = data.range(of: start, in: from..<data.endIndex)?.lowerBound ?? data.endIndex
            guard end > from else { throw Failure.format }
            var length = UInt32(end - from).bigEndian
            withUnsafeBytes(of: &length) { output.replaceSubrange(offset..<from, with: $0) }
            offset = end
        }
        return output
    }

    /// 由 Core Media 分配并持有压缩数据副本，异步渲染不再引用 Swift 临时指针。
    private static func block(_ data: Data) throws -> CMBlockBuffer {
        var output: CMBlockBuffer?
        let status = CMBlockBufferCreateWithMemoryBlock(allocator: kCFAllocatorDefault,
            memoryBlock: nil, blockLength: data.count, blockAllocator: kCFAllocatorDefault,
            customBlockSource: nil, offsetToData: 0, dataLength: data.count,
            flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &output)
        guard status == noErr, let output else { throw Failure.buffer }
        let copied = data.withUnsafeBytes { (source: UnsafeRawBufferPointer) in
            CMBlockBufferReplaceDataBytes(with: source.baseAddress!, blockBuffer: output,
                offsetIntoDestination: 0, dataLength: source.count)
        }
        guard copied == noErr else { throw Failure.buffer }
        return output
    }
}
