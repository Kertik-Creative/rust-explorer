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
    private var listenFd: Int32 = -1
    private var running = false
    private let onMessage: @Sendable (ExplorerIpcMessage) -> Void

    public init(socketURL: URL = ExplorerIpc.defaultSocketPath(), onMessage: @escaping @Sendable (ExplorerIpcMessage) -> Void) {
        self.socketURL = socketURL
        self.onMessage = onMessage
    }

    public func start() {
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

        listenFd = fd
        running = true

        DispatchQueue.global(qos: .utility).async { [weak self] in
            while let self = self, self.running {
                let client = Darwin.accept(fd, nil, nil)
                if client < 0 {
                    if !self.running { break }
                    continue
                }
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
        running = false
        if listenFd >= 0 {
            Darwin.shutdown(listenFd, SHUT_RDWR)
            Darwin.close(listenFd)
            listenFd = -1
        }
        unlink(socketURL.path)
    }

    deinit {
        stop()
    }
}
