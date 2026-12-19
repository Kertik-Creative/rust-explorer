import Darwin
import Foundation

public enum LanShare {
    public static let discoveryPort: UInt16 = 45777
    public static let defaultTcpPort: UInt16 = 45778
    public static let multicastAddr: String = "239.255.77.88"
    public static let magic: String = "rust-explorer-lan-v1"
    public static let maxHeaderBytes: Int = 64 * 1024
    public static let maxConcurrentConns: Int = 32
    public static let ioChunkBytes: Int = 64 * 1024
    public static let metadataTimeoutSecs: Int = 10
    public static let streamTimeoutSecs: Int = 30
    public static let clientHelloTimeoutSecs: Int = 5
    public static let peerTtlSecs: TimeInterval = 8.0
    public static let beaconIntervalSecs: TimeInterval = 2.0

    // Windows FILETIME epoch offset (seconds between 1601-01-01 and 1970-01-01)
    private static let filetimeUnixEpochDiffSecs: UInt64 = 11_644_473_600
    private static let filetimeTicksPerSec: UInt64 = 10_000_000

    public static func unixToFiletime(_ unixSeconds: TimeInterval) -> UInt64 {
        guard unixSeconds.isFinite, unixSeconds >= 0 else { return 0 }
        let secs = UInt64(unixSeconds)
        let frac = unixSeconds - Double(secs)
        let subTicks = UInt64(max(0.0, frac * Double(filetimeTicksPerSec)))
        let (totalSecs, ov1) = secs.addingReportingOverflow(filetimeUnixEpochDiffSecs)
        if ov1 { return 0 }
        let (ticks, ov2) = totalSecs.multipliedReportingOverflow(by: filetimeTicksPerSec)
        if ov2 { return 0 }
        let (result, ov3) = ticks.addingReportingOverflow(subTicks)
        return ov3 ? 0 : result
    }

    public static func filetimeToUnix(_ filetime: UInt64) -> TimeInterval {
        let epochTicks = filetimeUnixEpochDiffSecs * filetimeTicksPerSec
        guard filetime >= epochTicks else { return 0 }
        let diff = filetime - epochTicks
        return Double(diff) / Double(filetimeTicksPerSec)
    }

    public static func generateRandomHexId() -> String {
        var bytes = [UInt8](repeating: 0, count: 8)
        arc4random_buf(&bytes, bytes.count)
        return bytes.map { String(format: "%02x", $0) }.joined()
    }

    public static func generateSixDigitPin() -> String {
        let value = arc4random_uniform(1_000_000)
        return String(format: "%06u", value)
    }

    public static func constantTimeEqual(_ a: [UInt8], _ b: [UInt8]) -> Bool {
        var diff = a.count ^ b.count
        let maxLen = max(a.count, b.count)
        for i in 0..<maxLen {
            let ba: UInt8 = i < a.count ? a[i] : 0
            let bb: UInt8 = i < b.count ? b[i] : 0
            diff |= Int(ba ^ bb)
        }
        return diff == 0
    }

    public static func constantTimeEqual(_ a: String, _ b: String) -> Bool {
        constantTimeEqual(Array(a.utf8), Array(b.utf8))
    }

    public static func joinRelPath(_ base: String, _ child: String) -> String {
        let sep = CharacterSet(charactersIn: "/\\")
        let trimmedBase = base.trimmingCharacters(in: sep)
        let trimmedChild = child.trimmingCharacters(in: sep)
        if trimmedBase.isEmpty { return trimmedChild }
        if trimmedChild.isEmpty { return trimmedBase }
        return "\(trimmedBase)/\(trimmedChild)"
    }

    public static func popRelPath(_ relPath: String) -> String? {
        let sep = CharacterSet(charactersIn: "/\\")
        let trimmed = relPath.trimmingCharacters(in: sep)
        if trimmed.isEmpty { return nil }
        if let idx = trimmed.lastIndex(where: { $0 == "/" || $0 == "\\" }) {
            return String(trimmed[..<idx])
        }
        return ""
    }

    public static func shareLanURI(addr: String, shareId: String, relPath: String = "") -> String {
        let trimmed = relPath.trimmingCharacters(in: CharacterSet(charactersIn: "/\\"))
        if trimmed.isEmpty {
            return "lan://\(addr)/\(shareId)"
        }
        return "lan://\(addr)/\(shareId)/\(trimmed)"
    }

    public static func normalizeManualAddr(_ input: String) throws -> String {
        var trimmed = input.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.lowercased().hasPrefix("lan://") {
            trimmed = String(trimmed.dropFirst("lan://".count))
        }
        while trimmed.hasSuffix("/") {
            trimmed.removeLast()
        }
        let hostPort = trimmed.split(separator: "/", maxSplits: 1, omittingEmptySubsequences: false).first.map(String.init)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if hostPort.isEmpty {
            throw LanError.protocolError("Address cannot be empty.")
        }
        if hostPort.contains(":") {
            return hostPort
        }
        return "\(hostPort):\(defaultTcpPort)"
    }

    public static func resolveJailedPath(root: URL, relPath: String, mustExist: Bool) throws -> URL {
        if relPath.contains("\0") {
            throw LanError.invalidPath
        }
        if relPath.hasPrefix("/") || relPath.hasPrefix("\\") {
            throw LanError.invalidPath
        }
        let sep = CharacterSet(charactersIn: "/\\")
        let trimmed = relPath.trimmingCharacters(in: sep)

        guard let canonRootStr = realpathString(root.path) else {
            throw LanError.notFound
        }
        let canonRoot = canonRootStr.hasSuffix("/") && canonRootStr != "/"
            ? String(canonRootStr.dropLast())
            : canonRootStr

        if trimmed.isEmpty {
            if mustExist {
                return URL(fileURLWithPath: canonRoot, isDirectory: true)
            }
            throw LanError.invalidPath
        }

        let rawSegments = trimmed.split(omittingEmptySubsequences: false, whereSeparator: { $0 == "/" || $0 == "\\" })
        var cleanParts: [String] = []
        for rawSeg in rawSegments {
            let seg = String(rawSeg)
            if seg.isEmpty || seg == "." || seg == ".." {
                throw LanError.invalidPath
            }
            // Reject Windows drive letter prefixes like "C:" or invalid filename chars
            if seg.count == 2, seg.last == ":", seg.first!.isASCII && seg.first!.isLetter {
                throw LanError.invalidPath
            }
            if seg.contains("\\") || seg.contains(":") {
                throw LanError.invalidPath
            }
            if DirSnapshot.validateFilename(seg) != nil {
                throw LanError.invalidPath
            }
            cleanParts.append(seg)
        }

        var candidatePath = canonRoot
        for seg in cleanParts {
            if candidatePath == "/" {
                candidatePath = "/\(seg)"
            } else {
                candidatePath = "\(candidatePath)/\(seg)"
            }
        }

        func isInsideRoot(_ path: String) -> Bool {
            if path == canonRoot { return true }
            if canonRoot == "/" { return path.hasPrefix("/") }
            return path.hasPrefix(canonRoot + "/")
        }

        if mustExist {
            var st = stat()
            if lstat(candidatePath, &st) != 0 {
                if errno == ENOENT {
                    throw LanError.notFound
                }
                throw LanError.io(String(cString: strerror(errno)))
            }
            if (st.st_mode & S_IFMT) == S_IFLNK {
                throw LanError.invalidPath
            }
            guard let canonStr = realpathString(candidatePath) else {
                if errno == ENOENT {
                    throw LanError.notFound
                }
                throw LanError.io(String(cString: strerror(errno)))
            }
            guard isInsideRoot(canonStr) else {
                throw LanError.invalidPath
            }
            let isDir = (st.st_mode & S_IFMT) == S_IFDIR
            return URL(fileURLWithPath: canonStr, isDirectory: isDir)
        } else {
            let candidateURL = URL(fileURLWithPath: candidatePath)
            let parentPath = candidateURL.deletingLastPathComponent().path
            let fileName = candidateURL.lastPathComponent
            guard !fileName.isEmpty else {
                throw LanError.invalidPath
            }
            guard let canonParent = realpathString(parentPath) else {
                if errno == ENOENT {
                    throw LanError.notFound
                }
                throw LanError.io(String(cString: strerror(errno)))
            }
            guard isInsideRoot(canonParent) else {
                throw LanError.invalidPath
            }
            var st = stat()
            if lstat(candidatePath, &st) == 0 && (st.st_mode & S_IFMT) == S_IFLNK {
                throw LanError.invalidPath
            }
            let finalPath = canonParent == "/" ? "/\(fileName)" : "\(canonParent)/\(fileName)"
            return URL(fileURLWithPath: finalPath)
        }
    }

