import Darwin
import Foundation

public struct ExplorerIpcMessage: Codable, Sendable {
    public var path: String?
    public init(path: String? = nil) { self.path = path }
}

public enum ExplorerIpc {
    public static func defaultSocketPath() -> URL {
        let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support", isDirectory: true)
        return appSupport
            .appendingPathComponent("MacExplorer", isDirectory: true)
            .appendingPathComponent("ipc.sock")
    }

    public static func trySend(_ msg: ExplorerIpcMessage, socketURL: URL = defaultSocketPath()) -> Bool {
        guard let data = try? JSONEncoder().encode(msg) else { return false }
        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return false }
        defer { Darwin.close(fd) }

        var noSigPipe: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &noSigPipe, socklen_t(MemoryLayout<Int32>.size))

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketURL.path.utf8)
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        guard pathBytes.count < maxLen else { return false }
        withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
            ptr.withMemoryRebound(to: CChar.self, capacity: maxLen) { cPtr in
                for i in 0..<pathBytes.count {
                    cPtr[i] = CChar(bitPattern: pathBytes[i])
                }
                cPtr[pathBytes.count] = 0
            }
        }

        let res = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                Darwin.connect(fd, saPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard res == 0 else { return false }

        return data.withUnsafeBytes { raw in
            var sent = 0
            while sent < raw.count {
                let n = Darwin.write(fd, raw.baseAddress!.advanced(by: sent), raw.count - sent)
                if n <= 0 { return false }
                sent += n
            }
            return true
        }
    }
}

public final class ExplorerIpcServer: @unchecked Sendable {
    private let socketURL: URL
    private let lock = NSLock()
    private var listenFd: Int32 = -1
    private var running = false
    private let onMessage: @Sendable (ExplorerIpcMessage) -> Void

    public init(socketURL: URL = ExplorerIpc.defaultSocketPath(), onMessage: @escaping @Sendable (ExplorerIpcMessage) -> Void) {
        self.socketURL = socketURL
        self.onMessage = onMessage
    }

    public func start() {
        lock.lock()
        let alreadyRunning = running
        lock.unlock()
        guard !alreadyRunning else { return }

        let dir = socketURL.deletingLastPathComponent()
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        unlink(socketURL.path)

        let fd = socket(AF_UNIX, SOCK_STREAM, 0)
        guard fd >= 0 else { return }

        var addr = sockaddr_un()
        addr.sun_family = sa_family_t(AF_UNIX)
        let pathBytes = Array(socketURL.path.utf8)
        let maxLen = MemoryLayout.size(ofValue: addr.sun_path)
        guard pathBytes.count < maxLen else {
            Darwin.close(fd)
            return
        }
        withUnsafeMutablePointer(to: &addr.sun_path) { ptr in
            ptr.withMemoryRebound(to: CChar.self, capacity: maxLen) { cPtr in
                for i in 0..<pathBytes.count {
                    cPtr[i] = CChar(bitPattern: pathBytes[i])
                }
                cPtr[pathBytes.count] = 0
            }
        }

        let bindRes = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                Darwin.bind(fd, saPtr, socklen_t(MemoryLayout<sockaddr_un>.size))
            }
        }
        guard bindRes == 0, Darwin.listen(fd, 16) == 0 else {
            Darwin.close(fd)
            return
        }
        chmod(socketURL.path, 0o600)

        lock.lock()
        if running {
            lock.unlock()
            Darwin.close(fd)
            return
        }
        listenFd = fd
        running = true
        lock.unlock()

        DispatchQueue.global(qos: .utility).async { [weak self] in
            while true {
                guard let self = self else { break }
                self.lock.lock()
                let isRunning = self.running
                let serverFd = self.listenFd
                self.lock.unlock()
                guard isRunning, serverFd >= 0 else { break }

                let client = Darwin.accept(serverFd, nil, nil)
                if client < 0 {
                    self.lock.lock()
                    let stillRunning = self.running
                    self.lock.unlock()
                    if !stillRunning { break }
                    if errno == EBADF || errno == EINVAL { break }
                    continue
                }

                var timeout = timeval(tv_sec: 2, tv_usec: 0)
                setsockopt(client, SOL_SOCKET, SO_RCVTIMEO, &timeout, socklen_t(MemoryLayout<timeval>.size))

                var buf = [UInt8](repeating: 0, count: 4096)
                var payload = Data()
                while payload.count < 64 * 1024 {
                    let n = Darwin.read(client, &buf, buf.count)
                    if n <= 0 { break }
                    payload.append(contentsOf: buf[0..<n])
                }
                Darwin.close(client)
                if let msg = try? JSONDecoder().decode(ExplorerIpcMessage.self, from: payload) {
                    self.onMessage(msg)
                }
            }
        }
    }

    public func stop() {
        lock.lock()
        let wasRunning = running
        running = false
        let fdToClose = listenFd
        listenFd = -1
        lock.unlock()

        if fdToClose >= 0 {
            Darwin.shutdown(fdToClose, SHUT_RDWR)
            Darwin.close(fdToClose)
        }
        if wasRunning || fdToClose >= 0 {
            unlink(socketURL.path)
        }
    }

    deinit {
        stop()
    }
}
