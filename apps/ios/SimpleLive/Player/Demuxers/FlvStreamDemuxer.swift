import Foundation

/// Wraps Rust `FlvDemuxer` (via UniFFI) to incrementally demux FLV streams containing AVC/HEVC + AAC.
public final class FlvStreamDemuxer: StreamDemuxer {
    private let inner = FlvDemuxer()
    private let lock = NSLock()
    private var cancelled = false

    public init() {}

    public func push(_ data: Data) throws -> [DemuxEvent] {
        guard !data.isEmpty else { return [] }
        lock.lock()
        let isCancelled = cancelled
        lock.unlock()
        if isCancelled { throw DemuxError.cancelled }

        var events: [DemuxEvent] = []
        var offset = 0
        let maxChunk = 64 * 1024

        while offset < data.count {
            lock.lock()
            let stop = cancelled
            lock.unlock()
            if stop { throw DemuxError.cancelled }

            let end = min(offset + maxChunk, data.count)
            let chunk = data.subdata(in: offset..<end)
            offset = end

            do {
                var batch = try inner.push(data: chunk)
                while true {
                    events.append(contentsOf: batch.events.map(Self.mapEvent))
                    if !batch.more { break }
                    batch = try inner.drain()
                }
            } catch let error as LiveError {
                throw Self.mapError(error, detail: inner.failureDetail())
            }
        }
        return events
    }

    public func finish() throws -> [DemuxEvent] {
        lock.lock()
        let stop = cancelled
        lock.unlock()
        if stop { throw DemuxError.cancelled }
        do {
            try inner.finish()
            return []
        } catch let error as LiveError {
            throw Self.mapError(error, detail: inner.failureDetail())
        }
    }

    public func failureDetail() -> String? {
        inner.failureDetail()
    }

    public func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
        inner.cancel()
    }

    private static func mapEvent(_ event: FlvEvent) -> DemuxEvent {
        switch event {
        case .header(let audio, let video):
            return .header(audio: audio, video: video)
        case .avcConfig(let id, let width, let height, let sps, let pps):
            return .avcConfig(id: id, width: width, height: height, sps: sps, pps: pps)
        case .hevcConfig(let id, let width, let height, let bitDepth, let vps, let sps, let pps):
            return .hevcConfig(id: id, width: width, height: height, bitDepth: bitDepth, vps: vps, sps: sps, pps: pps)
        case .aacConfig(let id, let sampleRate, let channels, let asc):
            return .aacConfig(id: id, sampleRate: sampleRate, channels: channels, asc: asc)
        case .sample(let video, let configId, let timeline, let dtsUs, let ptsUs, let keyframe, let data):
            return .sample(
                video: video,
                configId: configId,
                timeline: timeline,
                dtsUs: dtsUs,
                ptsUs: ptsUs,
                keyframe: keyframe,
                data: data,
                isAnnexB: video
            )
        case .videoEnd:
            return .videoEnd
        }
    }

    private static func mapError(_ error: LiveError, detail: String?) -> DemuxError {
        switch error {
        case .Cancelled: return .cancelled
        case .Unsupported: return .unsupported(detail ?? "flv_unsupported")
        default: return .malformed(detail ?? "flv_malformed")
        }
    }
}