    public static func detectLocalIPv4() -> String {
        let fd = socket(AF_INET, SOCK_DGRAM, 0)
        guard fd >= 0 else { return "127.0.0.1" }
        defer { close(fd) }

        var remote = sockaddr_in()
        remote.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        remote.sin_family = sa_family_t(AF_INET)
        remote.sin_port = UInt16(80).bigEndian
        inet_pton(AF_INET, "192.0.2.1", &remote.sin_addr)

        let connRes = withUnsafePointer(to: &remote) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                connect(fd, saPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard connRes == 0 else { return "127.0.0.1" }

        var local = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let nameRes = withUnsafeMutablePointer(to: &local) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                getsockname(fd, saPtr, &len)
            }
        }
        guard nameRes == 0 else { return "127.0.0.1" }

        var buf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
        guard inet_ntop(AF_INET, &local.sin_addr, &buf, socklen_t(INET_ADDRSTRLEN)) != nil else {
            return "127.0.0.1"
        }
        let ip = String(cString: buf)
        if ip == "0.0.0.0" || ip == "127.0.0.1" || ip.isEmpty {
            return "127.0.0.1"
        }
        return ip
    }

    public static func localHostName() -> String {
        if let name = Host.current().localizedName?.trimmingCharacters(in: .whitespacesAndNewlines), !name.isEmpty {
            return name
        }
        let pName = ProcessInfo.processInfo.hostName.trimmingCharacters(in: .whitespacesAndNewlines)
        if !pName.isEmpty {
            return pName
        }
        return "Mac"
    }

    private static func realpathString(_ path: String) -> String? {
        guard let resolved = realpath(path, nil) else { return nil }
        defer { free(resolved) }
        return String(cString: resolved)
    }
}

// MARK: - Wire Models (exact Rust serde JSON schema)

public struct PublishedShareInfo: Codable, Equatable, Sendable {
    public var shareId: String
    public var name: String
    public var writable: Bool
    public var pinRequired: Bool

    enum CodingKeys: String, CodingKey {
        case shareId = "share_id"
        case name
        case writable
        case pinRequired = "pin_required"
    }

    public init(shareId: String, name: String, writable: Bool, pinRequired: Bool) {
        self.shareId = shareId
        self.name = name
        self.writable = writable
        self.pinRequired = pinRequired
    }

    public init(from cfg: SharedFolderConfig) {
        self.shareId = cfg.shareId
        self.name = cfg.name
        self.writable = cfg.writable
        self.pinRequired = cfg.hasPin
    }
}

public struct DiscoveredPeer: Codable, Equatable, Sendable {
    public var peerId: String
    public var hostName: String
    public var addr: String
    public var shares: [PublishedShareInfo]
    public var manual: Bool

    enum CodingKeys: String, CodingKey {
        case peerId = "peer_id"
        case hostName = "host_name"
        case addr
        case shares
        case manual
    }

    public init(peerId: String, hostName: String, addr: String, shares: [PublishedShareInfo], manual: Bool) {
        self.peerId = peerId
        self.hostName = hostName
        self.addr = addr
        self.shares = shares
        self.manual = manual
    }
}

public struct RemoteEntry: Codable, Equatable, Sendable {
    public var name: String
    public var size: UInt64
    public var modifiedFt: UInt64
    public var createdFt: UInt64
    public var isDir: Bool
    public var readonly: Bool

    enum CodingKeys: String, CodingKey {
        case name
        case size
        case modifiedFt = "modified_ft"
        case createdFt = "created_ft"
        case isDir = "is_dir"
        case readonly
    }

    public init(name: String, size: UInt64, modifiedFt: UInt64, createdFt: UInt64, isDir: Bool, readonly: Bool) {
        self.name = name
        self.size = size
        self.modifiedFt = modifiedFt
        self.createdFt = createdFt
        self.isDir = isDir
        self.readonly = readonly
    }

    public func toFileEntry(addr: String, shareId: String, relDir: String) -> FileEntry {
        let (stem, ext) = DirSnapshot.splitStemExt(name, isDir: isDir)
        _ = stem
        let childRel = LanShare.joinRelPath(relDir, name)
        var flags: EntryFlags = []
        if isDir { flags.insert(.dir) }
        if readonly { flags.insert(.readonly) }
        let modUnix = modifiedFt > 0 ? LanShare.filetimeToUnix(modifiedFt) : 0
        let crtUnix = createdFt > 0 ? LanShare.filetimeToUnix(createdFt) : 0
        let dummyURL = URL(string: "lan://\(addr)/\(shareId)") ?? URL(fileURLWithPath: "/")
        return FileEntry(
            name: name,
            ext: ext,
            relPath: childRel,
            size: isDir ? 0 : size,
            modifiedAt: modUnix,
            createdAt: crtUnix,
            flags: flags,
            fullURL: dummyURL
        )
    }
}

public enum LanErrorCode: String, Codable, Equatable, Sendable {
    case pinRequired = "PinRequired"
    case invalidPin = "InvalidPin"
    case readOnly = "ReadOnly"
    case notFound = "NotFound"
    case invalidPath = "InvalidPath"
    case io = "Io"
    case protocolError = "Protocol"
}

public enum LanError: Error, LocalizedError, Equatable, Sendable {
    case pinRequired
    case invalidPin
    case readOnly
    case notFound
    case invalidPath
    case io(String)
    case protocolError(String)

    public var code: LanErrorCode {
        switch self {
        case .pinRequired: return .pinRequired
        case .invalidPin: return .invalidPin
        case .readOnly: return .readOnly
        case .notFound: return .notFound
        case .invalidPath: return .invalidPath
        case .io: return .io
        case .protocolError: return .protocolError
        }
    }

    public static func from(code: LanErrorCode, message: String) -> LanError {
        switch code {
        case .pinRequired: return .pinRequired
        case .invalidPin: return .invalidPin
        case .readOnly: return .readOnly
        case .notFound: return .notFound
        case .invalidPath: return .invalidPath
        case .io: return .io(message)
        case .protocolError: return .protocolError(message)
        }
    }

    public var errorDescription: String? {
        switch self {
        case .pinRequired: return "A PIN is required to access this shared folder."
        case .invalidPin: return "The entered PIN is incorrect."
        case .readOnly: return "This shared folder is read-only."
        case .notFound: return "The requested shared folder or item was not found."
        case .invalidPath: return "The requested relative path is invalid."
        case .io(let msg): return "Network/file I/O error: \(msg)"
        case .protocolError(let msg): return "LAN protocol error: \(msg)"
        }
    }
}

public enum LanRequest: Codable, Equatable, Sendable {
    case hello
    case listDir(shareId: String, relPath: String, pin: String?)
    case downloadFile(shareId: String, relPath: String, pin: String?)
    case uploadFile(shareId: String, relPath: String, size: UInt64, pin: String?)
    case createDir(shareId: String, relPath: String, pin: String?)
    case rename(shareId: String, relPath: String, newName: String, pin: String?)
    case delete(shareId: String, relPath: String, pin: String?)

