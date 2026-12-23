import SwiftUI
import WebKit

/// Ephemeral, non-persistent WKWebView restricted to official Bilibili login domains.
public struct BiliWebLoginView: View {
    let busy: Bool
    let limited: Bool
    let statusText: String
    let onVerifyCookie: (Data) -> Void
    let onSwitchToQr: () -> Void

    @Environment(\.dismiss) private var dismiss
    @State private var currentHost = "passport.bilibili.com"
    @State private var errorMessage: String?
    @State private var loading = true
    @State private var reloadToken = 0
    @State private var submitToken = 0

    public var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                if loading || busy {
                    ProgressView()
                        .padding(.vertical, 4)
                }
                BiliWebRepresentable(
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
                    Text(errorMessage ?? (statusText.isEmpty ? "登录后将核验账号，也可手动完成。" : statusText))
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
                    Button { onSwitchToQr() } label: { Image(systemName: "qrcode") }
                        .disabled(busy || limited)
                }
            }
        }
    }
}

private struct BiliWebRepresentable: UIViewRepresentable {
    let reloadToken: Int
    let submitToken: Int
    let canSubmit: Bool
    let onHostChange: (String) -> Void
    let onLoadingChange: (Bool) -> Void
    let onError: (String?) -> Void
    let onVerifyCookie: (Data) -> Void

    static let allowedHosts: Set<String> = [
        "passport.bilibili.com", "account.bilibili.com", "m.bilibili.com",
        "www.bilibili.com", "live.bilibili.com", "bilibili.com",
    ]
    static let loginUrl = URL(string: "https://passport.bilibili.com/login")!

    func makeCoordinator() -> Coordinator {
        Coordinator(parent: self)
    }

    func makeUIView(context: Context) -> WKWebView {
        let config = WKWebViewConfiguration()
        config.websiteDataStore = .nonPersistent()
        config.defaultWebpagePreferences.allowsContentJavaScript = true
        let webView = WKWebView(frame: .zero, configuration: config)
        webView.navigationDelegate = context.coordinator
        webView.load(URLRequest(url: Self.loginUrl, cachePolicy: .reloadIgnoringLocalCacheData))
        return webView
    }

    func updateUIView(_ webView: WKWebView, context: Context) {
        context.coordinator.parent = self
        if context.coordinator.lastReload != reloadToken {
            context.coordinator.lastReload = reloadToken
            context.coordinator.attempted = false
            webView.load(URLRequest(url: Self.loginUrl, cachePolicy: .reloadIgnoringLocalCacheData))
        }
        if context.coordinator.lastSubmit != submitToken {
            context.coordinator.lastSubmit = submitToken
            context.coordinator.extractAndSubmit(from: webView, manual: true)
        }
    }

    static func dismantleUIView(_ webView: WKWebView, coordinator: Coordinator) {
        webView.stopLoading()
        webView.navigationDelegate = nil
        webView.configuration.websiteDataStore.removeData(
            ofTypes: WKWebsiteDataStore.allWebsiteDataTypes(),
            modifiedSince: .distantPast
        ) {}
    }

    final class Coordinator: NSObject, WKNavigationDelegate {
        var parent: BiliWebRepresentable
        var lastReload = 0
        var lastSubmit = 0
        var attempted = false

        init(parent: BiliWebRepresentable) {
            self.parent = parent
        }

        func webView(_ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction, decisionHandler: @escaping (WKNavigationActionPolicy) -> Void) {
            guard let url = navigationAction.request.url else {
                decisionHandler(.cancel)
                return
            }
            if navigationAction.targetFrame?.isMainFrame == true {
                if url.scheme == "https", let host = url.host, BiliWebRepresentable.allowedHosts.contains(host) {
                    decisionHandler(.allow)
                } else {
                    parent.onError("请在哔哩哔哩官方页面内完成登录")
                    decisionHandler(.cancel)
                }
            } else {
                decisionHandler(url.scheme == "https" ? .allow : .cancel)
            }
        }

        func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
            parent.onLoadingChange(true)
            parent.onError(nil)
            if let host = webView.url?.host { parent.onHostChange(host) }
        }

        func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
            parent.onLoadingChange(false)
            guard let url = webView.url, url.scheme == "https", let host = url.host,
                  BiliWebRepresentable.allowedHosts.contains(host) else { return }
            parent.onHostChange(host)
            if host != "passport.bilibili.com" {
                extractAndSubmit(from: webView, manual: false)
            }
        }

        func webView(_ webView: WKWebView, didFailProvisionalNavigation navigation: WKNavigation!, withError error: Error) {
            parent.onLoadingChange(false)
            parent.onError("无法载入登录页，请刷新或改用扫码登录")
        }

        func extractAndSubmit(from webView: WKWebView, manual: Bool) {
            guard parent.canSubmit else { return }
            if !manual && attempted { return }
            webView.configuration.websiteDataStore.httpCookieStore.getAllCookies { [weak self] cookies in
                guard let self else { return }
                let relevant = cookies.filter { cookie in
                    cookie.domain.hasSuffix("bilibili.com") &&
                    (cookie.name == "SESSDATA" || cookie.name == "DedeUserID")
                }
                guard let sess = relevant.first(where: { $0.name == "SESSDATA" }), !sess.value.isEmpty else {
                    if manual {
                        DispatchQueue.main.async {
                            self.parent.onError("未检测到登录结果，请先在网页中完成验证")
                        }
                    }
                    return
                }
                self.attempted = true
                let header = relevant.map { "\($0.name)=\($0.value)" }.joined(separator: "; ")
                DispatchQueue.main.async {
                    self.parent.onVerifyCookie(Data(header.utf8))
                }
            }
        }
    }
}
