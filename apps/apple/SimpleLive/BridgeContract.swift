import Foundation

/// 与 Android BridgeContractTest 使用同一份离线样例。无网络、账号或媒体请求。
enum BridgeContract {
    static func run() -> BridgeSample? {
        guard coreApiVersion() == UInt32(2) else { return nil }
        let sample = contractSample()
        let config = OverlayConfig(widthDp: 960, heightDp: 540, fontDp: 20, areaPercent: 50,
                                   blocked: [], patterns: [])
        guard sample.room.site == "huya", sample.room.id == "123",
              sample.room.title == "测试 🌅", sample.room.live, sample.items.count == 2,
              sample.items[0].text.utf8.elementsEqual("Cafe\u{301}".utf8),
              sample.items[1].text == "你好 👋", sample.items[1].color == Int32(bitPattern: 0xffaabbcc),
              let layout = createOverlayLayout(config: config),
              layout.prepare(batchId: 1, nowMs: 0, items: sample.items) == [0, 1],
              layout.place(batchId: 1, nowMs: 0, widthsDp: [80]) == nil,
              layout.place(batchId: 1, nowMs: 0, widthsDp: [80, 90])?.added.count == 2 else {
            return nil
        }
        let old = SiteRequest()
        old.cancel()
        old.cancel()
        // 即使取消映射退化，非法页码也能防止发起网络请求。
        for (request, expected) in [(old, LiveError.Cancelled), (SiteRequest(), LiveError.InvalidInput)] {
            do {
                _ = try request.recommend(site: "huya", page: 0)
                return nil
            } catch {
                guard (error as? LiveError) == expected else { return nil }
            }
        }
        return sample
    }
}

#if BRIDGE_TEST
@main
struct ContractProbe {
    static func main() throws {
        precondition(BridgeContract.run() != nil, "Swift 绑定契约不匹配")
        let stopped = FlvDemuxer()
        stopped.cancel()
        stopped.cancel()
        do {
            _ = try stopped.push(data: Data([0x46]))
            preconditionFailure("已取消的解析器仍可输入")
        } catch LiveError.Cancelled {}
        let partial = FlvDemuxer()
        _ = try partial.push(data: Data([0x46]))
        do {
            try partial.finish()
            preconditionFailure("截断的头部未报错")
        } catch LiveError.Malformed {}
        print("Swift 绑定契约通过")
        if let path = CommandLine.arguments.dropFirst().first {
            let reader = try SampleReader(url: URL(fileURLWithPath: path), parser: FlvDemuxer())
            var video = 0, audio = 0
            while let packet = try reader.next() {
                if packet.video { video += 1 } else { audio += 1 }
            }
            precondition(video == 600 && audio == 1126, "样本缓冲数量异常")
            print("Swift FLV 解析与 Core Media 封装通过")
        }
    }
}
#endif