    enum CodingKeys: String, CodingKey {
        case op
        case shareId = "share_id"
        case relPath = "rel_path"
        case size
        case newName = "new_name"
        case pin
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let op = try c.decode(String.self, forKey: .op)
        switch op {
        case "Hello":
            self = .hello
        case "ListDir":
            self = .listDir(
                shareId: try c.decode(String.self, forKey: .shareId),
                relPath: try c.decode(String.self, forKey: .relPath),
                pin: try c.decodeIfPresent(String.self, forKey: .pin)
            )
        case "DownloadFile":
            self = .downloadFile(
                shareId: try c.decode(String.self, forKey: .shareId),
                relPath: try c.decode(String.self, forKey: .relPath),
                pin: try c.decodeIfPresent(String.self, forKey: .pin)
            )
        case "UploadFile":
            self = .uploadFile(
                shareId: try c.decode(String.self, forKey: .shareId),
                relPath: try c.decode(String.self, forKey: .relPath),
                size: try c.decode(UInt64.self, forKey: .size),
                pin: try c.decodeIfPresent(String.self, forKey: .pin)
            )
        case "CreateDir":
            self = .createDir(
                shareId: try c.decode(String.self, forKey: .shareId),
                relPath: try c.decode(String.self, forKey: .relPath),
                pin: try c.decodeIfPresent(String.self, forKey: .pin)
            )
        case "Rename":
            self = .rename(
                shareId: try c.decode(String.self, forKey: .shareId),
                relPath: try c.decode(String.self, forKey: .relPath),
                newName: try c.decode(String.self, forKey: .newName),
                pin: try c.decodeIfPresent(String.self, forKey: .pin)
            )
        case "Delete":
            self = .delete(
                shareId: try c.decode(String.self, forKey: .shareId),
                relPath: try c.decode(String.self, forKey: .relPath),
                pin: try c.decodeIfPresent(String.self, forKey: .pin)
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .op, in: c, debugDescription: "Unknown op: \(op)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .hello:
            try c.encode("Hello", forKey: .op)
        case .listDir(let shareId, let relPath, let pin):
            try c.encode("ListDir", forKey: .op)
            try c.encode(shareId, forKey: .shareId)
            try c.encode(relPath, forKey: .relPath)
            try c.encode(pin, forKey: .pin)
        case .downloadFile(let shareId, let relPath, let pin):
            try c.encode("DownloadFile", forKey: .op)
            try c.encode(shareId, forKey: .shareId)
            try c.encode(relPath, forKey: .relPath)
            try c.encode(pin, forKey: .pin)
        case .uploadFile(let shareId, let relPath, let size, let pin):
            try c.encode("UploadFile", forKey: .op)
            try c.encode(shareId, forKey: .shareId)
            try c.encode(relPath, forKey: .relPath)
            try c.encode(size, forKey: .size)
            try c.encode(pin, forKey: .pin)
        case .createDir(let shareId, let relPath, let pin):
            try c.encode("CreateDir", forKey: .op)
            try c.encode(shareId, forKey: .shareId)
            try c.encode(relPath, forKey: .relPath)
            try c.encode(pin, forKey: .pin)
        case .rename(let shareId, let relPath, let newName, let pin):
            try c.encode("Rename", forKey: .op)
            try c.encode(shareId, forKey: .shareId)
            try c.encode(relPath, forKey: .relPath)
            try c.encode(newName, forKey: .newName)
            try c.encode(pin, forKey: .pin)
        case .delete(let shareId, let relPath, let pin):
            try c.encode("Delete", forKey: .op)
            try c.encode(shareId, forKey: .shareId)
            try c.encode(relPath, forKey: .relPath)
            try c.encode(pin, forKey: .pin)
        }
    }
}

public enum LanResponse: Codable, Equatable, Sendable {
    case hello(peerId: String, hostName: String, shares: [PublishedShareInfo])
    case dirList(entries: [RemoteEntry], writable: Bool)
    case fileStream(size: UInt64)
    case ready
    case ok
    case error(code: LanErrorCode, message: String)

    enum CodingKeys: String, CodingKey {
        case status
        case peerId = "peer_id"
        case hostName = "host_name"
        case shares
        case entries
        case writable
        case size
        case code
        case message
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        let status = try c.decode(String.self, forKey: .status)
        switch status {
        case "Hello":
            self = .hello(
                peerId: try c.decode(String.self, forKey: .peerId),
                hostName: try c.decode(String.self, forKey: .hostName),
                shares: try c.decode([PublishedShareInfo].self, forKey: .shares)
            )
        case "DirList":
            self = .dirList(
                entries: try c.decode([RemoteEntry].self, forKey: .entries),
                writable: try c.decode(Bool.self, forKey: .writable)
            )
        case "FileStream":
            self = .fileStream(size: try c.decode(UInt64.self, forKey: .size))
        case "Ready":
            self = .ready
        case "Ok":
            self = .ok
        case "Error":
            self = .error(
                code: try c.decode(LanErrorCode.self, forKey: .code),
                message: try c.decode(String.self, forKey: .message)
            )
        default:
            throw DecodingError.dataCorruptedError(forKey: .status, in: c, debugDescription: "Unknown status: \(status)")
        }
    }

    public func encode(to encoder: Encoder) throws {
        var c = encoder.container(keyedBy: CodingKeys.self)
        switch self {
        case .hello(let peerId, let hostName, let shares):
            try c.encode("Hello", forKey: .status)
            try c.encode(peerId, forKey: .peerId)
            try c.encode(hostName, forKey: .hostName)
            try c.encode(shares, forKey: .shares)
        case .dirList(let entries, let writable):
            try c.encode("DirList", forKey: .status)
            try c.encode(entries, forKey: .entries)
            try c.encode(writable, forKey: .writable)
        case .fileStream(let size):
            try c.encode("FileStream", forKey: .status)
            try c.encode(size, forKey: .size)
        case .ready:
            try c.encode("Ready", forKey: .status)
        case .ok:
            try c.encode("Ok", forKey: .status)
        case .error(let code, let message):
            try c.encode("Error", forKey: .status)
            try c.encode(code, forKey: .code)
            try c.encode(message, forKey: .message)
        }
    }
}

public struct DiscoveryBeacon: Codable, Equatable, Sendable {
    public var magic: String
    public var peerId: String
    public var hostName: String
    public var tcpPort: UInt16
    public var shares: [PublishedShareInfo]

    enum CodingKeys: String, CodingKey {
        case magic
        case peerId = "peer_id"
        case hostName = "host_name"
        case tcpPort = "tcp_port"
        case shares
    }

    public init(magic: String, peerId: String, hostName: String, tcpPort: UInt16, shares: [PublishedShareInfo]) {
        self.magic = magic
        self.peerId = peerId
        self.hostName = hostName
        self.tcpPort = tcpPort
        self.shares = shares
    }
}

// MARK: - Socket Framing Helpers

private func setSocketTimeout(_ fd: Int32, seconds: Int) {
    var tv = timeval(tv_sec: seconds, tv_usec: 0)
    setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
    setsockopt(fd, SOL_SOCKET, SO_SNDTIMEO, &tv, socklen_t(MemoryLayout<timeval>.size))
}

private func setNoSigPipe(_ fd: Int32) {
    var one: Int32 = 1
    setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, socklen_t(MemoryLayout<Int32>.size))
}

private func writeAll(_ fd: Int32, bytes: UnsafeRawPointer, count: Int) throws {
    var sent = 0
    while sent < count {
        let n = send(fd, bytes.advanced(by: sent), count - sent, 0)
        if n > 0 {
            sent += n
        } else if n < 0 && errno == EINTR {
            continue
        } else {
            let msg = errno != 0 ? String(cString: strerror(errno)) : "Connection closed"
            throw LanError.io(msg)
        }
    }
}

private func readExact(_ fd: Int32, into buffer: UnsafeMutableRawPointer, count: Int) throws {
    var received = 0
    while received < count {
        let n = recv(fd, buffer.advanced(by: received), count - received, 0)
        if n > 0 {
            received += n
        } else if n == 0 {
            throw LanError.io("Unexpected EOF")
        } else if errno == EINTR {
            continue
        } else {
            throw LanError.io(String(cString: strerror(errno)))
        }
    }
}

