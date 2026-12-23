import Foundation
import Security

private enum KeychainHelper {
    static func load(service: String, account: String, allowedRange: ClosedRange<Int>) -> Data? {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: kCFBooleanFalse as Any,
            kSecReturnData as String: kCFBooleanTrue as Any,
            kSecMatchLimit as String: kSecMatchLimitOne,
        ]
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        if status == errSecItemNotFound {
            return Data()
        }
        guard status == errSecSuccess, let data = result as? Data else {
            return nil
        }
        guard allowedRange.contains(data.count) else {
            return nil
        }
        return data
    }

    static func store(service: String, account: String, secret: Data, allowedRange: ClosedRange<Int>) -> Bool {
        guard allowedRange.contains(secret.count) else { return false }
        let baseQuery: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: kCFBooleanFalse as Any,
        ]
        let attributes: [String: Any] = [
            kSecValueData as String: secret,
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(baseQuery as CFDictionary, attributes as CFDictionary)
        if status == errSecSuccess {
            return true
        }
        if status == errSecItemNotFound {
            var addQuery = baseQuery
            attributes.forEach { addQuery[$0.key] = $0.value }
            return SecItemAdd(addQuery as CFDictionary, nil) == errSecSuccess
        }
        return false
    }

    static func remove(service: String, account: String) -> Bool {
        let query: [String: Any] = [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: account,
            kSecAttrSynchronizable as String: kCFBooleanFalse as Any,
        ]
        let status = SecItemDelete(query as CFDictionary)
        return status == errSecSuccess || status == errSecItemNotFound
    }
}

public final class IOSBiliVault: BiliVault, @unchecked Sendable {
    public static let serviceName = "com.simple-live.app.bili.v1"
    private static let accountName = "bilibili_session"
    private static let allowedRange = 9...2056

    public init() {}

    public func load() -> Data? {
        KeychainHelper.load(service: Self.serviceName, account: Self.accountName, allowedRange: Self.allowedRange)
    }

    public func store(secret: Data) -> Bool {
        KeychainHelper.store(service: Self.serviceName, account: Self.accountName, secret: secret, allowedRange: Self.allowedRange)
    }

    public func remove() -> Bool {
        KeychainHelper.remove(service: Self.serviceName, account: Self.accountName)
    }
}

public enum DouyinVisitorStore {
    public static let serviceName = "com.simple-live.app.douyin.v1"
    private static let accountName = "douyin_visitor_ttwid"
    private static let allowedRange = 1...1030

    public enum Status: Sendable {
        case defaultValue
        case custom
        case unavailable
    }

    private static let lock = NSLock()
    private static var initialized = false
    private static var damaged = false

    public static func initializeInBackground(onUnavailable: @escaping @Sendable () -> Void) {
        Task.detached(priority: .utility) {
            let state = status()
            if state == .unavailable {
                onUnavailable()
            }
        }
    }

    public static func status() -> Status {
        lock.lock()
        defer { lock.unlock() }
        if !initialized {
            initialized = true
            guard let saved = KeychainHelper.load(service: serviceName, account: accountName, allowedRange: allowedRange) else {
                damaged = true
                return .unavailable
            }
            if !saved.isEmpty {
                do {
                    let visitor = try DouyinVisitor(value: saved)
                    try visitor.apply()
                } catch {
                    damaged = true
                    return .unavailable
                }
            }
        }
        if damaged { return .unavailable }
        return douyinCustomVisitor() ? .custom : .defaultValue
    }

    public static func save(_ bytes: Data) throws {
        lock.lock()
        defer { lock.unlock() }
        let visitor = try DouyinVisitor(value: bytes)
        guard KeychainHelper.store(service: serviceName, account: accountName, secret: bytes, allowedRange: allowedRange) else {
            throw LiveError.Storage
        }
        try visitor.apply()
        initialized = true
        damaged = false
    }

    public static func clear() throws {
        lock.lock()
        defer { lock.unlock() }
        guard KeychainHelper.remove(service: serviceName, account: accountName) else {
            throw LiveError.Storage
        }
        try douyinClearVisitor()
        initialized = true
        damaged = false
    }
}

public final class IOSAccountVault: AccountVault, @unchecked Sendable {
    public static let serviceName = "com.simple-live.app.account.v2"
    private static let allowedRange = 1...16384

    public init() {}

    public func load(site: String) -> Data? {
        KeychainHelper.load(service: Self.serviceName, account: site, allowedRange: Self.allowedRange)
    }

    public func store(site: String, secret: Data) -> Bool {
        KeychainHelper.store(service: Self.serviceName, account: site, secret: secret, allowedRange: Self.allowedRange)
    }

