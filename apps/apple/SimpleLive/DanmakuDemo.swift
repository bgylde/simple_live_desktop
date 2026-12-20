import SwiftUI

@MainActor
struct DanmakuSurface: UIViewRepresentable {
    let options: ReplayOptions?
    let monitor: ReplayMonitor

    func makeUIView(context: Context) -> DanmakuCanvas { DanmakuCanvas(frame: .zero) }
    func updateUIView(_ view: DanmakuCanvas, context: Context) {
        view.configure(options, monitor: monitor)
    }
    static func dismantleUIView(_ view: DanmakuCanvas, coordinator: ()) { view.stop() }
}

@MainActor
private struct ReplayDiagnostics: View {
    @ObservedObject var monitor: ReplayMonitor

    var body: some View {
        let stats = monitor.stats
        VStack(alignment: .leading, spacing: 6) {
            Text("\(stats.status) · \(stats.elapsed) ms").font(.subheadline.bold())
            Text("输入 \(stats.input)　待处理 \(stats.pending)　入场 \(stats.presented)")
            Text("可见 \(stats.visible)　过滤 \(stats.blocked)　无效 \(stats.invalid)")
            Text("过期 \(stats.expired)　队列满 \(stats.overflow)　轨道限制 \(stats.limited)")
            Text("图层超限 \(stats.capped)　未绘制 \(stats.skipped)　位图失败 \(stats.renderErrors)")
            Text("排队 \(stats.queueMs) ms　帧间隔 \(stats.intervalMs) ms")
            Text("帧回调 \(stats.frames)　空屏回调 \(stats.idleFrames)　\(stats.refreshing ? "刷新中" : "停绘")")
            Text("缓存预算占用 \(stats.cacheBytes / 1024) KiB　命中 \(stats.cacheHits)")
        }
        .font(.footnote.monospacedDigit())
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(12)
        .background(.thinMaterial, in: RoundedRectangle(cornerRadius: 12))
    }
}

@MainActor
struct DanmakuControls: View {
    @Binding var options: ReplayOptions
    let monitor: ReplayMonitor
    var hasSource = true

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            if hasSource {
                HStack {
                    Button(options.paused ? "继续弹幕" : "暂停弹幕") { options.paused.toggle() }
                    Button("重播弹幕") {
                        options.style.revision &+= 1
                        options.paused = false
                    }
                }
                .buttonStyle(.bordered)
                if options.diagnostics { ReplayDiagnostics(monitor: monitor) }
            } else {
                Text("开始播放视频后启用当前回放设置。").font(.footnote).foregroundStyle(.secondary)
            }
            Group {
                LabeledContent("输入密度") {
                    Picker("输入密度", selection: $options.style.schedule.rate) {
                        ForEach([0, 5, 20, 50, 100, 200], id: \.self) { Text("\($0) 条 / 秒").tag($0) }
                        Text("压力序列 · 12 秒").tag(-1)
                    }
                }
                if options.style.schedule.rate < 0 {
                    Text("2 秒空闲，5 秒常速，1 秒突发 1,000 条，4 秒低速。")
                        .font(.footnote).foregroundStyle(.secondary)
                } else {
                    LabeledContent("时长") {
                        Picker("时长", selection: $options.style.schedule.seconds) {
                            Text("持续").tag(0)
                            ForEach([12, 30, 60, 600, 780], id: \.self) { Text("\($0) 秒").tag($0) }
                        }
                    }
                }
                LabeledContent("种子") {
                    Picker("种子", selection: $options.style.seed) {
                        ForEach([Int64(42), 7, 2026], id: \.self) { Text(String($0)).tag($0) }
                    }
                }
                LabeledContent("运动速度") {
                    Picker("运动速度", selection: $options.speed) {
                        ForEach([0.5, 1, 1.5, 2], id: \.self) { Text("\($0, specifier: "%g")×").tag($0) }
                    }
                }
                LabeledContent("目标帧率") {
                    Picker("目标帧率", selection: $options.fps) {
                        ForEach([20, 30, 60], id: \.self) { Text("\($0) FPS").tag($0) }
                    }
                }
            }
            Group {
                LabeledContent("字号") {
                    Picker("字号", selection: $options.style.font) {
                        ForEach([14, 18, 22, 28], id: \.self) { Text("\($0) pt").tag($0) }
                    }
                }
                LabeledContent("显示区域") {
                    Picker("显示区域", selection: $options.style.area) {
                        ForEach([25, 50, 100], id: \.self) { Text("\($0)%").tag($0) }
                    }
                }
                LabeledContent("活动上限") {
                    Picker("活动上限", selection: $options.style.maxVisible) {
                        ForEach([40, 100, 200], id: \.self) { Text("\($0) 条").tag($0) }
                    }
                }
                LabeledContent("缓存") {
                    Picker("缓存", selection: $options.style.cacheKiB) {
                        Text("关闭").tag(0)
                        ForEach([512, 2048, 8192], id: \.self) { Text("\($0) KiB").tag($0) }
                    }
                }
                LabeledContent("过滤") {
                    Picker("过滤", selection: $options.style.filter) {
                        Text("关闭").tag(0)
                        Text("含“晚”字").tag(1)
                        Text("正则拦截全部").tag(2)
                    }
                }
            }
            HStack {
                Text("不透明度")
                Slider(value: $options.opacity, in: 0.2...1, step: 0.1)
            }
            Toggle("彩色文字", isOn: $options.style.colored)
            Toggle("测量并绘制", isOn: $options.style.draw)
            Toggle("回放诊断", isOn: $options.diagnostics)
            Text("调整输入、文字、区域、过滤或缓存会重播。倍速只改变弹幕运动，视频和消息密度保持原速。")
                .font(.footnote).foregroundStyle(.secondary)
        }
        .pickerStyle(.menu)
    }
}

@MainActor
struct DanmakuDemo: View {
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var options = ReplayOptions()
    @State private var monitor = ReplayMonitor()
    @State private var enabled = true

    var body: some View {
        NavigationStack {
            GeometryReader { proxy in
                let wide = proxy.size.width >= 760 || proxy.size.width > proxy.size.height
                let layout = wide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
                layout {
                    ZStack {
                        LinearGradient(colors: [Color(red: 0.04, green: 0.09, blue: 0.17),
                                                Color(red: 0.1, green: 0.23, blue: 0.32)],
                                       startPoint: .topLeading, endPoint: .bottomTrailing)
                        DanmakuSurface(options: enabled && phase == .active ? options : nil, monitor: monitor)
                            .allowsHitTesting(false)
                    }
                    .frame(height: wide ? nil : min(proxy.size.height * 0.42, proxy.size.width * 9 / 16))
                    .frame(maxWidth: .infinity, maxHeight: wide ? .infinity : nil)
                    ScrollView {
                        VStack(alignment: .leading) {
                            Toggle("开启回放", isOn: $enabled)
                            if enabled { DanmakuControls(options: $options, monitor: monitor) }
                        }
                        .padding()
                    }
                    .frame(width: wide ? min(360, proxy.size.width * 0.43) : nil)
                }
            }
            .navigationTitle("离线弹幕回放")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .confirmationAction) { Button("完成") { dismiss() } }
            }
        }
    }
}
