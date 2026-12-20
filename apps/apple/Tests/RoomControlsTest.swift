import Foundation

/// 使用同一单调时钟的偏移值推进时间。无需等待、媒体样本、站点或备份数据。
@main
struct RoomControlsTest {
    static func main() {
        countdown()
        replaceAndCancel()
        interruptions()
        pictureLifecycle()
        mediaServices()
        levels()
        print("房间定时、切换、中断恢复、画中画、媒体重置、后台到期、过期回调、退出和手势边界检查通过")
    }

    private static func countdown() {
        let start = ContinuousClock().now
        var room = RoomControls()
        room.levels.set(.volume, value: 0.25)
        room.schedule(minutes: 15, from: start)
        let due = start.advanced(by: .seconds(900))
        precondition(room.deadline == due && room.minutesLeft == 15)
        precondition(room.tick(due, at: start) == .wait(until: start.advanced(by: .seconds(60))))
        room.release(.restart)
        precondition(room.deadline == due && room.levels.volume == 0.25)
        room.release(.background)
        precondition(room.tick(due, at: start.advanced(by: .seconds(840))) == .wait(until: due))
        precondition(room.minutesLeft == 1)
        precondition(room.tick(due, at: due.advanced(by: .nanoseconds(-1))) == .wait(until: due))
        precondition(room.tick(due, at: due) == .stop)
        precondition(room.deadline == nil && room.minutesLeft == nil && room.levels == RoomLevels())
        precondition(room.tick(due, at: due) == .inactive)
        room.schedule(minutes: 15, from: start)
        room.release(.background)
        precondition(room.tick(due, at: due.advanced(by: .seconds(180))) == .stop)
    }

    private static func replaceAndCancel() {
        let start = ContinuousClock().now
        var room = RoomControls()
        room.schedule(minutes: 30, from: start)
        let first = start.advanced(by: .seconds(1800))
        room.schedule(minutes: 30, from: start.advanced(by: .seconds(90)))
        let second = first.advanced(by: .seconds(90))
        precondition(room.tick(first, at: first) == .inactive)
        precondition(room.tick(second, at: first) == .wait(until: first.advanced(by: .seconds(30))))
        precondition(room.minutesLeft == 2)
        room.levels.set(.brightness, value: 0.5)
        room.schedule(minutes: nil, from: first)
        precondition(room.tick(second, at: second) == .inactive && room.minutesLeft == nil)
        precondition(room.levels.brightness == 0.5)
        room.schedule(minutes: 30, from: start)
        room.release(.stop)
        precondition(room.tick(first, at: first) == .inactive && room.levels == RoomLevels())
    }

    private static func interruptions() {
        func check(_ events: [RoomPause.Event], _ expected: RoomPause) {
            var pause = RoomPause.open
            for event in events { pause.receive(event) }
            precondition(pause == expected)
            precondition(!pause.takeResume(active: false) && pause == expected)
            precondition(pause.takeResume(active: true) == (expected == .pending))
            precondition(!pause.takeResume(active: true))
        }
        check([.allow, .play], .open)
        check([.beganPlaying, .allow], .pending)
        check([.beganPlaying, .beganSilent, .allow, .allow], .pending)
        check([.beganPlaying, .deny, .allow], .paused)
        check([.beganSilent, .allow], .paused)
        check([.pause, .beganSilent, .allow], .paused)
        check([.pause, .beganPlaying, .allow], .paused)
        check([.beganPlaying, .play], .interrupted)
        check([.beganPlaying, .pause, .play], .held)
        check([.beganPlaying, .pause, .allow], .paused)
        check([.beganPlaying, .allow, .pause], .paused)
        check([.beganPlaying, .allow, .beganSilent, .allow], .paused)
        check([.pause, .play], .pending)
        check([.pause, .play, .beganPlaying, .deny], .paused)
        check([.beganPlaying, .allow, .deny], .paused)

        for reason in [RoomControls.Release.restart, .background, .stop] {
            for allowed in [false, true] {
                var room = RoomControls()
                room.pause.receive(.beganPlaying)
                if allowed { room.pause.receive(.allow) }
                room.release(reason)
                room.pause.receive(.allow)
                precondition(!room.pause.takeResume(active: true) && room.pause == .open)
            }
        }
        let start = ContinuousClock().now
        var room = RoomControls()
        room.schedule(minutes: 15, from: start)
        room.pause.receive(.beganPlaying)
        room.pause.receive(.allow)
        let due = start.advanced(by: .seconds(900))
        precondition(room.tick(due, at: due) == .stop)
        precondition(!room.pause.takeResume(active: true))
    }

