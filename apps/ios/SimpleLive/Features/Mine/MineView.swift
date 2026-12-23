import SwiftUI

private enum MineDestination: String, CaseIterable, Identifiable {
    case about
    case history
    case accounts
    case sync
    case links
    case appearance
    case order
    case playback
    case danmaku
    case follow
    case timer
    case other

    var id: String { rawValue }
}

public struct MineView: View {
    @Bindable var app: AppContainer
    @Environment(\.adaptiveContext) private var context
    @State private var selected: MineDestination? = .about
    @State private var showDisclaimer = false

    public var body: some View {
        if AdaptiveLayoutCalculator.useSplitMine(for: context) {
            NavigationSplitView {
                menuList(isSplit: true)
                    .navigationTitle("我的")
            } detail: {
                NavigationStack {
                    destinationView(selected ?? .about)
                }
            }
            .sheet(isPresented: $showDisclaimer) {
                DisclaimerSheet { showDisclaimer = false }
            }
        } else {
            NavigationStack {
                menuList(isSplit: false)
                    .navigationTitle("我的")
                    .navigationDestination(for: MineDestination.self) { dest in
                        destinationView(dest)
                            .background(EnableInteractivePopForPagedView())
                    }
            }
            .sheet(isPresented: $showDisclaimer) {
                DisclaimerSheet { showDisclaimer = false }
            }
        }
    }

    private func menuList(isSplit: Bool) -> some View {
        List {
            Section {
                menuRow(isSplit: isSplit, destination: .about) {
                    HStack(spacing: 14) {
                        Image("Logo")
                            .resizable()
                            .scaledToFit()
                            .frame(width: 52, height: 52)
                            .clipShape(RoundedRectangle(cornerRadius: 12))
                        VStack(alignment: .leading, spacing: 3) {
                            Text("Simple Live")
                                .font(.title3.weight(.semibold))
                            Text("简简单单看直播")
                                .font(.caption)
                                .foregroundStyle(.secondary)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }

            Section {
                menuLink(isSplit: isSplit, .history, "观看记录", "clock")
            }

            Section {
                menuLink(isSplit: isSplit, .accounts, "账号管理", "person.crop.circle")
                menuLink(isSplit: isSplit, .sync, "数据同步", "arrow.triangle.2.circlepath")
                menuLink(isSplit: isSplit, .links, "链接解析", "link")
            }

            Section {
                menuLink(isSplit: isSplit, .appearance, "外观设置", "paintbrush")
                menuLink(isSplit: isSplit, .order, "主页设置", "list.bullet.indent")
                menuLink(isSplit: isSplit, .playback, "直播设置", "play.circle")
                menuLink(isSplit: isSplit, .danmaku, "弹幕设置", "captions.bubble")
                menuLink(isSplit: isSplit, .follow, "关注设置", "heart")
                menuLink(isSplit: isSplit, .timer, "定时关闭", "timer")
                menuLink(isSplit: isSplit, .other, "其他设置", "slider.horizontal.3")
            }

            Section {
                Button {
                    showDisclaimer = true
                } label: {
                    Label("免责声明", systemImage: "info.circle")
                        .foregroundStyle(.primary)
                }
                if let url = URL(string: "https://github.com/xiaoyaocz/simple_live_desktop") {
                    Link(destination: url) {
                        Label("开源主页", systemImage: "chevron.left.forwardslash.chevron.right")
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
    }

    @ViewBuilder
    private func menuLink(isSplit: Bool, _ destination: MineDestination, _ title: String, _ systemImage: String) -> some View {
        menuRow(isSplit: isSplit, destination: destination) {
            Label(title, systemImage: systemImage)
                .foregroundStyle(.primary)
        }
    }

    @ViewBuilder
    private func menuRow<LabelView: View>(isSplit: Bool, destination: MineDestination, @ViewBuilder label: () -> LabelView) -> some View {
        if isSplit {
            Button {
                selected = destination
            } label: {
                HStack {
                    label()
                    Spacer()
                    if selected == destination {
                        Image(systemName: "chevron.right")
                            .font(.caption.weight(.semibold))
                            .foregroundStyle(.tertiary)
                    }
                }
            }
            .listRowBackground(selected == destination ? Color.accentColor.opacity(0.12) : nil)
        } else {
            NavigationLink(value: destination, label: label)
        }
    }

    @ViewBuilder
    private func destinationView(_ dest: MineDestination) -> some View {
        switch dest {
        case .about: AboutView(app: app)
        case .history: HistoryView(app: app)
        case .accounts: AccountsView(app: app)
        case .sync: SyncHomeView(app: app)
        case .links: LinkToolsView(app: app)
        case .appearance: AppearanceSettingsView(settings: app.settings)
        case .order: OrderSettingsView(settings: app.settings)
        case .playback: PlaybackSettingsView(settings: app.settings)
        case .danmaku: DanmakuSettingsView(app: app)
        case .follow: FollowSettingsView(app: app)
        case .timer: TimerSettingsView(settings: app.settings)
        case .other: OtherSettingsView(app: app)
        }
    }
}
