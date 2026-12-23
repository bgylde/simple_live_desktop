import Foundation

public enum DemuxEvent: Sendable {
    case header(audio: Bool, video: Bool)
    case avcConfig(id: Int64, width: Int32, height: Int32, sps: Data, pps: Data)
    case hevcConfig(id: Int64, width: Int32, height: Int32, bitDepth: Int32, vps: Data, sps: Data, pps: Data)
    case aacConfig(id: Int64, sampleRate: Int32, channels: Int32, asc: Data)
    /// For FLV/TS video samples, `isAnnexB` is true and converted to length-prefixed AVCC/HVCC before creating CMSampleBuffer.
    /// For fMP4 video samples, `isAnnexB` is false (already length-prefixed).
    case sample(
        video: Bool,
        configId: Int64,
        timeline: Int64,
        dtsUs: Int64,
        ptsUs: Int64,
        keyframe: Bool,
        data: Data,
        isAnnexB: Bool
    )
    case videoEnd
}

public protocol StreamDemuxer: AnyObject {
    func push(_ data: Data) throws -> [DemuxEvent]
    func finish() throws -> [DemuxEvent]
    func failureDetail() -> String?
    func cancel()
}

public enum DemuxError: Error, Sendable {
    case cancelled
    case unsupported(String)
    case malformed(String)
}
