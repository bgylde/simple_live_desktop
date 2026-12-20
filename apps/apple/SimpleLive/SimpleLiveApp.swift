import AVFoundation
import AVKit
import Combine
import SwiftUI

@main
struct SimpleLiveApp: App {
    var body: some Scene {
        WindowGroup { LiveHome() }
    }
}

@MainActor
private struct PlayerSurface: UIViewControllerRepresentable {
    let controller: AVPlayerViewController
    let options: ReplayOptions?
    let monitor: ReplayMonitor

    func makeCoordinator() -> DanmakuCanvas { DanmakuCanvas(frame: .zero) }
    func makeUIViewController(context: Context) -> AVPlayerViewController {
        controller.loadViewIfNeeded()
        return controller
    }
    func updateUIViewController(_ uiViewController: AVPlayerViewController, context: Context) {
        // 放在 AVKit 的控制条下面，不占用播放器手势，系统全屏时跟随内容层。
        let canvas = context.coordinator
        if let host = uiViewController.contentOverlayView, canvas.superview !== host {
            canvas.frame = host.bounds
            canvas.autoresizingMask = [.flexibleWidth, .flexibleHeight]
            host.addSubview(canvas)
        }
        canvas.configure(options, monitor: monitor)
    }
    static func dismantleUIViewController(_ controller: AVPlayerViewController, coordinator: DanmakuCanvas) {
        coordinator.stop()
        coordinator.removeFromSuperview()
    }
}

@MainActor
struct PlayerDemo: View {
    @StateObject private var session = MediaSession()
    @State private var verified: BridgeSample?
    @State private var checked = false
    @State private var lab = false
    @State private var enabled = false
    @State private var options = ReplayOptions()
    @State private var monitor = ReplayMonitor()
    @AppStorage("samples.backgroundAudio") private var backgroundAudio = false
    @Environment(\.scenePhase) private var phase

    private var overlay: ReplayOptions? {
        guard enabled, !lab, phase == .active, !session.inPiP, session.loaded || session.movie != nil else {
            return nil
        }
        var value = options
        value.paused = value.paused || !session.playing
        return value
    }

    var body: some View {
        GeometryReader { proxy in
            let size = proxy.size
            let wide = size.width >= 760 || size.width > size.height
            let layout = wide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            layout {
                Group {
                    if let movie = session.movie {
                        SampleSurface(movie: movie)
                            .overlay {
                                DanmakuSurface(options: overlay, monitor: monitor)
                                    .allowsHitTesting(false)
                            }
                    } else if let controller = session.controller {
                        PlayerSurface(controller: controller, options: overlay, monitor: monitor)
                            .id(ObjectIdentifier(controller))
                    } else {
                        Image(systemName: "play.rectangle").font(.largeTitle).foregroundStyle(.white)
                    }
                }
                    .frame(height: wide ? nil : min(size.height * 0.5, size.width * 9 / 16))
                    .frame(maxWidth: .infinity, maxHeight: wide ? .infinity : nil)
                    .background(.black)
                ScrollView {
                    VStack(alignment: .leading, spacing: 16) {
                        Text("Simple Live").font(.largeTitle.bold())
                        Text(session.movie == nil ? "HLS · \(session.title)" : "FLV · 合成 AVC / AAC").font(.headline)
                        Text(session.inPiP && session.playing ? "画中画播放中" : session.message)
                        if session.canPreventResume {
                            Button("中断后保持暂停") { session.keepPaused() }
                        }
                        if let ms = session.firstFrameMs {
                            Text("首帧就绪 \(ms) ms").monospacedDigit()
                        }
                        if session.movie != nil {
                            Button("停止本地样例") { session.stop() }
                                .buttonStyle(.borderedProminent)
                            Text("本地 FLV 仅限前台。进入后台或音频中断会停止。")
                                .font(.footnote).foregroundStyle(.secondary)
                        } else if !session.inPiP {
                            Button(session.loaded ? "停止并释放" : "播放 HLS 样例") {
                                if session.loaded { session.stop() } else { session.start() }
                            }
                            .buttonStyle(.borderedProminent)
                            .disabled(!session.servicesAvailable)
                            if session.fixture != nil && !session.loaded {
                                Button("播放本地 FLV · 24 秒") { session.startFixture() }
                                    .buttonStyle(.bordered)
                                    .disabled(!session.servicesAvailable)
                            }
                            Toggle("允许 HLS 后台音频", isOn: $backgroundAudio)
                            Text("暂停、全屏和可用的画中画操作位于视频控件内。")
                                .font(.footnote).foregroundStyle(.secondary)
                        } else {
                            Button("停止并释放") { session.stop() }
                                .buttonStyle(.bordered)
                        }
                        Divider()
                        if !session.inPiP {
                            Text("合成弹幕").font(.headline)
                            if !session.loaded && session.movie == nil {
                                Button("独立回放 · 无视频") { lab = true }
                                    .buttonStyle(.bordered)
                            }
                            Toggle("随视频回放弹幕", isOn: $enabled)
                            if enabled {
                                DanmakuControls(options: $options, monitor: monitor, hasSource: overlay != nil)
                            }
                            Divider()
                        }
                        Text("共享核心 · 离线样例").font(.headline)
                        if let sample = verified {
                            Text("\(sample.room.title) · \(sample.room.id)")
                            ForEach(sample.items.indices, id: \.self) { i in Text(sample.items[i].text) }
                            Label("绑定与取消检查通过", systemImage: "checkmark.circle")
                                .foregroundStyle(.green)
                        } else {
                            Text(checked ? "绑定检查失败" : "正在检查绑定…")
                        }
                    }
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding()
                }
                .frame(width: wide ? min(360, size.width * 0.38) : nil)
            }
        }
        .fullScreenCover(isPresented: $lab) { DanmakuDemo() }
        .onAppear {
            session.background(phase == .background)
            session.backgroundAudio = backgroundAudio
        }
        .onChange(of: backgroundAudio) { session.backgroundAudio = $0 }
        .onDisappear { if !lab { session.stop() } }
        .task {
            let result = await Task.detached { BridgeContract.run() }.value
            guard !Task.isCancelled else { return }
            verified = result
            checked = true
        }
        .onChange(of: phase) { session.background($0 == .background) }
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereLostNotification)
            .receive(on: RunLoop.main)) { _ in session.mediaServices(restored: false) }
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.mediaServicesWereResetNotification)
            .receive(on: RunLoop.main)) { _ in session.mediaServices(restored: true) }
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.interruptionNotification)
            .receive(on: RunLoop.main), perform: session.interruption)
        .onReceive(NotificationCenter.default.publisher(for: AVAudioSession.routeChangeNotification)
            .receive(on: RunLoop.main), perform: session.routeChange)
        .onReceive(NotificationCenter.default.publisher(for: .AVPlayerItemDidPlayToEndTime)
            .receive(on: RunLoop.main), perform: session.itemEnded)
        .onReceive(NotificationCenter.default.publisher(for: .AVPlayerItemFailedToPlayToEndTime)
            .receive(on: RunLoop.main), perform: session.itemEnded)
    }
}
