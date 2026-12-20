// 无 UIKit 和视频依赖。使用确定性时钟验证实际 Swift 回放实现。
@main
struct DanmakuReplayTest {
    static func main() {
        for rate in [0, 5, 20, 50, 100, 200, -1] {
            let schedule = ReplaySchedule(rate: rate, seconds: 12)
            var cursor = ReplayCursor()
            var seen: Int64 = 0
            for time in stride(from: Int64(0), through: 12_000, by: 40) {
                let range = cursor.take(schedule, at: time)
                precondition(range.lowerBound == seen && range.count <= 64)
                for index in range {
                    let at = schedule.at(index)!
                    precondition(at <= time && schedule.due(at) == index + 1)
                    precondition(schedule.due(at - 1) == index)
                }
                seen = range.upperBound
            }
            precondition(seen == (rate < 0 ? 1120 : Int64(rate * 12)))
            precondition(schedule.at(seen) == nil && cursor.pending == 0)
            precondition(cursor.expired == 0 && cursor.overflow == 0)
        }
        let burst = ReplaySchedule(rate: -1)
        let checkpoints: [Int64] = [1999, 6999, 7999, 11_999]
        precondition(checkpoints.map(burst.due) == [0, 100, 1100, 1120])
        var stalled = ReplayCursor()
        let batch = stalled.take(burst, at: 7999)
        precondition(stalled.expired == 80 && stalled.overflow == 520)
        precondition(batch == 600..<664 && stalled.pending == 436)
        precondition(ReplayOptions().fps == 60)
        var clock = ReplayClock(now: 100, speed: 1)
        // 60 Hz 的每步都应保留 1/60 秒。漏一次回调后按目标时刻追上，不推进输入时钟。
        let first = clock.motionMs(at: 100 + 1.0 / 60)
        let second = clock.motionMs(at: 100 + 2.0 / 60)
        let fourth = clock.motionMs(at: 100 + 4.0 / 60)
        precondition(abs(first - 1000.0 / 60) < 1e-8)
        precondition(abs(second - first * 2) < 1e-8 && abs(fourth - second * 2) < 1e-8)
        precondition(clock.read(100).elapsed == 0 && clock.read(100).motion == 0)
        clock.setSpeed(2, at: 101)
        precondition(clock.read(102).elapsed == 2000 && clock.read(102).motion == 3000)
        clock.setSpeed(0, at: 102)
        precondition(clock.read(999).elapsed == 2000 && clock.read(999).motion == 3000)
        precondition(clock.motionMs(at: 999) == 3000)
        clock.setSpeed(0.5, at: 999)
        precondition(abs(clock.motionMs(at: 999 + 1.0 / 60) - 3000 - first / 2) < 1e-8)
        precondition(clock.read(1000).elapsed == 3000 && clock.read(1000).motion == 3500)
        var style = ReplayStyle()
        style.liveBlocked = ["示例", "🎤", ".*"]
        style.filter = 1
        precondition(style.blocked == ["晚"] && style.patterns.isEmpty)
        style.filter = 2
        precondition(style.blocked.isEmpty && style.patterns == [".*"])
        style.live = true
        precondition(style.blocked == style.liveBlocked && style.patterns.isEmpty)
        print("Swift 弹幕时序、限流、调速、暂停与直播词表隔离检查通过")
    }
}