private func writeJSONFrame<T: Encodable>(_ fd: Int32, message: T) throws {
    let data: Data
    do {
        data = try JSONEncoder().encode(message)
    } catch {
        throw LanError.protocolError(error.localizedDescription)
    }
    guard !data.isEmpty, data.count <= LanShare.maxHeaderBytes else {
        throw LanError.protocolError("Header exceeds maximum frame size.")
    }
    var beLen = UInt32(data.count).bigEndian
    try withUnsafeBytes(of: &beLen) { ptr in
        try writeAll(fd, bytes: ptr.baseAddress!, count: 4)
    }
    try data.withUnsafeBytes { ptr in
        try writeAll(fd, bytes: ptr.baseAddress!, count: data.count)
    }
}

private func readJSONFrame<T: Decodable>(_ fd: Int32, as type: T.Type) throws -> T {
    var lenBytes = [UInt8](repeating: 0, count: 4)
    try lenBytes.withUnsafeMutableBytes { ptr in
        try readExact(fd, into: ptr.baseAddress!, count: 4)
    }
    let len = Int(
        (UInt32(lenBytes[0]) << 24) |
        (UInt32(lenBytes[1]) << 16) |
        (UInt32(lenBytes[2]) << 8) |
        UInt32(lenBytes[3])
    )
    guard len > 0, len <= LanShare.maxHeaderBytes else {
        throw LanError.protocolError("Invalid frame length: \(len)")
    }
    var payload = Data(count: len)
    try payload.withUnsafeMutableBytes { ptr in
        try readExact(fd, into: ptr.baseAddress!, count: len)
    }
    do {
        return try JSONDecoder().decode(T.self, from: payload)
    } catch {
        throw LanError.protocolError(error.localizedDescription)
    }
}

private func sendLanError(_ fd: Int32, _ err: LanError) {
    let resp = LanResponse.error(code: err.code, message: err.errorDescription ?? err.code.rawValue)
    try? writeJSONFrame(fd, message: resp)
}

private func splitHostPort(_ addr: String) throws -> (String, UInt16) {
    guard let colonIdx = addr.lastIndex(of: ":") else {
        throw LanError.io("Invalid peer address: \(addr)")
    }
    let host = String(addr[..<colonIdx]).trimmingCharacters(in: .whitespacesAndNewlines)
    let portStr = String(addr[addr.index(after: colonIdx)...]).trimmingCharacters(in: .whitespacesAndNewlines)
    guard !host.isEmpty, let port = UInt16(portStr) else {
        throw LanError.io("Invalid peer address: \(addr)")
    }
    return (host, port)
}

private func connectClientSocket(addr: String, timeoutSecs: Int) throws -> Int32 {
    let (host, port) = try splitHostPort(addr)
    var hints = addrinfo()
    hints.ai_family = AF_INET
    hints.ai_socktype = SOCK_STREAM

    var resPtr: UnsafeMutablePointer<addrinfo>?
    let portStr = String(port)
    let status = getaddrinfo(host, portStr, &hints, &resPtr)
    guard status == 0, let first = resPtr else {
        throw LanError.io("Invalid peer address: \(addr)")
    }
    defer { freeaddrinfo(resPtr) }

    var lastErr = "Unable to connect to \(addr)"
    var cur: UnsafeMutablePointer<addrinfo>? = first
    while let ai = cur {
        let fd = socket(ai.pointee.ai_family, ai.pointee.ai_socktype, ai.pointee.ai_protocol)
        if fd >= 0 {
            setNoSigPipe(fd)
            // Non-blocking connect with poll timeout
            let origFlags = fcntl(fd, F_GETFL, 0)
            _ = fcntl(fd, F_SETFL, origFlags | O_NONBLOCK)

            let rc = connect(fd, ai.pointee.ai_addr, ai.pointee.ai_addrlen)
            var connected = (rc == 0)
            if !connected && errno == EINPROGRESS {
                var pfd = pollfd(fd: fd, events: Int16(POLLOUT), revents: 0)
                let pr = poll(&pfd, 1, Int32(timeoutSecs * 1000))
                if pr > 0 {
                    var soErr: Int32 = 0
                    var soLen = socklen_t(MemoryLayout<Int32>.size)
                    if getsockopt(fd, SOL_SOCKET, SO_ERROR, &soErr, &soLen) == 0 && soErr == 0 {
                        connected = true
                    } else if soErr != 0 {
                        lastErr = String(cString: strerror(soErr))
                    }
                } else if pr == 0 {
                    lastErr = "Connection timed out"
                } else {
                    lastErr = String(cString: strerror(errno))
                }
            } else if !connected {
                lastErr = String(cString: strerror(errno))
            }

            if connected {
                _ = fcntl(fd, F_SETFL, origFlags)
                setSocketTimeout(fd, seconds: timeoutSecs)
                return fd
            }
            close(fd)
        }
        cur = ai.pointee.ai_next
    }
    throw LanError.io(lastErr)
}

// MARK: - Server Access & Request Handling

private func verifyShareAccess(
    shares: [SharedFolderConfig],
    shareId: String,
    pin: String?,
    requireWrite: Bool
) throws -> SharedFolderConfig {
    guard let share = shares.first(where: { $0.shareId == shareId }) else {
        throw LanError.notFound
    }
    if let expected = share.pin, !expected.isEmpty {
        guard let provided = pin else {
            throw LanError.pinRequired
        }
        if !LanShare.constantTimeEqual(expected, provided) {
            throw LanError.invalidPin
        }
    }
    if requireWrite && !share.writable {
        throw LanError.readOnly
    }
    return share
}

private func metadataTimesAndReadonly(path: String, st: stat) -> (UInt64, UInt64, Bool) {
    let modSec = TimeInterval(st.st_mtimespec.tv_sec) + TimeInterval(st.st_mtimespec.tv_nsec) / 1_000_000_000.0
    let crtSec = TimeInterval(st.st_birthtimespec.tv_sec) + TimeInterval(st.st_birthtimespec.tv_nsec) / 1_000_000_000.0
    let modFt = LanShare.unixToFiletime(modSec)
    let crtFt = LanShare.unixToFiletime(crtSec)
    let readonly = (st.st_mode & 0o222) == 0
    _ = path
    return (modFt, crtFt, readonly)
}

