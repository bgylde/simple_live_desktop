import Foundation
import Network
import Security

/// Hosts Douyu's official WSS transport using URLSessionWebSocketTask with proper delegate open
/// confirmation, falling back to Network.framework (TLS 1.2 RSA-GCM enabled) when ATS/URLSession
/// rejects Douyu's non-PFS handshake.
public final class DouyuWebSocketTransport: NSObject, URLSessionWebSocketDelegate, @unchecked Sendable {
    private let host: AndroidDouyu
    private lazy var session: URLSession = {
        let config = URLSessionConfiguration.ephemeral
        config.waitsForConnectivity = false
        return URLSession(configuration: config, delegate: self, delegateQueue: nil)
    }()
    private let nwQueue = DispatchQueue(label: "com.simplelive.douyu.nw")
    private let lock = NSLock()
    private var tasks: [Int64: URLSessionWebSocketTask] = [:]
    private var taskIds: [ObjectIdentifier: Int64] = [:]
    private var openedIds: Set<Int64> = []
    private var connections: [Int64: NWConnection] = [:]
    private var fallbackTried: Set<Int64> = []
    private var cancelled = false
    private var thread: Thread?

    public init(host: AndroidDouyu) {
        self.host = host
        super.init()
    }

    public func start() {
        let worker = Thread { [weak self] in
            self?.runLoop()
        }
        worker.name = "com.simplelive.douyu.ws"
        thread = worker
        worker.start()
    }

    public func cancel() {
        lock.lock()
        guard !cancelled else {
            lock.unlock()
            return
        }
        cancelled = true
        let openTasks = Array(tasks.values)
        let openConnections = Array(connections.values)
        tasks.removeAll()
        taskIds.removeAll()
        connections.removeAll()
        openedIds.removeAll()
        lock.unlock()

        for task in openTasks {
            task.cancel(with: .normalClosure, reason: nil)
        }
        for connection in openConnections {
            connection.cancel()
        }
        session.invalidateAndCancel()
    }

    private func runLoop() {
        while true {
            lock.lock()
            let stopped = cancelled
            lock.unlock()
            if stopped { break }

            guard let action = host.nextAction() else {
                break
            }
            switch action {
            case .open(let id):
                openSocket(id: id)
            case .send(let id, let bytes):
                sendBytes(id: id, bytes: bytes)
            case .close(let id):
                closeSocket(id: id)
            }
        }
        cancel()
    }

    private func openSocket(id: Int64) {
        guard let url = URL(string: host.endpoint()) else {
            host.failed(id: id, status: 400, protocolError: true)
            return
        }
        let task = session.webSocketTask(with: url)
        task.maximumMessageSize = max(64 * 1024, Int(host.maxFrame()))
        lock.lock()
        guard !cancelled else {
            lock.unlock()
            task.cancel()
            return
        }
        tasks[id] = task
        taskIds[ObjectIdentifier(task)] = id
        lock.unlock()
        task.resume()
    }

    public func urlSession(
        _ session: URLSession,
        webSocketTask: URLSessionWebSocketTask,
        didOpenWithProtocol protocol: String?
    ) {
        lock.lock()
        guard let id = taskIds[ObjectIdentifier(webSocketTask)], !cancelled, tasks[id] === webSocketTask else {
            lock.unlock()
            return
        }
        openedIds.insert(id)
        lock.unlock()

        host.opened(id: id)
        receiveLoop(id: id, task: webSocketTask)
    }

    public func urlSession(
        _ session: URLSession,
        webSocketTask: URLSessionWebSocketTask,
        didCloseWith closeCode: URLSessionWebSocketTask.CloseCode,
        reason: Data?
    ) {
        lock.lock()
        let id = taskIds.removeValue(forKey: ObjectIdentifier(webSocketTask))
        if let id, tasks[id] === webSocketTask {
            tasks.removeValue(forKey: id)
            openedIds.remove(id)
        }
        let stopped = cancelled
        lock.unlock()
        guard let id, !stopped else { return }
        host.closed(id: id, code: Int32(closeCode.rawValue))
    }

    public func urlSession(
        _ session: URLSession,
        task: URLSessionTask,
        didCompleteWithError error: Error?
    ) {
        guard let error else { return }
        lock.lock()
        let key = ObjectIdentifier(task)
        guard let id = taskIds.removeValue(forKey: key), tasks[id] === task else {
            lock.unlock()
            return
        }
        tasks.removeValue(forKey: id)
        let wasOpened = openedIds.remove(id) != nil
        let canFallback = !wasOpened && !cancelled && !fallbackTried.contains(id) && Self.isTlsError(error)
        if canFallback {
            fallbackTried.insert(id)
        }
        let stopped = cancelled
        lock.unlock()
        guard !stopped else { return }

        if canFallback {
            openWithNetworkFramework(id: id)
            return
        }
        reportError(id: id, task: task as? URLSessionWebSocketTask, error: error)
    }