    public func remove(site: String) -> Bool {
        let removedV2 = KeychainHelper.remove(service: Self.serviceName, account: site)
        let removedLegacy: Bool
        switch site {
        case "bilibili":
            removedLegacy = IOSBiliVault().remove()
        case "douyin":
            removedLegacy = KeychainHelper.remove(service: DouyinVisitorStore.serviceName, account: "douyin_visitor_ttwid")
        default:
            removedLegacy = true
        }
        return removedV2 && removedLegacy
    }
}

public enum WebDavCredentialStore {
    public static let serviceName = "com.simple-live.app.webdav.v2"
    private static let accountName = "webdav_password"
    private static let allowedRange = 1...4096

    public static func loadPassword() -> Data? {
        KeychainHelper.load(service: serviceName, account: accountName, allowedRange: allowedRange)
    }

    public static func savePassword(_ secret: Data) -> Bool {
        if secret.isEmpty {
            return clearPassword()
        }
        return KeychainHelper.store(service: serviceName, account: accountName, secret: secret, allowedRange: allowedRange)
    }

    public static func clearPassword() -> Bool {
        KeychainHelper.remove(service: serviceName, account: accountName)
    }
}

@MainActor
@Observable
public final class AccountStore {
    public static let shared = AccountStore()
    public static let sites = ["bilibili", "douyu", "huya", "douyin"]

    public private(set) var snapshots: [AccountSnapshot] = sites.map {
        AccountSnapshot(site: $0, displayName: nil, userId: nil, visitorOnly: false, state: .loggedOut, verifiedAt: 0)
    }

    private let defaults = UserDefaults.standard
    private var initialized = false

    private init() {}

    private func savedKey(_ site: String) -> String { "account_saved_\(site)" }
    private func nameKey(_ site: String) -> String { "account_name_\(site)" }

    private func cachedName(for site: String) -> String? {
        defaults.string(forKey: nameKey(site)).flatMap { $0.isEmpty ? nil : $0 }
    }

    private func persistMeta(_ snapshot: AccountSnapshot) {
        switch snapshot.state {
        case .authenticated:
            defaults.set(true, forKey: savedKey(snapshot.site))
            defaults.set(snapshot.displayName ?? "", forKey: nameKey(snapshot.site))
        case .loggedOut:
            defaults.set(false, forKey: savedKey(snapshot.site))
            defaults.removeObject(forKey: nameKey(snapshot.site))
        default:
            if let name = snapshot.displayName, !name.isEmpty {
                defaults.set(name, forKey: nameKey(snapshot.site))
            }
        }
    }

    private func replaceSnapshot(_ snapshot: AccountSnapshot) {
        persistMeta(snapshot)
        if let idx = snapshots.firstIndex(where: { $0.site == snapshot.site }) {
            snapshots[idx] = snapshot
        } else {
            snapshots.append(snapshot)
        }
    }

    public func snapshot(for site: String) -> AccountSnapshot {
        snapshots.first(where: { $0.site == site })
            ?? AccountSnapshot(site: site, displayName: nil, userId: nil, visitorOnly: false, state: .loggedOut, verifiedAt: 0)
    }

    public func initialize() {
        guard !initialized else { return }
        initialized = true
        for site in Self.sites {
            let savedFlag = defaults.bool(forKey: savedKey(site))
            let cached = cachedName(for: site)
            Task.detached(priority: .utility) {
                let v2Data = IOSAccountVault().load(site: site)
                let hasV2 = (v2Data?.isEmpty == false)
                let legacyInfo = Self.loadLegacyIfPresent(site: site)
                guard hasV2 || savedFlag || legacyInfo != nil else { return }
                await Self.restoreSiteInBackground(site: site, cachedName: cached, hasV2: hasV2, legacyInfo: legacyInfo)
            }
        }
    }

    public func retryPending() {
        for site in Self.sites {
            let state = snapshot(for: site).state
            guard state == .pendingRetry || state == .storageUnavailable else { continue }
            let cached = cachedName(for: site)
            Task.detached(priority: .utility) {
                let v2Data = IOSAccountVault().load(site: site)
                let hasV2 = (v2Data?.isEmpty == false)
                let legacyInfo = hasV2 ? nil : Self.loadLegacyIfPresent(site: site)
                guard hasV2 || legacyInfo != nil else { return }
                await Self.restoreSiteInBackground(site: site, cachedName: cached, hasV2: hasV2, legacyInfo: legacyInfo)
            }
        }
    }

