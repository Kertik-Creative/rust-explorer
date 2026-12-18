import Darwin
import Foundation

public struct VolumeInfo: Equatable, Sendable {
    public let url: URL
    public let name: String
    public let totalBytes: UInt64
    public let freeBytes: UInt64
    public let isRemovable: Bool

    public var usedFraction: Double {
        guard totalBytes > 0 else { return 0 }
        let used = totalBytes > freeBytes ? (totalBytes - freeBytes) : 0
        return Double(used) / Double(totalBytes)
    }
}

public enum DirectoryScanner {
    public static func scanDirectory(at url: URL) throws -> DirSnapshot {
        guard let dp = opendir(url.path) else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno), userInfo: [
                NSLocalizedDescriptionKey: String(cString: strerror(errno))
            ])
        }
        defer { closedir(dp) }

        let snap = DirSnapshot()
        while let ent = readdir(dp) {
            let name = withUnsafePointer(to: ent.pointee.d_name) { ptr in
                ptr.withMemoryRebound(to: CChar.self, capacity: 256) {
                    String(cString: $0)
                }
            }
            if name == "." || name == ".." || name.isEmpty { continue }

            let childURL = url.appendingPathComponent(name)
            var st = stat()
            if lstat(childURL.path, &st) != 0 { continue }

            let mode = st.st_mode & S_IFMT
            var isDir = (mode == S_IFDIR)
            let isSymlink = (mode == S_IFLNK)
            if isSymlink {
                var targetSt = stat()
                if stat(childURL.path, &targetSt) == 0 && (targetSt.st_mode & S_IFMT) == S_IFDIR {
                    isDir = true
                }
            }

            var flags = EntryFlags()
            if isDir { flags.insert(.dir) }
            if isSymlink { flags.insert(.symlink) }
            if name.hasPrefix(".") || (st.st_flags & UInt32(UF_HIDDEN)) != 0 {
                flags.insert(.hidden)
            }
            if (st.st_mode & S_IWUSR) == 0 {
                flags.insert(.readonly)
            }

            let size: UInt64 = isDir ? 0 : UInt64(max(0, st.st_size))
            let (_, ext) = DirSnapshot.splitStemExt(name, isDir: isDir)
            let mod = TimeInterval(st.st_mtimespec.tv_sec) + TimeInterval(st.st_mtimespec.tv_nsec) / 1e9
            let crt = TimeInterval(st.st_birthtimespec.tv_sec) + TimeInterval(st.st_birthtimespec.tv_nsec) / 1e9

            snap.entries.append(FileEntry(
                name: name,
                ext: ext,
                relPath: url.path,
                size: size,
                modifiedAt: mod,
                createdAt: crt,
                flags: flags,
                fullURL: childURL
            ))
        }
        return snap
    }

    public static func scanTrash() -> DirSnapshot {
        let trashURL = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".Trash", isDirectory: true)
        return (try? scanDirectory(at: trashURL)) ?? DirSnapshot()
    }

    public static func listSubdirs(at url: URL) throws -> [(name: String, url: URL, hasChildren: Bool)] {
        guard let dp = opendir(url.path) else {
            throw NSError(domain: NSPOSIXErrorDomain, code: Int(errno), userInfo: [
                NSLocalizedDescriptionKey: String(cString: strerror(errno))
            ])
        }
        defer { closedir(dp) }

        var dirs: [(name: String, url: URL, hasChildren: Bool)] = []
        while let ent = readdir(dp) {
            let name = withUnsafePointer(to: ent.pointee.d_name) { ptr in
                ptr.withMemoryRebound(to: CChar.self, capacity: 256) {
                    String(cString: $0)
                }
            }
            if name == "." || name == ".." || name.isEmpty || name.hasPrefix(".") { continue }
            let childURL = url.appendingPathComponent(name)
            var st = stat()
            if lstat(childURL.path, &st) != 0 { continue }
            if (st.st_mode & S_IFMT) != S_IFDIR { continue }
            if (st.st_flags & UInt32(UF_HIDDEN)) != 0 { continue }
            dirs.append((name: name, url: childURL, hasChildren: true))
        }
        dirs.sort { NaturalSort.compare($0.name, $1.name) == .orderedAscending }
        return dirs
    }

    public static func enumerateVolumes() -> [VolumeInfo] {
        let keys: [URLResourceKey] = [
            .volumeNameKey,
            .volumeTotalCapacityKey,
            .volumeAvailableCapacityForImportantUsageKey,
            .volumeAvailableCapacityKey,
            .volumeIsRemovableKey,
            .volumeIsEjectableKey,
        ]
        let urls = FileManager.default.mountedVolumeURLs(includingResourceValuesForKeys: keys, options: [.skipHiddenVolumes]) ?? []
        var vols: [VolumeInfo] = []
        for url in urls {
            let vals = try? url.resourceValues(forKeys: Set(keys))
            let name = vals?.volumeName ?? url.lastPathComponent
            let total = UInt64(max(0, vals?.volumeTotalCapacity ?? 0))
            let freeImp = vals?.volumeAvailableCapacityForImportantUsage
            let freeStd = vals?.volumeAvailableCapacity
            let free = UInt64(max(0, Int64(freeImp ?? Int64(freeStd ?? 0))))
            let removable = (vals?.volumeIsRemovable ?? false) || (vals?.volumeIsEjectable ?? false)
            vols.append(VolumeInfo(url: url, name: name, totalBytes: total, freeBytes: free, isRemovable: removable))
        }
        return vols
    }

    public static func resolveFallbackLocation(for url: URL) -> Location {
        var cur = url
        let fm = FileManager.default
        while !cur.path.isEmpty {
            var isDir: ObjCBool = false
            if fm.fileExists(atPath: cur.path, isDirectory: &isDir), isDir.boolValue {
                return .path(cur)
            }
            let parent = cur.deletingLastPathComponent()
            if parent.path == cur.path { break }
            cur = parent
        }
        return .thisPc
    }
}
