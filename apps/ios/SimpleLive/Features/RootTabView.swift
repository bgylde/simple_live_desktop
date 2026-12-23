import SwiftUI

public struct RootTabView: View {
    @Bindable var app: AppContainer
    @Environment(\.adaptiveContext) private var context
    @State private var recommendReselect = 0
    @State private var categoryReselect = 0
    @State private var followReselect = 0

    public var body: some View {
        let pages = app.settings.homeOrder.compactMap { HomePageId(rawValue: $0) }
        TabView(selection: Binding(
            get: { app.selectedTab },
            set: { newTab in
                if newTab == app.selectedTab {
                    switch newTab {
                    case .recommend: recommendReselect += 1
                    case .category: categoryReselect += 1
                    case .follow: followReselect += 1
                    case .user: break
                    }
                }
                app.selectedTab = newTab
            }
        )) {
            ForEach(pages) { page in
                pageContent(page)
                    .tabItem {
                        Label(page.title, systemImage: app.selectedTab == page ? page.selectedSystemImage : page.systemImage)
                    }
                    .tag(page)
            }
        }
        .adaptiveSidebarTabStyle()
        .duoTabBarCompression()
    }

    @ViewBuilder
    private func pageContent(_ page: HomePageId) -> some View {
        switch page {
        case .recommend:
            DirectoryContainerView(app: app, mode: .recommend, reselectToken: recommendReselect)
        case .follow:
            FavoritesView(app: app, reselectToken: followReselect)
        case .category:
            DirectoryContainerView(app: app, mode: .categories, reselectToken: categoryReselect)
        case .user:
            MineView(app: app)
        }
    }
}