    private func receiveLoop(id: Int64, task: URLSessionWebSocketTask) {
        task.receive { [weak self] result in
            guard let self else { return }
            self.lock.lock()
            let stillCurrent = !self.cancelled && self.tasks[id] === task
            self.lock.unlock()
            guard stillCurrent else { return }

            switch result {
            case .success(let message):
                switch message {
                case .data(let data):
                    self.host.binary(id: id, bytes: data)
                case .string(let text):
                    if let data = text.data(using: .utf8) {
                        self.host.binary(id: id, bytes: data)
                    }
                @unknown default:
                    break
                }
                self.receiveLoop(id: id, task: task)

            case .failure(let error):
                self.lock.lock()
                if self.tasks[id] === task {
                    self.tasks.removeValue(forKey: id)
                    self.taskIds.removeValue(forKey: ObjectIdentifier(task))
                    self.openedIds.remove(id)
                }
                let stopped = self.cancelled
                self.lock.unlock()
                if !stopped {
                    self.reportError(id: id, task: task, error: error)
                }
            }
        }
    }

    private func openWithNetworkFramework(id: Int64) {
        guard let url = URL(string: host.endpoint()),
              let hostName = url.host
        else {
            host.failed(id: id, status: 400, protocolError: true)
            return
        }

        let tls = NWProtocolTLS.Options()
        sec_protocol_options_set_min_tls_protocol_version(tls.securityProtocolOptions, .TLSv12)
        sec_protocol_options_append_tls_ciphersuite_group(tls.securityProtocolOptions, .compatibility)
        if let rsa128 = tls_ciphersuite_t(rawValue: 0x009C) {
            sec_protocol_options_append_tls_ciphersuite(tls.securityProtocolOptions, rsa128) // TLS_RSA_WITH_AES_128_GCM_SHA256
        }
        if let rsa256 = tls_ciphersuite_t(rawValue: 0x009D) {
            sec_protocol_options_append_tls_ciphersuite(tls.securityProtocolOptions, rsa256) // TLS_RSA_WITH_AES_256_GCM_SHA384
        }
        sec_protocol_options_set_tls_server_name(tls.securityProtocolOptions, hostName)

        let wsOptions = NWProtocolWebSocket.Options()
        wsOptions.autoReplyPing = true
        wsOptions.maximumMessageSize = max(64 * 1024, Int(host.maxFrame()))

        let parameters = NWParameters(tls: tls, tcp: NWProtocolTCP.Options())
        parameters.defaultProtocolStack.applicationProtocols.insert(wsOptions, at: 0)
        // 使用 .url(url) 确保 NWProtocolWebSocket 正确携带 HTTP Upgrade 的请求路径与 Host 头。
        let connection = NWConnection(to: .url(url), using: parameters)

        lock.lock()
        guard !cancelled else {
            lock.unlock()
            connection.cancel()
            return
        }
        connections[id] = connection
        lock.unlock()

        connection.stateUpdateHandler = { [weak self, weak connection] state in
            guard let self, let connection else { return }
            self.lock.lock()
            let current = !self.cancelled && self.connections[id] === connection
            self.lock.unlock()
            guard current else { return }

            switch state {
            case .ready:
                self.lock.lock()
                self.openedIds.insert(id)
                self.lock.unlock()
                self.host.opened(id: id)
                self.receiveNetworkMessage(id: id, connection: connection)
            case .failed(let error):
                self.lock.lock()
                if self.connections[id] === connection {
                    self.connections.removeValue(forKey: id)
                    self.openedIds.remove(id)
                }
                self.lock.unlock()
                let isTls: Bool
                if case .tls = error { isTls = true } else { isTls = false }
                self.host.failed(id: id, status: isTls ? 495 : 503, protocolError: isTls)
            case .cancelled:
                self.lock.lock()
                if self.connections[id] === connection {
                    self.connections.removeValue(forKey: id)
                    self.openedIds.remove(id)
                }
                self.lock.unlock()
            default:
                break
            }
        }
        connection.start(queue: nwQueue)
    }

