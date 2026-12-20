import CoreMedia
import Foundation

/// 仅从命令行指定的合成 FLV 读取，在 Mac 上覆盖与真实直播相同的字节入口，无网络。
private final class LocalStream: SampleInput {
    private let payload: Data
    private let format: String
    private var offset = 0
    private var cancelled = false

    init(_ payload: Data, format: String = "flv") {
        self.payload = payload
        self.format = format
    }
    func open() throws -> String { format }
    func cancel() { cancelled = true }
    func read(maxBytes: Int32) throws -> Data {
        guard !cancelled else { throw LiveError.Cancelled }
        let end = min(payload.count, offset + min(8191, Int(maxBytes)))
        defer { offset = end }
        return payload.subdata(in: offset..<end)
    }
}

@main
struct LiveDirectoryTest {
    static func main() throws {
        let first = contractSample().room
        var second = first
        second.site = "douyu"
        let page = DirectoryPage(RoomPage(rooms: [first, first, second], hasMore: true))
        precondition(page.rooms == [first, second] && page.more)
        var query = DirectoryQuery(tab: .search, site: .huya, keyword: "示例", page: 3)
        query.reset(tab: .category, site: .bilibili)
        precondition(query.page == 1 && query.keyword.isEmpty && query.category == nil)
        precondition(liveMessage(LiveError.Offline) == "主播未开播")
        for format in ["mpegts", "fmp4"] {
            do {
                _ = try SampleReader(stream: LocalStream(Data(), format: format), parser: FlvDemuxer())
                preconditionFailure("意外接受了非 FLV 输入")
            } catch LiveError.Unsupported {}
        }
        let cancelled = LocalStream(Data())
        let stopped = try SampleReader(stream: cancelled, parser: FlvDemuxer())
        cancelled.cancel()
        do {
            _ = try stopped.next()
            preconditionFailure("取消后仍读取数据")
        } catch LiveError.Cancelled {}
        guard let path = CommandLine.arguments.dropFirst().first else { throw LiveError.InvalidInput }
        let local = LocalStream(try Data(contentsOf: URL(fileURLWithPath: path)))
        let reader = try SampleReader(stream: local, parser: FlvDemuxer())
        var video = 0, audio = 0
        while let packet = try reader.next() {
            if packet.video {
                if video == 0 { precondition(CMTimeCompare(CMSampleBufferGetDecodeTimeStamp(packet.sample), .zero) == 0) }
                video += 1
            } else {
                precondition(video > 0)
                audio += 1
            }
        }
        precondition(video == 600 && audio == 1125)
        print("房间键、查询重置、读取取消和直播入口的本地样本检查通过")
    }
}
