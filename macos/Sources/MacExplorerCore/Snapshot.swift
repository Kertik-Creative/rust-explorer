import Foundation

public enum Location: Equatable, Hashable, Sendable {
    case home
    case thisPc
    case recycleBin
    case network
    case lanShare(addr: String, hostName: String, shareId: String, shareName: String, relPath: String)
    case path(URL)

    public var key: String {
        switch self {
        case .home: return "virtual:home"
        case .thisPc: return "virtual:this_pc"
        case .recycleBin: return "virtual:recycle_bin"
        case .network: return "virtual:network"
        case .lanShare(let addr, _, let shareId, _, let relPath):
            let trimmed = relPath.trimmingCharacters(in: CharacterSet(charactersIn: "/\\"))
            if trimmed.isEmpty {
                return "lan://\(addr.lowercased())/\(shareId)"
            }
            return "lan://\(addr.lowercased())/\(shareId)/\(trimmed.lowercased())"
        case .path(let url): return url.standardizedFileURL.path.lowercased()
        }
    }

    public var title: String {
        switch self {
        case .home: return "Home"
        case .thisPc: return "This Mac"
        case .recycleBin: return "Trash"
        case .network: return "Network"
        case .lanShare(_, let hostName, _, let shareName, let relPath):
            let trimmed = relPath.trimmingCharacters(in: CharacterSet(charactersIn: "/\\"))
            if trimmed.isEmpty {
                return "\(shareName) (\(hostName))"
            }
            let parts = trimmed.split(whereSeparator: { $0 == "/" || $0 == "\\" })
            if let last = parts.last, !last.isEmpty {
                return String(last)
            }
            return "\(shareName) (\(hostName))"
        case .path(let url):
            let p = url.standardizedFileURL.path
            if p == "/" { return "Macintosh HD" }
            let name = url.lastPathComponent
            return name.isEmpty ? p : name
        }
    }

    public var editText: String {
        switch self {
        case .home: return "Home"
        case .thisPc: return "This Mac"
        case .recycleBin: return "Trash"
        case .network: return "Network"
        case .lanShare(let addr, _, let shareId, _, let relPath):
            return LanShare.shareLanURI(addr: addr, shareId: shareId, relPath: relPath)
        case .path(let url): return url.path
        }
    }

    public var displayName: String { title }
    public var pathString: String { editText }

    public var parent: Location? {
        switch self {
        case .home:
            return nil
        case .thisPc, .recycleBin, .network:
            return .home
        case .lanShare(let addr, let hostName, let shareId, let shareName, let relPath):
            if let parentRel = LanShare.popRelPath(relPath) {
                return .lanShare(addr: addr, hostName: hostName, shareId: shareId, shareName: shareName, relPath: parentRel)
            }
            return .network
        case .path(let url):
            let std = url.standardizedFileURL.path
            if std == "/" { return .thisPc }
            return .path(url.deletingLastPathComponent())
        }
    }

    public var lanURI: String? {
        guard case .lanShare(let addr, _, let shareId, _, let relPath) = self else { return nil }
        return LanShare.shareLanURI(addr: addr, shareId: shareId, relPath: relPath)
    }
}

public enum ViewMode: String, Codable, CaseIterable, Sendable {
    case extraLargeIcons = "ExtraLargeIcons"
    case largeIcons = "LargeIcons"
    case mediumIcons = "MediumIcons"
    case smallIcons = "SmallIcons"
    case list = "List"
    case details = "Details"
    case tiles = "Tiles"

    public var label: String {
        switch self {
        case .extraLargeIcons: return "Extra large icons"
        case .largeIcons: return "Large icons"
        case .mediumIcons: return "Medium icons"
        case .smallIcons: return "Small icons"
        case .list: return "List"
        case .details: return "Details"
        case .tiles: return "Tiles"
        }
    }
}