private func handleClientConnection(
    fd: Int32,
    peerId: String,
    hostName: String,
    getShares: () -> [SharedFolderConfig]
) {
    defer { close(fd) }
    setNoSigPipe(fd)
    setSocketTimeout(fd, seconds: LanShare.metadataTimeoutSecs)

    let req: LanRequest
    do {
        req = try readJSONFrame(fd, as: LanRequest.self)
    } catch let err as LanError {
        sendLanError(fd, err)
        return
    } catch {
        sendLanError(fd, .protocolError(error.localizedDescription))
        return
    }

    let shares = getShares()

    switch req {
    case .hello:
        let published = shares.map { PublishedShareInfo(from: $0) }
        try? writeJSONFrame(fd, message: LanResponse.hello(peerId: peerId, hostName: hostName, shares: published))

    case .listDir(let shareId, let relPath, let pin):
        do {
            let share = try verifyShareAccess(shares: shares, shareId: shareId, pin: pin, requireWrite: false)
            let dirURL = try LanShare.resolveJailedPath(root: URL(fileURLWithPath: share.path), relPath: relPath, mustExist: true)
            let fm = FileManager.default
            let names = try fm.contentsOfDirectory(atPath: dirURL.path)
            var entries: [RemoteEntry] = []
            entries.reserveCapacity(names.count)
            for name in names {
                let itemPath = dirURL.appendingPathComponent(name).path
                var st = stat()
                guard lstat(itemPath, &st) == 0 else { continue }
                if (st.st_mode & S_IFMT) == S_IFLNK { continue }
                let isDir = (st.st_mode & S_IFMT) == S_IFDIR
                let size: UInt64 = isDir ? 0 : UInt64(max(0, st.st_size))
                let (modFt, crtFt, readonly) = metadataTimesAndReadonly(path: itemPath, st: st)
                entries.append(RemoteEntry(
                    name: name,
                    size: size,
                    modifiedFt: modFt,
                    createdFt: crtFt,
                    isDir: isDir,
                    readonly: readonly
                ))
            }
            try? writeJSONFrame(fd, message: LanResponse.dirList(entries: entries, writable: share.writable))
        } catch let err as LanError {
            sendLanError(fd, err)
        } catch {
            sendLanError(fd, .io(error.localizedDescription))
        }

    case .downloadFile(let shareId, let relPath, let pin):
        do {
            let share = try verifyShareAccess(shares: shares, shareId: shareId, pin: pin, requireWrite: false)
            let fileURL = try LanShare.resolveJailedPath(root: URL(fileURLWithPath: share.path), relPath: relPath, mustExist: true)
            var st = stat()
            guard stat(fileURL.path, &st) == 0 else {
                sendLanError(fd, .io(String(cString: strerror(errno))))
                return
            }
            guard (st.st_mode & S_IFMT) == S_IFREG else {
                sendLanError(fd, .invalidPath)
                return
            }
            guard let fileHandle = FileHandle(forReadingAtPath: fileURL.path) else {
                sendLanError(fd, .io("Failed to open file for reading."))
                return
            }
            defer { try? fileHandle.close() }
            let size = UInt64(max(0, st.st_size))
            try writeJSONFrame(fd, message: LanResponse.fileStream(size: size))
            setSocketTimeout(fd, seconds: LanShare.streamTimeoutSecs)
            var remaining = size
            while remaining > 0 {
                let toRead = Int(min(remaining, UInt64(LanShare.ioChunkBytes)))
                guard let chunk = try fileHandle.read(upToCount: toRead), !chunk.isEmpty else {
                    break
                }
                try chunk.withUnsafeBytes { ptr in
                    try writeAll(fd, bytes: ptr.baseAddress!, count: chunk.count)
                }
                remaining -= UInt64(chunk.count)
            }
        } catch let err as LanError {
            sendLanError(fd, err)
        } catch {
            sendLanError(fd, .io(error.localizedDescription))
        }

    case .uploadFile(let shareId, let relPath, let size, let pin):
        var partPath: String?
        do {
            let share = try verifyShareAccess(shares: shares, shareId: shareId, pin: pin, requireWrite: true)
            let destURL = try LanShare.resolveJailedPath(root: URL(fileURLWithPath: share.path), relPath: relPath, mustExist: false)
            let partName = ".\(destURL.lastPathComponent).\(LanShare.generateRandomHexId()).part"
            let partURL = destURL.deletingLastPathComponent().appendingPathComponent(partName)
            let outFd = open(partURL.path, O_WRONLY | O_CREAT | O_EXCL, 0o644)
            guard outFd >= 0 else {
                sendLanError(fd, .io(String(cString: strerror(errno))))
                return
            }
            partPath = partURL.path
            var outClosed = false
            defer {
                if !outClosed { close(outFd) }
            }

            try writeJSONFrame(fd, message: LanResponse.ready)
            setSocketTimeout(fd, seconds: LanShare.streamTimeoutSecs)

            var remaining = size
            var buf = [UInt8](repeating: 0, count: LanShare.ioChunkBytes)
            while remaining > 0 {
                let toRead = Int(min(remaining, UInt64(buf.count)))
                try buf.withUnsafeMutableBytes { ptr in
                    try readExact(fd, into: ptr.baseAddress!, count: toRead)
                }
                var written = 0
                while written < toRead {
                    let n = buf.withUnsafeBytes { ptr in
                        write(outFd, ptr.baseAddress!.advanced(by: written), toRead - written)
                    }
                    if n > 0 {
                        written += n
                    } else if n < 0 && errno == EINTR {
                        continue
                    } else {
                        throw LanError.io(String(cString: strerror(errno)))
                    }
                }
                remaining -= UInt64(toRead)
            }

            close(outFd)
            outClosed = true

            if Darwin.rename(partURL.path, destURL.path) != 0 {
                throw LanError.io(String(cString: strerror(errno)))
            }
            partPath = nil
            try? writeJSONFrame(fd, message: LanResponse.ok)
        } catch let err as LanError {
            if let p = partPath { unlink(p) }
            sendLanError(fd, err)
        } catch {
            if let p = partPath { unlink(p) }
            sendLanError(fd, .io(error.localizedDescription))
        }

    case .createDir(let shareId, let relPath, let pin):
        do {
            let share = try verifyShareAccess(shares: shares, shareId: shareId, pin: pin, requireWrite: true)
            let targetURL = try LanShare.resolveJailedPath(root: URL(fileURLWithPath: share.path), relPath: relPath, mustExist: false)
            if mkdir(targetURL.path, 0o755) != 0 {
                throw LanError.io(String(cString: strerror(errno)))
            }
            try? writeJSONFrame(fd, message: LanResponse.ok)
        } catch let err as LanError {
            sendLanError(fd, err)
        } catch {
            sendLanError(fd, .io(error.localizedDescription))
        }

    case .rename(let shareId, let relPath, let newName, let pin):
        do {
            if DirSnapshot.validateFilename(newName) != nil || newName.contains("\\") || newName.contains(":") {
                throw LanError.invalidPath
            }
            let share = try verifyShareAccess(shares: shares, shareId: shareId, pin: pin, requireWrite: true)
            let rootURL = URL(fileURLWithPath: share.path)
            let srcURL = try LanShare.resolveJailedPath(root: rootURL, relPath: relPath, mustExist: true)
            let parentRel = LanShare.popRelPath(relPath) ?? ""
            let dstRel = LanShare.joinRelPath(parentRel, newName)
            let dstURL = try LanShare.resolveJailedPath(root: rootURL, relPath: dstRel, mustExist: false)
            if rename(srcURL.path, dstURL.path) != 0 {
                throw LanError.io(String(cString: strerror(errno)))
            }
            try? writeJSONFrame(fd, message: LanResponse.ok)
        } catch let err as LanError {
            sendLanError(fd, err)
        } catch {
            sendLanError(fd, .io(error.localizedDescription))
        }

    case .delete(let shareId, let relPath, let pin):
        do {
            let share = try verifyShareAccess(shares: shares, shareId: shareId, pin: pin, requireWrite: true)
            if relPath.trimmingCharacters(in: CharacterSet(charactersIn: "/\\")).isEmpty {
                throw LanError.invalidPath
            }
            let targetURL = try LanShare.resolveJailedPath(root: URL(fileURLWithPath: share.path), relPath: relPath, mustExist: true)
            try FileManager.default.removeItem(at: targetURL)
            try? writeJSONFrame(fd, message: LanResponse.ok)
        } catch let err as LanError {
            sendLanError(fd, err)
        } catch {
            sendLanError(fd, .io(error.localizedDescription))
        }
    }
}

// MARK: - LanShareService

public final class LanShareService: @unchecked Sendable {
    private struct PeerRecord {
        var peer: DiscoveredPeer
        var lastSeen: Date
    }

    public let peerId: String
    public let hostName: String
    public let localIp: String
    public let tcpPort: UInt16

    private let lock = NSLock()
    private var localSharesStorage: [SharedFolderConfig]
    private var peersStorage: [String: PeerRecord] = [:]
    private var stopFlag = false
    private var beaconDirty = true
    private var activeConns = 0
    private var listenFd: Int32 = -1
    private var udpFd: Int32 = -1
    private var workerGroup = DispatchGroup()
    private let onPeersChanged: @Sendable () -> Void

    private init(
        peerId: String,
        hostName: String,
        localIp: String,
        tcpPort: UInt16,
        listenFd: Int32,
        initialShares: [SharedFolderConfig],
        enableDiscovery: Bool,
        onPeersChanged: @escaping @Sendable () -> Void
    ) {
        self.peerId = peerId
        self.hostName = hostName
        self.localIp = localIp
        self.tcpPort = tcpPort
        self.listenFd = listenFd
        self.localSharesStorage = initialShares
        self.onPeersChanged = onPeersChanged

        startAcceptLoop()
        if enableDiscovery {
            startDiscoveryLoop()
        }
    }

