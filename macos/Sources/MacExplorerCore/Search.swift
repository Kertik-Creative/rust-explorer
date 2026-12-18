import Darwin
import Foundation

public enum SearchTerm: Equatable, Sendable {
    case substring(String)
    case glob(String)
}

public enum KindFilter: Equatable, Sendable {
    case file
    case folder
}

public struct SearchQuery: Equatable, Sendable {
    public var textTerms: [SearchTerm] = []
    public var ext: String?
    public var minSize: UInt64?
    public var maxSize: UInt64?
    public var kind: KindFilter?

    public init() {}
}

public final class SearchHandle: @unchecked Sendable {
    public let generation: UInt64
    private let lock = NSLock()
    private var cancelled = false

    public init(generation: UInt64) {
        self.generation = generation
    }

    public func cancel() {
        lock.lock()
        cancelled = true
        lock.unlock()
    }

    public var isCancelled: Bool {
        lock.lock()
        let v = cancelled
        lock.unlock()
        return v
    }
}

public enum SearchEngine {
    public static func parseQuery(_ raw: String) -> SearchQuery {
        var q = SearchQuery()
        for token in tokenize(raw) {
            if let colon = token.firstIndex(of: ":") {
                let key = String(token[..<colon]).lowercased()
                let val = String(token[token.index(after: colon)...])
                switch key {
                case "ext":
                    let trimmed = val.trimmingCharacters(in: CharacterSet(charactersIn: "."))
                    if !trimmed.isEmpty {
                        q.ext = trimmed.lowercased()
                    }
                    continue
                case "kind":
                    switch val.lowercased() {
                    case "file", "files":
                        q.kind = .file
                        continue
                    case "folder", "folders", "dir", "dirs", "directory":
                        q.kind = .folder
                        continue
                    default:
                        break
                    }
                case "size":
                    if let (minS, maxS) = parseSizeFilter(val) {
                        if let mn = minS { q.minSize = q.minSize.map { max($0, mn) } ?? mn }
                        if let mx = maxS { q.maxSize = q.maxSize.map { min($0, mx) } ?? mx }
                        continue
                    }
                default:
                    break
                }
            }

            let lower = token.lowercased()
            if lower.contains("*") || lower.contains("?") {
                q.textTerms.append(.glob(lower))
            } else {
                q.textTerms.append(.substring(lower))
            }
        }
        return q
    }

    public static func matchesEntry(
        _ query: SearchQuery,
        name: String,
        ext: String,
        size: UInt64,
        isDir: Bool
    ) -> Bool {
        if let kind = query.kind {
            if kind == .file && isDir { return false }
            if kind == .folder && !isDir { return false }
        }
        if let expectedExt = query.ext {
            if ext.lowercased() != expectedExt { return false }
        }
        if let mn = query.minSize, size < mn { return false }
        if let mx = query.maxSize, size > mx { return false }

        if query.textTerms.isEmpty { return true }
        let lowerName = name.lowercased()
        for term in query.textTerms {
            switch term {
            case .substring(let sub):
                if !lowerName.contains(sub) { return false }
            case .glob(let pat):
                if !globMatch(pattern: Array(pat), text: Array(lowerName)) { return false }
            }
        }
        return true
    }