public enum SortColumn: String, Codable, CaseIterable, Sendable {
    case name = "Name"
    case dateModified = "DateModified"
    case itemType = "ItemType"
    case size = "Size"
    case originalLocation = "OriginalLocation"
    case dateDeleted = "DateDeleted"
}

public enum SortOrder: String, Codable, Sendable {
    case ascending = "Ascending"
    case descending = "Descending"

    public func toggled() -> SortOrder {
        self == .ascending ? .descending : .ascending
    }
}

public struct EntryFlags: OptionSet, Sendable, Hashable {
    public let rawValue: UInt32
    public init(rawValue: UInt32) { self.rawValue = rawValue }

    public static let dir = EntryFlags(rawValue: 1 << 0)
    public static let hidden = EntryFlags(rawValue: 1 << 1)
    public static let readonly = EntryFlags(rawValue: 1 << 2)
    public static let symlink = EntryFlags(rawValue: 1 << 3)
}

public struct FileEntry: Sendable {
    public let name: String
    public let ext: String
    public let relPath: String
    public let size: UInt64
    public let modifiedAt: TimeInterval
    public let createdAt: TimeInterval
    public let flags: EntryFlags
    public let fullURL: URL

    public init(
        name: String,
        ext: String,
        relPath: String,
        size: UInt64,
        modifiedAt: TimeInterval,
        createdAt: TimeInterval,
        flags: EntryFlags,
        fullURL: URL
    ) {
        self.name = name
        self.ext = ext
        self.relPath = relPath
        self.size = size
        self.modifiedAt = modifiedAt
        self.createdAt = createdAt
        self.flags = flags
        self.fullURL = fullURL
    }

    public var isDir: Bool { flags.contains(.dir) }
    public var isHidden: Bool { flags.contains(.hidden) }
}

public final class DirSnapshot: @unchecked Sendable {
    public var entries: [FileEntry] = []

    public init() {}

    public init(entries: [FileEntry]) {
        self.entries = entries
    }

    public var count: Int { entries.count }
    public var isEmpty: Bool { entries.isEmpty }

    public static func splitStemExt(_ name: String, isDir: Bool) -> (stem: String, ext: String) {
        if isDir || name.isEmpty {
            return (name, "")
        }
        guard let dotIdx = name.lastIndex(of: ".") else {
            return (name, "")
        }
        if dotIdx == name.startIndex {
            return (name, "")
        }
        let stem = String(name[..<dotIdx])
        let extStart = name.index(after: dotIdx)
        let ext = String(name[extStart...])
        return (stem, ext)
    }

    public static func validateFilename(_ raw: String) -> String? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty { return "Name cannot be empty." }
        if trimmed == "." || trimmed == ".." { return "Name cannot be '.' or '..'." }
        if trimmed.utf8.count > 255 { return "Name is too long (max 255 bytes)." }
        if trimmed.contains("/") || trimmed.contains("\0") {
            return "Name cannot contain '/' or null characters."
        }
        return nil
    }

    public static func formatByteSize(_ bytes: UInt64) -> String {
        if bytes < 1024 {
            return "\(bytes) B"
        }
        let units = ["KB", "MB", "GB", "TB"]
        var val = Double(bytes)
        var unitIdx = -1
        while val >= 1024.0 && unitIdx + 1 < units.count {
            val /= 1024.0
            unitIdx += 1
        }
        let unit = units[max(0, unitIdx)]
        if val >= 100.0 {
            return String(format: "%.0f %@", val, unit)
        } else if val >= 10.0 {
            return String(format: "%.1f %@", val, unit)
        } else {
            return String(format: "%.2f %@", val, unit)
        }
    }

    public static func formatKbSize(_ bytes: UInt64) -> String {
        let kb = (bytes + 1023) / 1024
        let fmt = NumberFormatter()
        fmt.numberStyle = .decimal
        let numStr = fmt.string(from: NSNumber(value: kb)) ?? "\(kb)"
        return "\(numStr) KB"
    }
}