    private nonisolated static func loadLegacyIfPresent(site: String) -> Data? {
        switch site {
        case "bilibili":
            guard let data = IOSBiliVault().load(), !data.isEmpty else { return nil }
            return data
        case "douyin":
            guard let data = KeychainHelper.load(service: DouyinVisitorStore.serviceName, account: "douyin_visitor_ttwid", allowedRange: 1...1030),
                  !data.isEmpty else { return nil }
            return data
        default:
            return nil
        }
    }

    private nonisolated static func decodeLegacyBili(_ raw: Data) -> Data? {
        guard raw.count > 8 else { return nil }
        var mid: UInt64 = 0
        for byte in raw.prefix(8) {
            mid = (mid << 8) | UInt64(byte)
        }
        guard mid > 0 else { return nil }
        let ticketData = raw.dropFirst(8)
        guard let ticket = String(data: Data(ticketData), encoding: .utf8), !ticket.isEmpty else { return nil }
        return Data("SESSDATA=\(ticket); DedeUserID=\(mid)".utf8)
    }

    private static func restoreSiteInBackground(site: String, cachedName: String?, hasV2: Bool, legacyInfo: Data?) async {
        let result = await FFIWork.runResult { () -> AccountSnapshot in
            let req = SiteRequest()
            let vault = IOSAccountVault()
            if !hasV2, let legacy = legacyInfo {
                let cookie: Data?
                switch site {
                case "bilibili": cookie = decodeLegacyBili(legacy)
                case "douyin": cookie = legacy
                default: cookie = nil
                }
                guard let cookie else {
                    return AccountSnapshot(site: site, displayName: cachedName, userId: nil, visitorOnly: false, state: .expired, verifiedAt: 0)
                }
                do {
                    let snap = try req.accountLoginCookie(site: site, cookie: cookie, vault: vault)
                    if snap.state == .authenticated {
                        if site == "bilibili" {
                            _ = IOSBiliVault().remove()
                        } else if site == "douyin" {
                            _ = KeychainHelper.remove(service: DouyinVisitorStore.serviceName, account: "douyin_visitor_ttwid")
                        }
                    }
                    return snap
                } catch let error as LiveError {
                    let kind: AccountStateKind
                    switch error {
                    case .Expired: kind = .expired
                    case .Storage: kind = .storageUnavailable
                    default: kind = .pendingRetry
                    }
                    return AccountSnapshot(site: site, displayName: cachedName, userId: nil, visitorOnly: false, state: kind, verifiedAt: 0)
                }
            }
            return try req.accountRestore(site: site, vault: vault, cachedName: cachedName)
        }
        switch result {
        case .success(let snap):
            AccountStore.shared.replaceSnapshot(snap)
        case .failure:
            break
        }
    }

    public func loginCookie(site: String, cookie: Data, slot: RequestSlot) async throws -> AccountSnapshot {
        let snap = try await slot.run { req in
            try req.accountLoginCookie(site: site, cookie: cookie, vault: IOSAccountVault())
        }
        replaceSnapshot(snap)
        return snap
    }

    public func beginQr(site: String, slot: RequestSlot) async throws -> QrCodeData {
        try await slot.run { req in
            try req.accountQrBegin(site: site)
        }
    }

    public func pollQr(session: QrSession, site: String, slot: RequestSlot) async throws -> QrPollStatus {
        let status = try await slot.run { req in
            try req.accountQrPoll(qr: session, vault: IOSAccountVault())
        }
        if status == .confirmed {
            if let snap = try? accountSnapshot(site: site) {
                replaceSnapshot(snap)
            }
        }
        return status
    }

    public func verify(site: String, slot: RequestSlot) async throws -> AccountSnapshot {
        let cached = cachedName(for: site)
        let snap = try await slot.run { req in
            try req.accountVerify(site: site, vault: IOSAccountVault(), cachedName: cached)
        }
        replaceSnapshot(snap)
        return snap
    }

    public func acceptLanAccount(_ pending: PendingLanAccount) async throws -> AccountSnapshot {
        let snap = try await FFIWork.run {
            try pending.acceptAndSave(vault: IOSAccountVault())
        }
        replaceSnapshot(snap)
        return snap
    }

    public func signOut(site: String) async throws {
        try await FFIWork.run {
            try accountSignOut(site: site, vault: IOSAccountVault())
        }
        replaceSnapshot(AccountSnapshot(site: site, displayName: nil, userId: nil, visitorOnly: false, state: .loggedOut, verifiedAt: 0))
    }
}

private extension FFIWork {
    static func runResult<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async -> Result<T, Error> {
        await withCheckedContinuation { continuation in
            DispatchQueue.global(qos: .utility).async {
                do {
                    continuation.resume(returning: .success(try work()))
                } catch {
                    continuation.resume(returning: .failure(error))
                }
            }
        }
    }
}