    public static func startRecursiveSearch(
        root: URL,
        query: SearchQuery,
        generation: UInt64,
        onBatch: @escaping @Sendable (UInt64, [FileEntry], Bool) -> Void
    ) -> SearchHandle {
        let handle = SearchHandle(generation: generation)

        DispatchQueue.global(qos: .userInitiated).async {
            let queueLock = NSLock()
            var dirQueue: [(URL, String)] = [(root, "")]
            var cursor = 0
            var activeWorkers = 0
            let workerCount = max(2, min(6, ProcessInfo.processInfo.activeProcessorCount))
            let batchLock = NSLock()
            var pending: [FileEntry] = []
            var lastFlush = Date()

            func flush(done: Bool) {
                batchLock.lock()
                let items = pending
                pending.removeAll(keepingCapacity: true)
                lastFlush = Date()
                batchLock.unlock()
                if !handle.isCancelled && (!items.isEmpty || done) {
                    onBatch(generation, items, done)
                }
            }

            let group = DispatchGroup()
            for _ in 0..<workerCount {
                group.enter()
                DispatchQueue.global(qos: .userInitiated).async {
                    defer { group.leave() }
                    while !handle.isCancelled {
                        queueLock.lock()
                        if cursor >= dirQueue.count {
                            if activeWorkers == 0 {
                                queueLock.unlock()
                                return
                            }
                            queueLock.unlock()
                            Thread.sleep(forTimeInterval: 0.005)
                            continue
                        }
                        let (dirURL, relPrefix) = dirQueue[cursor]
                        cursor += 1
                        if cursor > 1024 {
                            dirQueue.removeFirst(cursor)
                            cursor = 0
                        }
                        activeWorkers += 1
                        queueLock.unlock()

                        var subdirs: [(URL, String)] = []
                        var localMatches: [FileEntry] = []

                        if let dp = opendir(dirURL.path) {
                            defer { closedir(dp) }
                            while !handle.isCancelled, let ent = readdir(dp) {
                                let name = withUnsafePointer(to: ent.pointee.d_name) { ptr in
                                    ptr.withMemoryRebound(to: CChar.self, capacity: 256) {
                                        String(cString: $0)
                                    }
                                }
                                if name == "." || name == ".." || name.isEmpty { continue }

                                let childURL = dirURL.appendingPathComponent(name)
                                var st = stat()
                                if lstat(childURL.path, &st) != 0 { continue }

                                let mode = st.st_mode & S_IFMT
                                let isDir = (mode == S_IFDIR)
                                let isSymlink = (mode == S_IFLNK)
                                var flags = EntryFlags()
                                if isDir { flags.insert(.dir) }
                                if isSymlink { flags.insert(.symlink) }
                                if name.hasPrefix(".") || (st.st_flags & UInt32(UF_HIDDEN)) != 0 {
                                    flags.insert(.hidden)
                                }

                                let relPath = relPrefix.isEmpty ? name : "\(relPrefix)/\(name)"
                                if isDir && !isSymlink {
                                    subdirs.append((childURL, relPath))
                                }

                                let size: UInt64 = isDir ? 0 : UInt64(max(0, st.st_size))
                                let (_, ext) = DirSnapshot.splitStemExt(name, isDir: isDir)
                                if matchesEntry(query, name: name, ext: ext, size: size, isDir: isDir) {
                                    let mod = TimeInterval(st.st_mtimespec.tv_sec) + TimeInterval(st.st_mtimespec.tv_nsec) / 1e9
                                    let crt = TimeInterval(st.st_birthtimespec.tv_sec) + TimeInterval(st.st_birthtimespec.tv_nsec) / 1e9
                                    localMatches.append(FileEntry(
                                        name: name,
                                        ext: ext,
                                        relPath: relPath,
                                        size: size,
                                        modifiedAt: mod,
                                        createdAt: crt,
                                        flags: flags,
                                        fullURL: childURL
                                    ))
                                }
                            }
                        } else if relPrefix.isEmpty {
                            let errText = String(cString: strerror(errno))
                            DiagnosticLog.shared.record("Search error opening '\(dirURL.path)': \(errText)")
                        }

                        if !subdirs.isEmpty && !handle.isCancelled {
                            queueLock.lock()
                            dirQueue.append(contentsOf: subdirs)
                            queueLock.unlock()
                        }

                        if !localMatches.isEmpty && !handle.isCancelled {
                            batchLock.lock()
                            pending.append(contentsOf: localMatches)
                            let shouldFlush = pending.count >= 256 || Date().timeIntervalSince(lastFlush) >= 0.03
                            let toSend: [FileEntry]? = shouldFlush ? pending : nil
                            if shouldFlush {
                                pending.removeAll(keepingCapacity: true)
                                lastFlush = Date()
                            }
                            batchLock.unlock()
                            if let toSend = toSend {
                                onBatch(generation, toSend, false)
                            }
                        }

                        queueLock.lock()
                        activeWorkers -= 1
                        queueLock.unlock()
                    }
                }
            }

            group.wait()
            if !handle.isCancelled {
                flush(done: true)
            }
        }
        return handle
    }

