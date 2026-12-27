import SwiftUI
import WebKit

private func isAllowedHost(url: URL, allowedHosts: Set<String>) -> Bool {
    guard url.scheme?.lowercased() == "https",
          url.user == nil,
          url.password == nil,
          let host = url.host?.lowercased() else {
        return false
    }
    return allowedHosts.contains { allowed in
        host == allowed || host.hasSuffix(".\(allowed)")
    }
}

/// Ephemeral, non-persistent WKWebView restricted to official HTTPS login domains for any platform.
public struct PlatformWebLoginView: View {
    let config: WebLoginConfig
    let siteName: String
    let qrMode: Bool
    let busy: Bool
    let limited: Bool
    let statusText: String
    let onVerifyCookie: (Data) -> Void
    let onSwitchToQr: (() -> Void)?

    @Environment(\.dismiss) private var dismiss
    @State private var currentHost: String
    @State private var errorMessage: String?
    @State private var loading = true
    @State private var reloadToken = 0
    @State private var submitToken = 0

    public init(
        config: WebLoginConfig,
        siteName: String,
        qrMode: Bool,
        busy: Bool,
        limited: Bool,
        statusText: String,
        onVerifyCookie: @escaping (Data) -> Void,
        onSwitchToQr: (() -> Void)? = nil
    ) {
        self.config = config
        self.siteName = siteName
        self.qrMode = qrMode
        self.busy = busy
        self.limited = limited
        self.statusText = statusText
        self.onVerifyCookie = onVerifyCookie
        self.onSwitchToQr = onSwitchToQr
        let start = qrMode ? config.qrLoginUrl : config.loginUrl
        _currentHost = State(initialValue: URL(string: start)?.host ?? siteName)
    }

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if loading || busy {
                    ProgressView()
                        .padding(.vertical, 4)
                }
                PlatformWebRepresentable(
                    config: config,
                    siteName: siteName,
                    qrMode: qrMode,
                    reloadToken: reloadToken,
                    submitToken: submitToken,
                    canSubmit: !busy && !limited,
                    onHostChange: { currentHost = $0 },
                    onLoadingChange: { loading = $0 },
                    onError: { errorMessage = $0 },
                    onVerifyCookie: onVerifyCookie
                )
                Divider()
                HStack {
                    Text(errorMessage ?? (statusText.isEmpty ? "登录后将自动核验并加密保存，也可手动完成。" : statusText))
                        .font(.caption)
                        .foregroundStyle(errorMessage == nil ? Color.secondary : Color.red)
                        .lineLimit(2)
                    Spacer()
                    Button("完成登录") { submitToken += 1 }
                        .disabled(busy || limited)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
            }
            .navigationTitle(currentHost)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") { dismiss() }
                }
                ToolbarItemGroup(placement: .topBarTrailing) {
                    Button { reloadToken += 1 } label: { Image(systemName: "arrow.clockwise") }
                        .disabled(busy || limited)
                    if let onSwitchToQr {
                        Button { onSwitchToQr() } label: { Image(systemName: "qrcode") }
                            .disabled(busy || limited)
                    }
                }
            }
        }
    }
}

private struct PlatformWebRepresentable: UIViewRepresentable {
    let config: WebLoginConfig
    let siteName: String
    let qrMode: Bool
    let reloadToken: Int
    let submitToken: Int
    let canSubmit: Bool
    let onHostChange: (String) -> Void
    let onLoadingChange: (Bool) -> Void
    let onError: (String?) -> Void
    let onVerifyCookie: (Data) -> Void

    private var startUrl: URL {
        URL(string: qrMode ? config.qrLoginUrl : config.loginUrl) ?? URL(string: config.loginUrl)!
    }