    private static func pictureLifecycle() {
        func picture(_ events: [HLSPicture.Event], _ expected: HLSPicture) {
            let state = events.reduce(HLSPicture.inline) { $0.next($1) }
            precondition(state == expected)
            precondition(state.retainsPlayback(background: false, audio: false))
            precondition(state.retainsPlayback(background: true, audio: true))
            precondition(state.retainsPlayback(background: true, audio: false) == (state != .inline))
            precondition(state.needsDeadline == (state == .starting || state == .restoring))
        }
        picture([.begin], .starting)
        picture([.begin, .started, .timeout], .active)
        picture([.begin, .failed], .inline)
        picture([.begin, .stopped], .inline)
        picture([.begin, .timeout], .inline)
        picture([.started, .stopped], .inline)
        picture([.begin, .started, .restore, .stopped], .restoring)
        picture([.begin, .started, .restore, .stopped, .foreground], .inline)
        picture([.begin, .started, .restore, .foreground, .stopped], .inline)
        picture([.begin, .started, .restore, .stopped, .timeout], .inline)
        picture([.stopped, .failed, .restore, .timeout], .inline)
    }

    private static func mediaServices() {
        for restored in [false, true] {
            var state = MediaLifecycle()
            state.picture = .active
            state.begin(reportedPlaying: true, playerPlaying: true)
            state.mediaServices(restored: restored)
            precondition(state.available == restored && state.picture == .inline && state.interruption == .open)
            precondition(!state.end(allowed: true, background: false, audio: true))
            if !restored {
                state.begin(reportedPlaying: true, playerPlaying: true)
                precondition(state.interruption == .open)
                state.mediaServices(restored: true)
                precondition(state.available && !state.end(allowed: true, background: false, audio: false))
            }
        }
        for reported in [false, true] {
            for actual in [false, true] {
                var state = MediaLifecycle()
                state.begin(reportedPlaying: reported, playerPlaying: actual)
                precondition(state.end(allowed: true, background: false, audio: false) == (reported && actual))
                precondition(!state.end(allowed: true, background: false, audio: false))
            }
        }
        var state = MediaLifecycle()
        state.begin(reportedPlaying: true, playerPlaying: true)
        state.keepPaused()
        precondition(!state.end(allowed: true, background: false, audio: false))
        state.begin(reportedPlaying: true, playerPlaying: true)
        precondition(!state.end(allowed: false, background: false, audio: false))
        state.begin(reportedPlaying: true, playerPlaying: true)
        precondition(!state.end(allowed: true, background: true, audio: false))
        state.begin(reportedPlaying: true, playerPlaying: true)
        precondition(state.end(allowed: true, background: true, audio: true))
        state.picture = .active
        state.begin(reportedPlaying: true, playerPlaying: true)
        precondition(state.end(allowed: true, background: true, audio: false))
    }

    private static func levels() {
        let levels = RoomLevels()
        precondition(levels.drag(x: 100, width: 200, height: 160, dx: 0, dy: 60) == nil)
        precondition(levels.drag(x: 20, width: 200, height: 160, dx: 80, dy: 60) == nil)
        precondition(levels.drag(x: 20, width: 200, height: 160, dx: 0, dy: -11) == nil)
        precondition(levels.drag(x: 20, width: 200, height: 40, dx: 0, dy: 60) == nil)
        precondition(levels.drag(x: -5, width: 200, height: 160, dx: 0, dy: 60) == nil)
        let dim = levels.drag(x: 20, width: 200, height: 160, dx: 0, dy: 60)
        precondition(dim?.side == .brightness && dim?.levels.brightness == 0.5)
        precondition(dim?.levels.volume == 1 && levels == RoomLevels())
        let muted = levels.drag(x: 180, width: 200, height: 160, dx: -10, dy: 300)
        precondition(muted?.side == .volume && muted?.levels.volume == 0)
        precondition(muted?.levels.brightness == 1)
        let restored = muted?.levels.drag(x: 180, width: 200, height: 160, dx: 0, dy: -150)
        precondition(restored?.levels == levels)
        precondition(levels.drag(x: 10, width: 200, height: 160, dx: 0, dy: 300)?.levels.brightness == 0.2)
    }
}