    // MARK: - Helpers

    private static func tokenize(_ raw: String) -> [String] {
        var tokens: [String] = []
        var cur = ""
        var inQuotes = false
        for ch in raw {
            if ch == "\"" {
                inQuotes.toggle()
            } else if ch.isWhitespace && !inQuotes {
                if !cur.isEmpty {
                    tokens.append(cur)
                    cur = ""
                }
            } else {
                cur.append(ch)
            }
        }
        if !cur.isEmpty { tokens.append(cur) }
        return tokens
    }

    private static func parseSizeValue(_ raw: String) -> UInt64? {
        let s = raw.trimmingCharacters(in: .whitespaces)
        if s.isEmpty { return nil }
        let idx = s.firstIndex(where: { !$0.isNumber }) ?? s.endIndex
        if idx == s.startIndex { return nil }
        guard let num = UInt64(s[..<idx]) else { return nil }
        let unit = s[idx...].trimmingCharacters(in: .whitespaces).lowercased()
        let mult: UInt64
        switch unit {
        case "", "b": mult = 1
        case "k", "kb", "kib": mult = 1024
        case "m", "mb", "mib": mult = 1024 * 1024
        case "g", "gb", "gib": mult = 1024 * 1024 * 1024
        case "t", "tb", "tib": mult = 1024 * 1024 * 1024 * 1024
        default: return nil
        }
        return num.multipliedReportingOverflow(by: mult).overflow ? nil : num * mult
    }

    private static func parseSizeFilter(_ spec: String) -> (UInt64?, UInt64?)? {
        let s = spec.trimmingCharacters(in: .whitespaces)
        if let range = s.range(of: "..") {
            let lhs = String(s[..<range.lowerBound])
            let rhs = String(s[range.upperBound...])
            let minV = lhs.isEmpty ? nil : parseSizeValue(lhs)
            let maxV = rhs.isEmpty ? nil : parseSizeValue(rhs)
            if lhs.isEmpty == false && minV == nil { return nil }
            if rhs.isEmpty == false && maxV == nil { return nil }
            if minV == nil && maxV == nil { return nil }
            return (minV, maxV)
        }
        if s.hasPrefix(">="), let v = parseSizeValue(String(s.dropFirst(2))) { return (v, nil) }
        if s.hasPrefix("<="), let v = parseSizeValue(String(s.dropFirst(2))) { return (nil, v) }
        if s.hasPrefix(">"), let v = parseSizeValue(String(s.dropFirst(1))) {
            return v == UInt64.max ? (1, 0) : (v + 1, nil)
        }
        if s.hasPrefix("<"), let v = parseSizeValue(String(s.dropFirst(1))) {
            return v == 0 ? (1, 0) : (nil, v - 1)
        }
        let clean = s.hasPrefix("=") ? String(s.dropFirst()) : s
        guard let v = parseSizeValue(clean) else { return nil }
        return (v, v)
    }

    private static func globMatch(pattern: [Character], text: [Character]) -> Bool {
        var pi = 0
        var ti = 0
        var starPi: Int? = nil
        var matchTi = 0
        while ti < text.count {
            if pi < pattern.count && (pattern[pi] == "?" || pattern[pi] == text[ti]) {
                pi += 1
                ti += 1
            } else if pi < pattern.count && pattern[pi] == "*" {
                starPi = pi
                matchTi = ti
                pi += 1
            } else if let sp = starPi {
                pi = sp + 1
                matchTi += 1
                ti = matchTi
            } else {
                return false
            }
        }
        while pi < pattern.count && pattern[pi] == "*" {
            pi += 1
        }
        return pi == pattern.count
    }
}