    private var allowedHosts: Set<String> {
        Set(config.allowedHosts.map { $0.lowercased() })
    }

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self, allowedHosts: allowedHosts)
    }

    func makeUIView(context: Context) -> WKWebView {
        let wkConfig = WKWebViewConfiguration()
        wkConfig.websiteDataStore = .nonPersistent()
        wkConfig.defaultWebpagePreferences.allowsContentJavaScript = true
        if config.userAgent != nil {
            wkConfig.defaultWebpagePreferences.preferredContentMode = .desktop
            wkConfig.ignoresViewportScaleLimits = true
        }
        let webView = WKWebView(frame: .zero, configuration: wkConfig)
        webView.customUserAgent = config.userAgent
        webView.navigationDelegate = context.coordinator
        webView.load(URLRequest(url: startUrl, cachePolicy: .reloadIgnoringLocalCacheData))
        context.coordinator.startPolling(webView: webView)
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        context.coordinator.parent = self
        if context.coordinator.lastReload != reloadToken {
            context.coordinator.lastReload = reloadToken
            context.coordinator.attempted = false
            webView.load(URLRequest(url: startUrl, cachePolicy: .reloadIgnoringLocalCacheData))
            context.coordinator.startPolling(webView: webView)
        }
        if context.coordinator.lastSubmit != submitToken {
            context.coordinator.lastSubmit = submitToken
            context.coordinator.extractAndSubmit(from: webView, manual: true)
        }
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
        coordinator.stopPolling()
        webView.stopLoading()
        webView.navigationDelegate = nil
        webView.configuration.websiteDataStore.removeData(
            ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(),
            modifiedSince: .distantPast
        ) {}
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var parent: PlatformWebRepresentable
        let allowedHosts: Set<String>
        var lastReload = 0
        var lastSubmit = 0
        var attempted = false
        private var pollTimer: Timer?

        init(parent: PlatformWebRepresentable, allowedHosts: Set<String>) {
            self.parent = parent
            self.allowedHosts = allowedHosts
        }

        func startPolling(webView: WKWebView) {
            stopPolling()
            pollTimer = Timer.scheduledTimer(withTimeInterval: 0.8, repeats: true) { [weak self, weak webView] _ in
                guard let self, let webView, !self.attempted else { return }
                self.extractAndSubmit(from: webView, manual: false)
            }
        }

        func stopPolling() {
            pollTimer?.invalidate()
            pollTimer = nil
        }

        private func matchesCookieDomain(_ domain: String) -> Bool {
            let clean = domain.trimmingCharacters(in: CharacterSet(charactersIn: ".")).lowercased()
            guard !clean.isEmpty else { return false }
            let configDomains = parent.config.cookieUrls.compactMap { URL(string: $0)?.host?.lowercased() }
            let all = allowedHosts.union(configDomains)
            return all.contains { allowed in
                clean == allowed || clean.hasSuffix(".\(allowed)") || allowed.hasSuffix(".\(clean)")
            }
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            guard let url = navigationAction.request.url else {
                decisionHandler(.cancel)
                return
            }
            if navigationAction.targetFrame?.isMainFrame == true {
                if isAllowedHost(url: url, allowedHosts: allowedHosts) {
                    decisionHandler(.allow)
                } else {
                    parent.onError("请在\(parent.siteName)官方页面内完成登录")
                    decisionHandler(.cancel)
                }
            } else {
                decisionHandler(url.scheme?.lowercased() == "https" ? .allow : .cancel)
            }
        }

        func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
            parent.onLoadingChange(true)
            parent.onError(nil)
            if let host = webView.url?.host { parent.onHostChange(host) }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            parent.onLoadingChange(false)
            guard let url = webView.url, isAllowedHost(url: url, allowedHosts: allowedHosts),
                  let host = url.host else { return }
            parent.onHostChange(host)
            extractAndSubmit(from: webView, manual: false)
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            parent.onLoadingChange(false)
            parent.onError(parent.config.nativeQr ? "无法载入登录页，请刷新或改用扫码登录" : "无法载入登录页，请刷新或改用 Cookie 登录")
        }

        func extractAndSubmit(from webView: WKWebView, manual: Bool) {
            guard parent.canSubmit else { return }
            if !manual && attempted { return }
            webView.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
                guard let self else { return }
                var map: [String: String] = [:]
                for cookie in cookies where self.matchesCookieDomain(cookie.domain) {
                    let name = cookie.name.trimmingCharacters(in: .whitespacesAndNewlines)
                    let value = cookie.value.trimmingCharacters(in: .whitespacesAndNewlines)
                    if !name.isEmpty && !value.isEmpty && map[name] == nil {
                        map[name] = value
                    }
                }
                let header = map.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value)" }.joined(separator: "; ")
                let valid = !header.isEmpty && accountValidateCookies(site: self.parent.config.site, rawCookie: header)
                guard valid else {
                    if manual {
                        DispatchQueue.main.async {
                            self.parent.onError("未检测到登录结果，请先在网页中完成验证")
                        }
                    }
                    return
                }
                self.attempted = true
                self.stopPolling()
                DispatchQueue.main.async {
                    self.parent.onVerifyCookie(Data(header.utf8))
                }
            }
        }
    }
}