    deinit {
        shutdown()
    }

    public static func start(
        initialShares: [SharedFolderConfig],
        onPeersChanged: @escaping @Sendable () -> Void
    ) throws -> LanShareService {
        try startInner(
            loopbackOnly: false,
            preferredPort: LanShare.defaultTcpPort,
            enableDiscovery: true,
            initialShares: initialShares,
            onPeersChanged: onPeersChanged
        )
    }

    public static func startForTest(
        tcpPort: UInt16 = 0,
        enableDiscovery: Bool = false,
        initialShares: [SharedFolderConfig],
        onPeersChanged: @escaping @Sendable () -> Void = {}
    ) throws -> LanShareService {
        try startInner(
            loopbackOnly: true,
            preferredPort: tcpPort,
            enableDiscovery: enableDiscovery,
            initialShares: initialShares,
            onPeersChanged: onPeersChanged
        )
    }

    private static func bindTcpListener(ip: String, port: UInt16) -> (Int32, UInt16)? {
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { return nil }
        var reuse: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &reuse, socklen_t(MemoryLayout<Int32>.size))
        setNoSigPipe(fd)

        var addr = sockaddr_in()
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_port = port.bigEndian
        inet_pton(AF_INET, ip, &addr.sin_addr)

        let bindRes = withUnsafePointer(to: &addr) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                bind(fd, saPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
            }
        }
        guard bindRes == 0, listen(fd, 64) == 0 else {
            close(fd)
            return nil
        }

        var bound = sockaddr_in()
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let nameRes = withUnsafeMutablePointer(to: &bound) { ptr in
            ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                getsockname(fd, saPtr, &len)
            }
        }
        guard nameRes == 0 else {
            close(fd)
            return nil
        }
        return (fd, UInt16(bigEndian: bound.sin_port))
    }

    private static func startInner(
        loopbackOnly: Bool,
        preferredPort: UInt16,
        enableDiscovery: Bool,
        initialShares: [SharedFolderConfig],
        onPeersChanged: @escaping @Sendable () -> Void
    ) throws -> LanShareService {
        let bindIp = loopbackOnly ? "127.0.0.1" : "0.0.0.0"
        guard let (fd, actualPort) = bindTcpListener(ip: bindIp, port: preferredPort)
                ?? bindTcpListener(ip: bindIp, port: 0) else {
            throw LanError.io("Failed to bind LAN share TCP listener.")
        }
        let origFlags = fcntl(fd, F_GETFL, 0)
        _ = fcntl(fd, F_SETFL, origFlags | O_NONBLOCK)

        let localIp = loopbackOnly ? "127.0.0.1" : LanShare.detectLocalIPv4()
        let peerId = LanShare.generateRandomHexId()
        let hostName = LanShare.localHostName()
        return LanShareService(
            peerId: peerId,
            hostName: hostName,
            localIp: localIp,
            tcpPort: actualPort,
            listenFd: fd,
            initialShares: initialShares,
            enableDiscovery: enableDiscovery,
            onPeersChanged: onPeersChanged
        )
    }

    private func isStopped() -> Bool {
        lock.lock()
        let s = stopFlag
        lock.unlock()
        return s
    }

    private func startAcceptLoop() {
        workerGroup.enter()
        let queue = DispatchQueue(label: "mac-explorer.lan.tcp-accept", qos: .utility)
        queue.async { [weak self] in
            defer { self?.workerGroup.leave() }
            while let self = self, !self.isStopped() {
                self.lock.lock()
                let lfd = self.listenFd
                self.lock.unlock()
                if lfd < 0 { break }

                var pfd = pollfd(fd: lfd, events: Int16(POLLIN), revents: 0)
                let pr = poll(&pfd, 1, 100)
                if pr <= 0 { continue }

                var clientAddr = sockaddr_in()
                var clientLen = socklen_t(MemoryLayout<sockaddr_in>.size)
                let cfd = withUnsafeMutablePointer(to: &clientAddr) { ptr in
                    ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                        accept(lfd, saPtr, &clientLen)
                    }
                }
                if cfd < 0 { continue }

                let origFlags = fcntl(cfd, F_GETFL, 0)
                if origFlags >= 0 {
                    _ = fcntl(cfd, F_SETFL, origFlags & ~O_NONBLOCK)
                }

                self.lock.lock()
                if self.activeConns >= LanShare.maxConcurrentConns {
                    self.lock.unlock()
                    close(cfd)
                    continue
                }
                self.activeConns += 1
                self.lock.unlock()

                let pid = self.peerId
                let hname = self.hostName
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    defer {
                        if let self = self {
                            self.lock.lock()
                            self.activeConns = max(0, self.activeConns - 1)
                            self.lock.unlock()
                        }
                    }
                    handleClientConnection(fd: cfd, peerId: pid, hostName: hname) {
                        self?.localShares() ?? []
                    }
                }
            }
        }
    }

    private func bindDiscoverySocket() -> Int32 {
        func makeSocket(port: UInt16, joinMulticast: Bool) -> Int32 {
            let fd = socket(AF_INET, SOCK_DGRAM, 0)
            guard fd >= 0 else { return -1 }

            var one: Int32 = 1
            setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, socklen_t(MemoryLayout<Int32>.size))
            setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one, socklen_t(MemoryLayout<Int32>.size))
            setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &one, socklen_t(MemoryLayout<Int32>.size))
            setNoSigPipe(fd)

            var loopByte: UInt8 = 1
            setsockopt(fd, IPPROTO_IP, IP_MULTICAST_LOOP, &loopByte, socklen_t(MemoryLayout<UInt8>.size))

            var addr = sockaddr_in()
            addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            addr.sin_family = sa_family_t(AF_INET)
            addr.sin_port = port.bigEndian
            addr.sin_addr.s_addr = INADDR_ANY

            let bindRes = withUnsafePointer(to: &addr) { ptr in
                ptr.withMemoryRebound(to: sockaddr.self, capacity: 1) { saPtr in
                    bind(fd, saPtr, socklen_t(MemoryLayout<sockaddr_in>.size))
                }
            }
            guard bindRes == 0 else {
                close(fd)
                return -1
            }

            if joinMulticast {
                var mreq = ip_mreq()
                inet_pton(AF_INET, LanShare.multicastAddr, &mreq.imr_multiaddr)
                mreq.imr_interface.s_addr = INADDR_ANY
                _ = setsockopt(fd, IPPROTO_IP, IP_ADD_MEMBERSHIP, &mreq, socklen_t(MemoryLayout<ip_mreq>.size))
            }
            return fd
        }

        let primary = makeSocket(port: LanShare.discoveryPort, joinMulticast: true)
        if primary >= 0 { return primary }
        return makeSocket(port: 0, joinMulticast: false)
    }

    private func startDiscoveryLoop() {
        let fd = bindDiscoverySocket()
        guard fd >= 0 else { return }
        lock.lock()
        self.udpFd = fd
        lock.unlock()

        workerGroup.enter()
        let queue = DispatchQueue(label: "mac-explorer.lan.udp-discovery", qos: .utility)
        queue.async { [weak self] in
            defer { self?.workerGroup.leave() }

            var mcastAddr = sockaddr_in()
            mcastAddr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            mcastAddr.sin_family = sa_family_t(AF_INET)
            mcastAddr.sin_port = LanShare.discoveryPort.bigEndian
            inet_pton(AF_INET, LanShare.multicastAddr, &mcastAddr.sin_addr)

            var bcastAddr = sockaddr_in()
            bcastAddr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
            bcastAddr.sin_family = sa_family_t(AF_INET)
            bcastAddr.sin_port = LanShare.discoveryPort.bigEndian
            bcastAddr.sin_addr.s_addr = INADDR_BROADCAST

            var recvBuf = [UInt8](repeating: 0, count: 32 * 1024)
            var lastBeacon = Date.distantPast

            while let self = self, !self.isStopped() {
                self.lock.lock()
                let dirty = self.beaconDirty
                if dirty { self.beaconDirty = false }
                let curFd = self.udpFd
                self.lock.unlock()
                if curFd < 0 { break }

                if dirty || Date().timeIntervalSince(lastBeacon) >= LanShare.beaconIntervalSecs {
                    let published = self.localShares().map { PublishedShareInfo(from: $0) }
                    let beacon = DiscoveryBeacon(
                        magic: LanShare.magic,
                        peerId: self.peerId,
                        hostName: self.hostName,
                        tcpPort: self.tcpPort,
                        shares: published
                    )
                    if let data = try? JSONEncoder().encode(beacon) {
                        data.withUnsafeBytes { ptr in
                            guard let base = ptr.baseAddress else { return }
                            withUnsafePointer(to: &mcastAddr) { ap in
                                ap.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                                    _ = sendto(curFd, base, data.count, 0, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
                                }
                            }
                            withUnsafePointer(to: &bcastAddr) { ap in
                                ap.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                                    _ = sendto(curFd, base, data.count, 0, sa, socklen_t(MemoryLayout<sockaddr_in>.size))
                                }
                            }
                        }
                    }
                    lastBeacon = Date()
                }

                var pfd = pollfd(fd: curFd, events: Int16(POLLIN), revents: 0)
                let pr = poll(&pfd, 1, 200)
                if pr > 0 && (pfd.revents & Int16(POLLIN)) != 0 {
                    var srcAddr = sockaddr_in()
                    var srcLen = socklen_t(MemoryLayout<sockaddr_in>.size)
                    let n = recvBuf.withUnsafeMutableBytes { bufPtr in
                        withUnsafeMutablePointer(to: &srcAddr) { ap in
                            ap.withMemoryRebound(to: sockaddr.self, capacity: 1) { sa in
                                recvfrom(curFd, bufPtr.baseAddress, bufPtr.count, 0, sa, &srcLen)
                            }
                        }
                    }
                    if n > 0 {
                        let data = Data(recvBuf[0..<n])
                        if let beacon = try? JSONDecoder().decode(DiscoveryBeacon.self, from: data),
                           beacon.magic == LanShare.magic,
                           beacon.peerId != self.peerId {
                            var ipBuf = [CChar](repeating: 0, count: Int(INET_ADDRSTRLEN))
                            if inet_ntop(AF_INET, &srcAddr.sin_addr, &ipBuf, socklen_t(INET_ADDRSTRLEN)) != nil {
                                let srcIp = String(cString: ipBuf)
                                let addr = "\(srcIp):\(beacon.tcpPort)"
                                let incoming = DiscoveredPeer(
                                    peerId: beacon.peerId,
                                    hostName: beacon.hostName,
                                    addr: addr,
                                    shares: beacon.shares,
                                    manual: false
                                )
                                var changed = false
                                self.lock.lock()
                                let existing = self.peersStorage[beacon.peerId]
                                let preservedManual = existing?.peer.manual ?? false
                                var stored = incoming
                                stored.manual = preservedManual
                                if existing?.peer != stored {
                                    changed = true
                                }
                                self.peersStorage[beacon.peerId] = PeerRecord(peer: stored, lastSeen: Date())
                                self.lock.unlock()
                                if changed {
                                    self.onPeersChanged()
                                }
                            }
                        }
                    }
                }

                // Expire stale auto-discovered peers (manual peers never expire)
                let now = Date()
                var expiredAny = false
                self.lock.lock()
                let before = self.peersStorage.count
                self.peersStorage = self.peersStorage.filter { _, rec in
                    rec.peer.manual || now.timeIntervalSince(rec.lastSeen) <= LanShare.peerTtlSecs
                }
                expiredAny = (self.peersStorage.count != before)
                self.lock.unlock()
                if expiredAny {
                    self.onPeersChanged()
                }
            }
        }
    }

    public func localAddrDisplay() -> String {
        "\(localIp):\(tcpPort)"
    }

    public func shareLanURI(shareId: String, relPath: String = "") -> String {
        LanShare.shareLanURI(addr: localAddrDisplay(), shareId: shareId, relPath: relPath)
    }

    public func localShares() -> [SharedFolderConfig] {
        lock.lock()
        let copy = localSharesStorage
        lock.unlock()
        return copy
    }

    public func setLocalShares(_ shares: [SharedFolderConfig]) {
        lock.lock()
        localSharesStorage = shares
        beaconDirty = true
        lock.unlock()
    }

    public func findShare(byPath path: String) -> SharedFolderConfig? {
        let key = URL(fileURLWithPath: path).standardizedFileURL.path.lowercased()
        lock.lock()
        let found = localSharesStorage.first {
            URL(fileURLWithPath: $0.path).standardizedFileURL.path.lowercased() == key
        }
        lock.unlock()
        return found
    }

    @discardableResult
    public func upsertShare(path: String, name: String? = nil, writable: Bool, pin: String?) -> SharedFolderConfig {
        let stdPath = URL(fileURLWithPath: path).standardizedFileURL.path
        let key = stdPath.lowercased()
        let fallbackName = URL(fileURLWithPath: stdPath).lastPathComponent
        let cleanName = (name?.trimmingCharacters(in: .whitespacesAndNewlines)).flatMap { $0.isEmpty ? nil : $0 }
            ?? (fallbackName.isEmpty ? stdPath : fallbackName)
        let cleanPin = pin.flatMap { $0.isEmpty ? nil : $0 }

        lock.lock()
        let result: SharedFolderConfig
        if let idx = localSharesStorage.firstIndex(where: {
            URL(fileURLWithPath: $0.path).standardizedFileURL.path.lowercased() == key
        }) {
            localSharesStorage[idx].name = cleanName
            localSharesStorage[idx].writable = writable
            localSharesStorage[idx].pin = cleanPin
            result = localSharesStorage[idx]
        } else {
            let cfg = SharedFolderConfig(
                shareId: LanShare.generateRandomHexId(),
                path: stdPath,
                name: cleanName,
                writable: writable,
                pin: cleanPin
            )
            localSharesStorage.append(cfg)
            result = cfg
        }
        beaconDirty = true
        lock.unlock()
        return result
    }

    @discardableResult
    public func removeShare(byPath path: String) -> Bool {
        let key = URL(fileURLWithPath: path).standardizedFileURL.path.lowercased()
        lock.lock()
        let before = localSharesStorage.count
        localSharesStorage.removeAll {
            URL(fileURLWithPath: $0.path).standardizedFileURL.path.lowercased() == key
        }
        let removed = localSharesStorage.count != before
        if removed { beaconDirty = true }
        lock.unlock()
        return removed
    }

    @discardableResult
    public func removeShare(byId shareId: String) -> Bool {
        lock.lock()
        let before = localSharesStorage.count
        localSharesStorage.removeAll { $0.shareId == shareId }
        let removed = localSharesStorage.count != before
        if removed { beaconDirty = true }
        lock.unlock()
        return removed
    }

    public func peers() -> [DiscoveredPeer] {
        lock.lock()
        var list = peersStorage.values.map { $0.peer }
        lock.unlock()
        list.sort { a, b in
            let cmp = a.hostName.lowercased().compare(b.hostName.lowercased())
            if cmp != .orderedSame { return cmp == .orderedAscending }
            return a.addr < b.addr
        }
        return list
    }

    public func connectManualPeer(_ addrInput: String) throws -> DiscoveredPeer {
        let addr = try LanShare.normalizeManualAddr(addrInput)
        var peer = try LanShare.hello(addr: addr)
        peer.manual = true
        lock.lock()
        peersStorage[peer.peerId] = PeerRecord(peer: peer, lastSeen: Date())
        lock.unlock()
        onPeersChanged()
        return peer
    }

    public func shutdown() {
        lock.lock()
        if stopFlag {
            lock.unlock()
            return
        }
        stopFlag = true
        let lfd = listenFd
        listenFd = -1
        let ufd = udpFd
        udpFd = -1
        lock.unlock()

        if lfd >= 0 { close(lfd) }
        if ufd >= 0 { close(ufd) }
        _ = workerGroup.wait(timeout: .now() + 2.0)
    }
}

