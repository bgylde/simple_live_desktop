import Foundation

/// Hosts Douyu's official WSS transport using Apple's URLSessionWebSocketTask (system TLS 1.2+ support).
public final class DouyuWebSocketTransport: NSObject, @unchecked Sendable {
    private let host: AndroidDouyu
    private let session: URLSession
    private let lock = NSLock()
    private var tasks: [Int64: URLSessionWebSocketTask] = [:]
    private var cancelled = false
    private var thread: Thread?

    public init(host: AndroidDouyu) {
        self.host = host
        let config = URLSessionConfiguration.ephemeral
        config.waitsForConnectivity = false
        self.session = URLSession(configuration: config)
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
        tasks.removeAll()
        lock.unlock()

        for task in openTasks {
            task.cancel(with: .normalClosure, reason: nil)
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
        lock.unlock()

        task.resume()
        host.opened(id: id)
        receiveLoop(id: id, task: task)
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
                let nsError = error as NSError
                let httpCode = (task.response as? HTTPURLResponse)?.statusCode ?? 0
                if httpCode >= 400 {
                    self.host.failed(id: id, status: Int32(httpCode), protocolError: false)
                } else if task.closeCode != .invalid {
                    self.host.closed(id: id, code: Int32(task.closeCode.rawValue))
                } else if nsError.code == NSURLErrorCancelled {
                    self.host.closed(id: id, code: 1000)
                } else {
                    self.host.failed(id: id, status: 503, protocolError: false)
                }
            }
        }
    }

    private func sendBytes(id: Int64, bytes: Data) {
        lock.lock()
        let task = tasks[id]
        lock.unlock()
        guard let task else { return }
        task.send(.data(bytes)) { [weak self] error in
            guard let self, error != nil else { return }
            self.lock.lock()
            let stillCurrent = !self.cancelled && self.tasks[id] === task
            self.lock.unlock()
            if stillCurrent {
                self.host.failed(id: id, status: 503, protocolError: false)
            }
        }
    }

    private func closeSocket(id: Int64) {
        lock.lock()
        let task = tasks.removeValue(forKey: id)
        lock.unlock()
        task?.cancel(with: .normalClosure, reason: nil)
    }
}