    private func receiveNetworkMessage(id: Int64, connection: NWConnection) {
        connection.receiveMessage { [weak self, weak connection] data, context, _, error in
            guard let self, let connection else { return }
            self.lock.lock()
            let current = !self.cancelled && self.connections[id] === connection
            self.lock.unlock()
            guard current else { return }

            if let data, !data.isEmpty {
                let isBinaryOrText = context?.protocolMetadata(definition: NWProtocolWebSocket.definition)
                    .flatMap { $0 as? NWProtocolWebSocket.Metadata }
                    .map { $0.opcode == .binary || $0.opcode == .text } ?? true
                if isBinaryOrText {
                    self.host.binary(id: id, bytes: data)
                }
            }
            if let meta = context?.protocolMetadata(definition: NWProtocolWebSocket.definition) as? NWProtocolWebSocket.Metadata,
               meta.opcode == .close {
                self.lock.lock()
                self.connections.removeValue(forKey: id)
                self.openedIds.remove(id)
                self.lock.unlock()
                let closeCode: Int32
                switch meta.closeCode {
                case .protocolCode(let defined):
                    closeCode = Int32(defined.rawValue)
                case .applicationCode(let code), .privateCode(let code):
                    closeCode = Int32(code)
                @unknown default:
                    closeCode = 1000
                }
                self.host.closed(id: id, code: closeCode)
                connection.cancel()
                return
            }
            if let error {
                self.lock.lock()
                self.connections.removeValue(forKey: id)
                self.openedIds.remove(id)
                self.lock.unlock()
                let isTls: Bool
                if case .tls = error { isTls = true } else { isTls = false }
                self.host.failed(id: id, status: isTls ? 495 : 503, protocolError: isTls)
                connection.cancel()
                return
            }
            self.receiveNetworkMessage(id: id, connection: connection)
        }
    }

    private func sendBytes(id: Int64, bytes: Data) {
        lock.lock()
        let task = tasks[id]
        let connection = connections[id]
        lock.unlock()
        if let task {
            task.send(.data(bytes)) { [weak self] error in
                guard let self, let error else { return }
                self.lock.lock()
                let stillCurrent = !self.cancelled && self.tasks[id] === task
                self.lock.unlock()
                if stillCurrent {
                    self.reportError(id: id, task: task, error: error)
                }
            }
            return
        }
        if let connection {
            let meta = NWProtocolWebSocket.Metadata(opcode: .binary)
            let context = NWConnection.ContentContext(identifier: "douyu-bin", metadata: [meta])
            connection.send(content: bytes, contentContext: context, isComplete: true, completion: .contentProcessed { [weak self] error in
                guard let self, error != nil else { return }
                self.lock.lock()
                let stillCurrent = !self.cancelled && self.connections[id] === connection
                self.lock.unlock()
                if stillCurrent {
                    self.host.failed(id: id, status: 503, protocolError: false)
                }
            })
        }
    }

    private func closeSocket(id: Int64) {
        lock.lock()
        let task = tasks.removeValue(forKey: id)
        if let task {
            taskIds.removeValue(forKey: ObjectIdentifier(task))
        }
        let connection = connections.removeValue(forKey: id)
        openedIds.remove(id)
        lock.unlock()
        task?.cancel(with: .normalClosure, reason: nil)
        connection?.cancel()
    }

    private func reportError(id: Int64, task: URLSessionWebSocketTask?, error: Error) {
        let nsError = error as NSError
        let httpCode = (task?.response as? HTTPURLResponse)?.statusCode ?? 0
        if httpCode >= 400 {
            host.failed(id: id, status: Int32(httpCode), protocolError: false)
        } else if let closeCode = task?.closeCode, closeCode != .invalid {
            host.closed(id: id, code: Int32(closeCode.rawValue))
        } else if nsError.code == NSURLErrorCancelled {
            host.closed(id: id, code: 1000)
        } else if Self.isTlsError(error) {
            host.failed(id: id, status: 495, protocolError: true)
        } else {
            host.failed(id: id, status: 503, protocolError: false)
        }
    }

    private static func isTlsError(_ error: Error) -> Bool {
        let nsError = error as NSError
        guard nsError.domain == NSURLErrorDomain else { return false }
        switch nsError.code {
        case NSURLErrorSecureConnectionFailed,
             NSURLErrorServerCertificateHasBadDate,
             NSURLErrorServerCertificateUntrusted,
             NSURLErrorServerCertificateHasUnknownRoot,
             NSURLErrorServerCertificateNotYetValid,
             NSURLErrorClientCertificateRejected,
             NSURLErrorClientCertificateRequired,
             NSURLErrorAppTransportSecurityRequiresSecureConnection:
            return true
        default:
            return false
        }
    }
}