// MARK: - Client Operations

extension LanShare {
    public static func hello(addr: String) throws -> DiscoveredPeer {
        let fd = try connectClientSocket(addr: addr, timeoutSecs: clientHelloTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.hello)
        let resp = try readJSONFrame(fd, as: LanResponse.self)
        switch resp {
        case .hello(let peerId, let hostName, let shares):
            return DiscoveredPeer(peerId: peerId, hostName: hostName, addr: addr, shares: shares, manual: false)
        case .error(let code, let message):
            throw LanError.from(code: code, message: message)
        default:
            throw LanError.protocolError("Unexpected response to Hello")
        }
    }

    public static func listDir(
        addr: String,
        shareId: String,
        relPath: String,
        pin: String?
    ) throws -> (entries: [RemoteEntry], writable: Bool) {
        let fd = try connectClientSocket(addr: addr, timeoutSecs: metadataTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.listDir(shareId: shareId, relPath: relPath, pin: pin))
        let resp = try readJSONFrame(fd, as: LanResponse.self)
        switch resp {
        case .dirList(let entries, let writable):
            return (entries, writable)
        case .error(let code, let message):
            throw LanError.from(code: code, message: message)
        default:
            throw LanError.protocolError("Unexpected response to ListDir")
        }
    }

    @discardableResult
    public static func downloadFile(
        addr: String,
        shareId: String,
        relPath: String,
        pin: String?,
        destURL: URL
    ) throws -> UInt64 {
        let fm = FileManager.default
        let parentDir = destURL.deletingLastPathComponent()
        try fm.createDirectory(at: parentDir, withIntermediateDirectories: true)

        let fd = try connectClientSocket(addr: addr, timeoutSecs: streamTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.downloadFile(shareId: shareId, relPath: relPath, pin: pin))
        let resp = try readJSONFrame(fd, as: LanResponse.self)
        let size: UInt64
        switch resp {
        case .fileStream(let s):
            size = s
        case .error(let code, let message):
            throw LanError.from(code: code, message: message)
        default:
            throw LanError.protocolError("Unexpected response to DownloadFile")
        }

        let partName = ".\(destURL.lastPathComponent).\(generateRandomHexId()).part"
        let partURL = parentDir.appendingPathComponent(partName)
        let outFd = open(partURL.path, O_WRONLY | O_CREAT | O_EXCL, 0o644)
        guard outFd >= 0 else {
            throw LanError.io(String(cString: strerror(errno)))
        }
        var outClosed = false
        var keepPart = true
        defer {
            if !outClosed { close(outFd) }
            if keepPart { unlink(partURL.path) }
        }

        var remaining = size
        var buf = [UInt8](repeating: 0, count: ioChunkBytes)
        while remaining > 0 {
            let toRead = Int(min(remaining, UInt64(buf.count)))
            try buf.withUnsafeMutableBytes { ptr in
                try readExact(fd, into: ptr.baseAddress!, count: toRead)
            }
            var written = 0
            while written < toRead {
                let n = buf.withUnsafeBytes { ptr in
                    write(outFd, ptr.baseAddress!.advanced(by: written), toRead - written)
                }
                if n > 0 {
                    written += n
                } else if n < 0 && errno == EINTR {
                    continue
                } else {
                    throw LanError.io(String(cString: strerror(errno)))
                }
            }
            remaining -= UInt64(toRead)
        }

        close(outFd)
        outClosed = true

        if Darwin.rename(partURL.path, destURL.path) != 0 {
            throw LanError.io(String(cString: strerror(errno)))
        }
        keepPart = false
        return size
    }

