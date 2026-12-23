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
