import AVFoundation
import SwiftUI

/// 本地样例与直播共用渲染管线，每次尝试独占读取器、渲染器和串行队列。
final class SampleMovie {
    let layer: AVSampleBufferDisplayLayer
    private let video: any AVQueuedSampleBufferRendering
    private let audio = AVSampleBufferAudioRenderer()
    private let clock = AVSampleBufferRenderSynchronizer()
    private let queue = DispatchQueue(label: "org.simplelive.flv.samples", qos: .userInitiated)
    private let input = DispatchQueue(label: "org.simplelive.flv.input", qos: .userInitiated)
    private let parser = FlvDemuxer()
    private let stream: StreamReader?
    private var observations: [NSKeyValueObservation] = []
    private var reader: SampleReader?
    private var packet: SampleReader.Packet?
    private var waiting: (any AVQueuedSampleBufferRendering)?
    private var requestID = 0
    private var boundary: Any?
    private var endTime = CMTime.zero
    private var sentVideo = false
    private var sentAudio = false
    private var started = false
    private var ended = false
    private let onStart: @MainActor (SampleMovie) -> Void
    private let completion: @MainActor (SampleMovie, String) -> Void

    @MainActor
    init(stream: StreamReader? = nil, onStart: @escaping @MainActor (SampleMovie) -> Void,
         completion: @escaping @MainActor (SampleMovie, String) -> Void) {
        self.onStart = onStart
        self.stream = stream
        self.completion = completion
        let display = AVSampleBufferDisplayLayer()
        display.videoGravity = .resizeAspect
        layer = display
        if #available(iOS 17, *) {
            video = display.sampleBufferRenderer
        } else {
            video = display
        }
        let failed: @MainActor () -> Void = { [weak self] in
            self?.stop("视频或音频渲染失败，请换一条线路")
        }
        observations.append(audio.observe(\.status, options: [.new]) { _, change in
            if change.newValue == .failed { Task { @MainActor in failed() } }
        })
        if #available(iOS 17, *) {
            observations.append(display.sampleBufferRenderer.observe(\.status, options: [.new]) { _, change in
                if change.newValue == .failed { Task { @MainActor in failed() } }
            })
        } else {
            observations.append(display.observe(\.status, options: [.new]) { _, change in
                if change.newValue == .failed { Task { @MainActor in failed() } }
            })
        }
    }

    @MainActor
    func setVolume(_ volume: Double) {
        audio.volume = Float(min(1, max(0, volume)))
    }

    func start(url: URL?) {
        queue.async {
            self.clock.addRenderer(self.video)
            self.clock.addRenderer(self.audio)
            do {
                if let stream = self.stream {
                    self.reader = try SampleReader(stream: stream, parser: self.parser)
                } else if let url {
                    self.reader = try SampleReader(url: url, parser: self.parser)
                } else {
                    throw LiveError.InvalidInput
                }
                self.pump()
            } catch {
                self.finish(self.stream == nil ? "无法打开本地样例" : liveMessage(error))
            }
        }
        guard stream == nil else { return }
        // 24 秒样例的单次故障保护。正常结束由媒体时钟通知。
        queue.asyncAfter(deadline: .now() + 35) { [weak self] in self?.finish("样例渲染超时") }
    }

    func stop(_ reason: String) {
        stream?.cancel()
        parser.cancel()
        queue.async { self.finish(reason) }
    }

    /// 最多一个在途读取。网络等待期间仍能在渲染队列停止时钟、清空队列。
    private func readLive(_ source: SampleReader) {
        input.async {
            let result = Result { try source.next() }
            self.queue.async {
                guard !self.ended else { return }
                do {
                    guard let packet = try result.get() else {
                        self.finish("直播线路已结束，请重试")
                        return
                    }
                    self.packet = packet
                    self.pump()
                } catch SampleReader.Failure.unsupportedHEVC {
                    self.finish("当前仅支持 AVC，请切换画质或线路")
                } catch let error as LiveError {
                    self.finish(liveMessage(error))
                } catch {
                    self.finish("线路格式或时间轴变化，请切换画质或线路")
                }
            }
        }
    }

    private func pump() {
        do {
            while !ended {
                if packet == nil, stream != nil, let reader {
                    readLive(reader)
                    return
                }
                if packet == nil { packet = try reader?.next() }
                guard let current = packet else {
                    reader = nil
                    guard started else { throw SampleReader.Failure.format }
                    if CMTimeCompare(clock.currentTime(), endTime) >= 0 {
                        finish("样例结束")
                    } else {
                        boundary = clock.addBoundaryTimeObserver(forTimes: [NSValue(time: endTime)],
                            queue: queue) { [weak self] in self?.finish("样例结束") }
                    }
                    return
                }
                let output: any AVQueuedSampleBufferRendering
                if current.video { output = video } else { output = audio }
                guard output.isReadyForMoreMediaData else {
                    requestID += 1
                    let id = requestID
                    waiting = output
                    output.requestMediaDataWhenReady(on: queue) { [weak self] in
                        guard let self, !self.ended, self.requestID == id, let request = self.waiting else { return }
                        request.stopRequestingMediaData()
                        self.waiting = nil
                        self.pump()
                    }
                    return
                }
                output.enqueue(current.sample)
                packet = nil
                if stream == nil {
                    let duration = current.video ? CMTime(value: 1, timescale: 25) : CMTime(value: 1024, timescale: 48000)
                    let end = CMTimeAdd(CMSampleBufferGetPresentationTimeStamp(current.sample), duration)
                    if CMTimeCompare(end, endTime) > 0 { endTime = end }
                }
                sentVideo = sentVideo || current.video
                sentAudio = sentAudio || !current.video
                if !started && sentVideo && sentAudio {
                    clock.setRate(1, time: .zero)
                    started = true
                    DispatchQueue.main.async { self.onStart(self) }
                }
            }
        } catch LiveError.Cancelled {
            finish("已停止")
        } catch SampleReader.Failure.unsupportedHEVC {
            finish("当前仅支持 AVC，请切换画质或线路")
        } catch {
            finish(stream == nil ? "样例解析或渲染失败" : "线路中断或格式不支持，请切换画质或线路")
        }
    }

    private func finish(_ message: String) {
        guard !ended else { return }
        ended = true
        observations.removeAll()
        waiting?.stopRequestingMediaData()
        waiting = nil
        if let boundary { clock.removeTimeObserver(boundary) }
        boundary = nil
        stream?.cancel()
        parser.cancel()
        packet = nil
        reader = nil
        clock.setRate(0, time: .zero)
        video.flush()
        audio.flush()
        DispatchQueue.main.async { self.completion(self, message) }
    }
}

struct SampleSurface: UIViewRepresentable {
    let movie: SampleMovie

    final class Canvas: UIView {
        let display: AVSampleBufferDisplayLayer
        init(_ display: AVSampleBufferDisplayLayer) {
            self.display = display
            super.init(frame: .zero)
            layer.addSublayer(display)
        }
        required init?(coder: NSCoder) { return nil }

        override func layoutSubviews() {
            super.layoutSubviews()
            CATransaction.begin()
            CATransaction.setDisableActions(true)
            display.frame = bounds
            CATransaction.commit()
        }
    }

    func makeUIView(context: Context) -> Canvas { Canvas(movie.layer) }
    func updateUIView(_ uiView: Canvas, context: Context) {}
}