    public static func uploadFile(
        addr: String,
        shareId: String,
        relPath: String,
        pin: String?,
        srcURL: URL
    ) throws {
        var st = stat()
        guard stat(srcURL.path, &st) == 0 else {
            throw LanError.io(String(cString: strerror(errno)))
        }
        let size = UInt64(max(0, st.st_size))
        guard let fileHandle = FileHandle(forReadingAtPath: srcURL.path) else {
            throw LanError.io("Failed to open source file for upload.")
        }
        defer { try? fileHandle.close() }

        let fd = try connectClientSocket(addr: addr, timeoutSecs: streamTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.uploadFile(shareId: shareId, relPath: relPath, size: size, pin: pin))
        let readyResp = try readJSONFrame(fd, as: LanResponse.self)
        switch readyResp {
        case .ready:
            break
        case .error(let code, let message):
            throw LanError.from(code: code, message: message)
        default:
            throw LanError.protocolError("Unexpected response before upload")
        }

        var remaining = size
        while remaining > 0 {
            let toRead = Int(min(remaining, UInt64(ioChunkBytes)))
            guard let chunk = try fileHandle.read(upToCount: toRead), !chunk.isEmpty else {
                throw LanError.io("Source file truncated during upload")
            }
            try chunk.withUnsafeBytes { ptr in
                try writeAll(fd, bytes: ptr.baseAddress!, count: chunk.count)
            }
            remaining -= UInt64(chunk.count)
        }

        let doneResp = try readJSONFrame(fd, as: LanResponse.self)
        switch doneResp {
        case .ok:
            return
        case .error(let code, let message):
            throw LanError.from(code: code, message: message)
        default:
            throw LanError.protocolError("Unexpected response after upload")
        }
    }

    public static func uploadPathRecursive(
        addr: String,
        shareId: String,
        destRelDir: String,
        pin: String?,
        localURL: URL
    ) throws {
        let name = localURL.lastPathComponent
        guard !name.isEmpty else { throw LanError.invalidPath }
        let targetRel = joinRelPath(destRelDir, name)
        var isDir: ObjCBool = false
        guard FileManager.default.fileExists(atPath: localURL.path, isDirectory: &isDir) else {
            throw LanError.notFound
        }
        if isDir.boolValue {
            do {
                try createDir(addr: addr, shareId: shareId, relPath: targetRel, pin: pin)
            } catch LanError.io {
                // Allow continuing if directory already exists on destination.
            }
            let children = try FileManager.default.contentsOfDirectory(at: localURL, includingPropertiesForKeys: nil)
            for child in children {
                try uploadPathRecursive(addr: addr, shareId: shareId, destRelDir: targetRel, pin: pin, localURL: child)
            }
        } else {
            try uploadFile(addr: addr, shareId: shareId, relPath: targetRel, pin: pin, srcURL: localURL)
        }
    }

    public static func createDir(addr: String, shareId: String, relPath: String, pin: String?) throws {
        let fd = try connectClientSocket(addr: addr, timeoutSecs: metadataTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.createDir(shareId: shareId, relPath: relPath, pin: pin))
        let resp = try readJSONFrame(fd, as: LanResponse.self)
        switch resp {
        case .ok: return
        case .error(let code, let message): throw LanError.from(code: code, message: message)
        default: throw LanError.protocolError("Unexpected response to CreateDir")
        }
    }

    public static func rename(addr: String, shareId: String, relPath: String, newName: String, pin: String?) throws {
        let fd = try connectClientSocket(addr: addr, timeoutSecs: metadataTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.rename(shareId: shareId, relPath: relPath, newName: newName, pin: pin))
        let resp = try readJSONFrame(fd, as: LanResponse.self)
        switch resp {
        case .ok: return
        case .error(let code, let message): throw LanError.from(code: code, message: message)
        default: throw LanError.protocolError("Unexpected response to Rename")
        }
    }

    public static func delete(addr: String, shareId: String, relPath: String, pin: String?) throws {
        let fd = try connectClientSocket(addr: addr, timeoutSecs: metadataTimeoutSecs)
        defer { close(fd) }
        try writeJSONFrame(fd, message: LanRequest.delete(shareId: shareId, relPath: relPath, pin: pin))
        let resp = try readJSONFrame(fd, as: LanResponse.self)
        switch resp {
        case .ok: return
        case .error(let code, let message): throw LanError.from(code: code, message: message)
        default: throw LanError.protocolError("Unexpected response to Delete")
        }
    }
}
