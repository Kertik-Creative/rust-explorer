import Foundation

public enum FileOps {
    public static func generateUniqueName(in dir: URL, base: String, ext: String? = nil) -> String {
        func makeName(_ suffix: Int?) -> String {
            switch (suffix, ext) {
            case (nil, nil): return base
            case (let n?, nil): return "\(base) (\(n))"
            case (nil, let e?): return "\(base).\(e)"
            case (let n?, let e?): return "\(base) (\(n)).\(e)"
            }
        }
        let fm = FileManager.default
        let first = makeName(nil)
        if !fm.fileExists(atPath: dir.appendingPathComponent(first).path) {
            return first
        }
        for n in 2..<10_000 {
            let cand = makeName(n)
            if !fm.fileExists(atPath: dir.appendingPathComponent(cand).path) {
                return cand
            }
        }
        return makeName(10_000)
    }

    public static func createNewFolder(in dir: URL) throws -> URL {
        let name = generateUniqueName(in: dir, base: "New folder")
        let target = dir.appendingPathComponent(name, isDirectory: true)
        try FileManager.default.createDirectory(at: target, withIntermediateDirectories: false)
        return target
    }

    public static func createNewFile(in dir: URL) throws -> URL {
        let name = generateUniqueName(in: dir, base: "New Text Document", ext: "txt")
        let target = dir.appendingPathComponent(name)
        try Data().write(to: target, options: .withoutOverwriting)
        return target
    }

    public static func copyItems(_ sources: [URL], to destDir: URL) throws -> [URL] {
        let fm = FileManager.default
        var created: [URL] = []
        for src in sources {
            let name = src.lastPathComponent
            let isDir = (try? src.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            let (stem, ext) = DirSnapshot.splitStemExt(name, isDir: isDir)
            let uniqueName = generateUniqueName(in: destDir, base: stem, ext: ext.isEmpty ? nil : ext)
            let dest = destDir.appendingPathComponent(uniqueName)
            try fm.copyItem(at: src, to: dest)
            created.append(dest)
        }
        return created
    }

    public static func moveItems(_ sources: [URL], to destDir: URL) throws -> [URL] {
        let fm = FileManager.default
        var moved: [URL] = []
        for src in sources {
            if src.deletingLastPathComponent().standardizedFileURL == destDir.standardizedFileURL {
                moved.append(src)
                continue
            }
            let name = src.lastPathComponent
            let isDir = (try? src.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            let (stem, ext) = DirSnapshot.splitStemExt(name, isDir: isDir)
            let uniqueName = generateUniqueName(in: destDir, base: stem, ext: ext.isEmpty ? nil : ext)
            let dest = destDir.appendingPathComponent(uniqueName)
            try fm.moveItem(at: src, to: dest)
            moved.append(dest)
        }
        return moved
    }

    public static func renameItem(at url: URL, to newName: String) throws -> URL {
        let dest = url.deletingLastPathComponent().appendingPathComponent(newName)
        try FileManager.default.moveItem(at: url, to: dest)
        return dest
    }

    public static func deleteItems(_ urls: [URL], permanent: Bool) throws {
        let fm = FileManager.default
        for url in urls {
            if permanent {
                try fm.removeItem(at: url)
            } else {
                try fm.trashItem(at: url, resultingItemURL: nil)
            }
        }
    }

    public static func emptyTrash() throws {
        let fm = FileManager.default
        let trashURL = URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(".Trash", isDirectory: true)
        let contents = try fm.contentsOfDirectory(at: trashURL, includingPropertiesForKeys: nil)
        for item in contents {
            try fm.removeItem(at: item)
        }
    }

    public static func restoreFromTrash(_ urls: [URL], to destinationDir: URL? = nil) throws {
        let fm = FileManager.default
        let targetDir = destinationDir ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Desktop", isDirectory: true)
        for url in urls {
            let name = url.lastPathComponent
            let isDir = (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            let (stem, ext) = DirSnapshot.splitStemExt(name, isDir: isDir)
            let unique = generateUniqueName(in: targetDir, base: stem, ext: ext.isEmpty ? nil : ext)
            try fm.moveItem(at: url, to: targetDir.appendingPathComponent(unique))
        }
    }
}
