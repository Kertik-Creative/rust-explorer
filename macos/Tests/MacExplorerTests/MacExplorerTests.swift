import Foundation
import MacExplorerCore

private var passedCount = 0
private var failedCount = 0

private func check(_ cond: @autoclosure () -> Bool, _ message: String, file: StaticString = #file, line: UInt = #line) {
    if cond() {
        passedCount += 1
    } else {
        failedCount += 1
        fputs("FAIL [\(file):\(line)] \(message)\n", stderr)
    }
}

private func checkEqual<T: Equatable>(_ a: T, _ b: T, _ message: String, file: StaticString = #file, line: UInt = #line) {
    if a == b {
        passedCount += 1
    } else {
        failedCount += 1
        fputs("FAIL [\(file):\(line)] \(message): got \(a), expected \(b)\n", stderr)
    }
}

private func runTest(_ name: String, _ block: () throws -> Void) {
    let beforeFail = failedCount
    do {
        try block()
    } catch {
        failedCount += 1
        fputs("FAIL [\(name)] threw unexpected error: \(error)\n", stderr)
    }
    let status = (failedCount == beforeFail) ? "PASS" : "FAIL"
    print("[\(status)] \(name)")
}

// MARK: - 1. NaturalSort Tests

runTest("NaturalSort.compare") {
    checkEqual(NaturalSort.compare("file2.txt", "file10.txt"), .orderedAscending, "2 < 10")
    checkEqual(NaturalSort.compare("file10.txt", "file2.txt"), .orderedDescending, "10 > 2")
    checkEqual(NaturalSort.compare("Alpha", "alpha"), .orderedSame, "case-insensitive equal")
    checkEqual(NaturalSort.compare("a001", "a01"), .orderedAscending, "more leading zeros first")
    checkEqual(NaturalSort.compare("a01", "a1"), .orderedAscending, "01 before 1")
    checkEqual(NaturalSort.compare("IMG_09.jpg", "IMG_10.jpg"), .orderedAscending, "IMG_09 < IMG_10")
    checkEqual(NaturalSort.compare("café2", "café10"), .orderedAscending, "unicode natural sort")
}

runTest("NaturalSort.buildViewIndices & findTypeaheadIndex") {
    let entries = [
        FileEntry(name: ".hidden", ext: "", relPath: "/tmp", size: 10, modifiedAt: 100, createdAt: 100, flags: [.hidden], fullURL: URL(fileURLWithPath: "/tmp/.hidden")),
        FileEntry(name: "z_file.txt", ext: "txt", relPath: "/tmp", size: 200, modifiedAt: 300, createdAt: 100, flags: [], fullURL: URL(fileURLWithPath: "/tmp/z_file.txt")),
        FileEntry(name: "b_dir", ext: "", relPath: "/tmp", size: 0, modifiedAt: 200, createdAt: 100, flags: [.dir], fullURL: URL(fileURLWithPath: "/tmp/b_dir")),
        FileEntry(name: "a_file10.log", ext: "log", relPath: "/tmp", size: 50, modifiedAt: 400, createdAt: 100, flags: [], fullURL: URL(fileURLWithPath: "/tmp/a_file10.log")),
        FileEntry(name: "a_file2.log", ext: "log", relPath: "/tmp", size: 150, modifiedAt: 150, createdAt: 100, flags: [], fullURL: URL(fileURLWithPath: "/tmp/a_file2.log")),
    ]
    let snap = DirSnapshot(entries: entries)

    // Hidden excluded, foldersFirst = true, sort by name asc
    let idx1 = NaturalSort.buildViewIndices(snapshot: snap, showHidden: false, filter: nil, sortCol: .name, sortOrder: .ascending, foldersFirst: true)
    checkEqual(idx1.map { snap.entries[$0].name }, ["b_dir", "a_file2.log", "a_file10.log", "z_file.txt"], "foldersFirst + natural name asc")

    // Hidden included, sort by size desc, foldersFirst = true
    let idx2 = NaturalSort.buildViewIndices(snapshot: snap, showHidden: true, filter: nil, sortCol: .size, sortOrder: .descending, foldersFirst: true)
    checkEqual(idx2.map { snap.entries[$0].name }, ["b_dir", "z_file.txt", "a_file2.log", "a_file10.log", ".hidden"], "size desc with foldersFirst")

    // Filter ext:log
    let q = SearchEngine.parseQuery("ext:log")
    let idx3 = NaturalSort.buildViewIndices(snapshot: snap, showHidden: false, filter: q, sortCol: .name, sortOrder: .ascending, foldersFirst: true)
    checkEqual(idx3.map { snap.entries[$0].name }, ["a_file2.log", "a_file10.log"], "filtered ext:log")

    // Typeahead wrap-around
    let ta1 = NaturalSort.findTypeaheadIndex(snapshot: snap, indices: idx1, query: "a_file", startAfter: -1)
    checkEqual(ta1, 1, "first a_file match")
    let ta2 = NaturalSort.findTypeaheadIndex(snapshot: snap, indices: idx1, query: "a_file", startAfter: 1)
    checkEqual(ta2, 2, "second a_file match")
    let ta3 = NaturalSort.findTypeaheadIndex(snapshot: snap, indices: idx1, query: "b_", startAfter: 2)
    checkEqual(ta3, 0, "wrap around to b_dir")
}

// MARK: - 2. DirSnapshot Tests

runTest("DirSnapshot.splitStemExt") {
    let r1 = DirSnapshot.splitStemExt("report.pdf", isDir: false)
    checkEqual(r1.stem, "report", "simple stem")
    checkEqual(r1.ext, "pdf", "simple ext")

    let r2 = DirSnapshot.splitStemExt("archive.tar.gz", isDir: false)
    checkEqual(r2.stem, "archive.tar", "multi-dot stem")
    checkEqual(r2.ext, "gz", "multi-dot ext")

    let r3 = DirSnapshot.splitStemExt(".gitignore", isDir: false)
    checkEqual(r3.stem, ".gitignore", "leading dotfile stem")
    checkEqual(r3.ext, "", "leading dotfile ext")

    let r4 = DirSnapshot.splitStemExt("folder.v1", isDir: true)
    checkEqual(r4.stem, "folder.v1", "dir keeps full name")
    checkEqual(r4.ext, "", "dir has empty ext")

    let r5 = DirSnapshot.splitStemExt("", isDir: false)
    checkEqual(r5.stem, "", "empty stem")
    checkEqual(r5.ext, "", "empty ext")
}

runTest("DirSnapshot.validateFilename & formatting") {
    check(DirSnapshot.validateFilename("valid name.txt") == nil, "valid filename")
    check(DirSnapshot.validateFilename("   ") != nil, "whitespace-only rejected")
    check(DirSnapshot.validateFilename(".") != nil, "dot rejected")
    check(DirSnapshot.validateFilename("..") != nil, "dotdot rejected")
    check(DirSnapshot.validateFilename("foo/bar") != nil, "slash rejected")
    check(DirSnapshot.validateFilename("foo\0bar") != nil, "null rejected")
    let tooLong = String(repeating: "a", count: 256)
    check(DirSnapshot.validateFilename(tooLong) != nil, ">255 bytes rejected")
    let exact255 = String(repeating: "a", count: 255)
    check(DirSnapshot.validateFilename(exact255) == nil, "255 bytes allowed")

    checkEqual(DirSnapshot.formatByteSize(512), "512 B", "bytes format")
    checkEqual(DirSnapshot.formatByteSize(1536), "1.50 KB", "KB format")
    checkEqual(DirSnapshot.formatKbSize(0), "0 KB", "0 KB")
    checkEqual(DirSnapshot.formatKbSize(1), "1 KB", "1 byte rounds up to 1 KB")
}

// MARK: - 3. SearchEngine Tests

runTest("SearchEngine.parseQuery & matchesEntry") {
    let q1 = SearchEngine.parseQuery("ext:.PDF kind:files size:>=1KB size:<=2MB \"annual report\" *2025*")
    checkEqual(q1.ext, "pdf", "ext normalized")
    checkEqual(q1.kind, .file, "kind:file")
    checkEqual(q1.minSize, 1024, "minSize 1KB")
    checkEqual(q1.maxSize, 2 * 1024 * 1024, "maxSize 2MB")
    checkEqual(q1.textTerms, [.substring("annual report"), .glob("*2025*")], "quoted + glob terms")

    check(SearchEngine.matchesEntry(q1, name: "Annual Report 2025.pdf", ext: "pdf", size: 4096, isDir: false), "matches valid entry")
    check(!SearchEngine.matchesEntry(q1, name: "Annual Report 2025.pdf", ext: "pdf", size: 500, isDir: false), "fails minSize")
    check(!SearchEngine.matchesEntry(q1, name: "Annual Report 2025.pdf", ext: "pdf", size: 4096, isDir: true), "fails kind:file on dir")
    check(!SearchEngine.matchesEntry(q1, name: "Annual Report 2025.txt", ext: "txt", size: 4096, isDir: false), "fails ext")

    let qRange = SearchEngine.parseQuery("size:100..500 kind:folder my?dir")
    checkEqual(qRange.minSize, 100, "range min")
    checkEqual(qRange.maxSize, 500, "range max")
    checkEqual(qRange.kind, .folder, "kind:folder")
    check(SearchEngine.matchesEntry(qRange, name: "myXdir", ext: "", size: 250, isDir: true), "glob ? + folder + range match")
    check(!SearchEngine.matchesEntry(qRange, name: "myXYdir", ext: "", size: 250, isDir: true), "glob ? rejects 2 chars")
}

runTest("SearchEngine.startRecursiveSearch") {
    let fm = FileManager.default
    let root = fm.temporaryDirectory.appendingPathComponent("MacExplorerSearchTest_\(UUID().uuidString)", isDirectory: true)
    let sub = root.appendingPathComponent("nested/deep", isDirectory: true)
    try fm.createDirectory(at: sub, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: root) }

    try Data(repeating: 0x41, count: 2048).write(to: root.appendingPathComponent("top.txt"))
    try Data(repeating: 0x42, count: 512).write(to: sub.appendingPathComponent("small.txt"))
    try Data(repeating: 0x43, count: 4096).write(to: sub.appendingPathComponent("target_data.txt"))
    try Data(repeating: 0x44, count: 4096).write(to: sub.appendingPathComponent("other.md"))

    let query = SearchEngine.parseQuery("ext:txt size:>1KB")
    let sema = DispatchSemaphore(value: 0)
    final class Collector: @unchecked Sendable {
        let lock = NSLock()
        var entries: [FileEntry] = []
        var gotDone = false
    }
    let collector = Collector()

    let handle = SearchEngine.startRecursiveSearch(root: root, query: query, generation: 42) { gen, batch, done in
        checkEqual(gen, 42, "generation preserved")
        collector.lock.lock()
        collector.entries.append(contentsOf: batch)
        if done { collector.gotDone = true }
        collector.lock.unlock()
        if done { sema.signal() }
    }

    let waitRes = sema.wait(timeout: .now() + 5.0)
    check(waitRes == .success, "recursive search completed in time")
    check(collector.gotDone, "done flag received")
    _ = handle

    let names = Set(collector.entries.map { $0.name })
    checkEqual(names, ["top.txt", "target_data.txt"], "recursive search matched expected files")
    if let nestedHit = collector.entries.first(where: { $0.name == "target_data.txt" }) {
        checkEqual(nestedHit.relPath, "nested/deep/target_data.txt", "relPath recorded")
    }
}

// MARK: - 4. ExplorerConfig Tests

runTest("ExplorerConfig roundtrip") {
    let fm = FileManager.default
    let tmpDir = fm.temporaryDirectory.appendingPathComponent("MacExplorerConfigTest_\(UUID().uuidString)", isDirectory: true)
    try fm.createDirectory(at: tmpDir, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: tmpDir) }

    let cfgURL = tmpDir.appendingPathComponent("config.json")
    // Missing file returns defaults
    let defaultLoaded = ExplorerConfig.load(from: cfgURL)
    checkEqual(defaultLoaded, ExplorerConfig(), "missing config returns defaults")

    var cfg = ExplorerConfig(
        showHidden: true,
        showExtensions: false,
        showDetailsPane: true,
        navPaneWidth: 260,
        detailsPaneWidth: 320,
        pinnedFolders: ["/Users/test/Projects", "/tmp"],
        folderPrefs: [:]
    )
    let customPrefs = FolderViewPrefs(viewMode: .largeIcons, sortCol: .size, sortOrder: .descending)
    cfg.setViewPrefs(customPrefs, for: "/Users/test/Projects")
    try cfg.save(to: cfgURL)

    let loaded = ExplorerConfig.load(from: cfgURL)
    checkEqual(loaded, cfg, "saved config roundtrips identically")
    checkEqual(loaded.viewPrefs(for: "/Users/test/Projects"), customPrefs, "saved folderPrefs")
    checkEqual(loaded.viewPrefs(for: "/nonexistent"), FolderViewPrefs(), "unset key returns default prefs")
}

// MARK: - 5. FileOps Tests

runTest("FileOps unique name, folder/file create, copy, move, rename, delete") {
    let fm = FileManager.default
    let dir = fm.temporaryDirectory.appendingPathComponent("MacExplorerFileOpsTest_\(UUID().uuidString)", isDirectory: true)
    let destDir = fm.temporaryDirectory.appendingPathComponent("MacExplorerFileOpsDest_\(UUID().uuidString)", isDirectory: true)
    try fm.createDirectory(at: dir, withIntermediateDirectories: true)
    try fm.createDirectory(at: destDir, withIntermediateDirectories: true)
    defer {
        try? fm.removeItem(at: dir)
        try? fm.removeItem(at: destDir)
    }

    // Create folders with unique naming
    let f1 = try FileOps.createNewFolder(in: dir)
    let f2 = try FileOps.createNewFolder(in: dir)
    checkEqual(f1.lastPathComponent, "New folder", "first folder name")
    checkEqual(f2.lastPathComponent, "New folder (2)", "second folder name")

    // Create files with unique naming
    let t1 = try FileOps.createNewFile(in: dir)
    let t2 = try FileOps.createNewFile(in: dir)
    checkEqual(t1.lastPathComponent, "New Text Document.txt", "first file name")
    checkEqual(t2.lastPathComponent, "New Text Document (2).txt", "second file name")

    // Copy into same dir -> unique name
    try Data("hello".utf8).write(to: t1)
    let copiedSame = try FileOps.copyItems([t1], to: dir)
    checkEqual(copiedSame.count, 1, "copied 1 item")
    checkEqual(copiedSame[0].lastPathComponent, "New Text Document (3).txt", "unique name on copy collision")
    checkEqual(try Data(contentsOf: copiedSame[0]), Data("hello".utf8), "copied contents match")

    // Rename
    let renamed = try FileOps.renameItem(at: copiedSame[0], to: "renamed.txt")
    checkEqual(renamed.lastPathComponent, "renamed.txt", "renamed file")
    check(!fm.fileExists(atPath: copiedSame[0].path), "old name gone")
    check(fm.fileExists(atPath: renamed.path), "new name exists")

    // Move to destDir
    let moved = try FileOps.moveItems([renamed], to: destDir)
    checkEqual(moved.count, 1, "moved 1 item")
    check(!fm.fileExists(atPath: renamed.path), "source gone after move")
    check(fm.fileExists(atPath: moved[0].path), "dest exists after move")

    // Permanent delete
    try FileOps.deleteItems([f1, f2, t1, t2], permanent: true)
    check(!fm.fileExists(atPath: f1.path), "f1 deleted")
    check(!fm.fileExists(atPath: t1.path), "t1 deleted")
}

runTest("FileOps self/descendant copy/move guard & rename validation") {
    let fm = FileManager.default
    let root = fm.temporaryDirectory.appendingPathComponent("MacExplorerGuardTest_\(UUID().uuidString)", isDirectory: true)
    let parentDir = root.appendingPathComponent("ParentFolder", isDirectory: true)
    let childDir = parentDir.appendingPathComponent("ChildFolder", isDirectory: true)
    let sampleFile = parentDir.appendingPathComponent("sample.txt")
    try fm.createDirectory(at: childDir, withIntermediateDirectories: true)
    try Data("abc".utf8).write(to: sampleFile)
    defer { try? fm.removeItem(at: root) }

    var threwCopySelf = false
    do {
        _ = try FileOps.copyItems([parentDir], to: parentDir)
    } catch {
        threwCopySelf = true
    }
    check(threwCopySelf, "copying folder into itself is rejected")

    var threwCopyChild = false
    do {
        _ = try FileOps.copyItems([parentDir], to: childDir)
    } catch {
        threwCopyChild = true
    }
    check(threwCopyChild, "copying folder into descendant is rejected")

    var threwMoveSelf = false
    do {
        _ = try FileOps.moveItems([parentDir], to: parentDir)
    } catch {
        threwMoveSelf = true
    }
    check(threwMoveSelf, "moving folder into itself is rejected")

    var threwMoveChild = false
    do {
        _ = try FileOps.moveItems([parentDir], to: childDir)
    } catch {
        threwMoveChild = true
    }
    check(threwMoveChild, "moving folder into descendant is rejected")

    for invalidName in ["", "   ", ".", "..", "bad/name", "bad\0name"] {
        var threwRename = false
        do {
            _ = try FileOps.renameItem(at: sampleFile, to: invalidName)
        } catch {
            threwRename = true
        }
        check(threwRename, "renameItem rejects invalid name '\(invalidName)'")
    }
    check(fm.fileExists(atPath: sampleFile.path), "sampleFile still exists after rejected renames")
}

// MARK: - 6. BugReport & DiagnosticLog Tests

runTest("DiagnosticLog ring buffer and thread safety") {
    let log = DiagnosticLog(maxEntries: 200)
    for i in 1...250 {
        log.record("Event \(i)")
    }
    let lines = log.recentLogs()
    checkEqual(lines.count, 200, "ring buffer capped at 200")
    check(lines.first?.contains("Event 51") == true, "oldest retained entry is 51")
    check(lines.last?.contains("Event 250") == true, "newest entry is 250")
    check(lines.first?.hasPrefix("[") == true && lines.first?.contains("] Event 51") == true, "entry has timestamp prefix")

    let concurrentLog = DiagnosticLog(maxEntries: 200)
    DispatchQueue.concurrentPerform(iterations: 100) { idx in
        concurrentLog.record("Concurrent \(idx)")
    }
    checkEqual(concurrentLog.recentLogs().count, 100, "all concurrent entries recorded safely")
}

runTest("BugReportBuilder.formatMarkdownReport") {
    let summary = BugReportStateSummary(
        tabCount: 3,
        activeViewMode: "Details",
        sortColumn: "Name",
        sortOrder: "Ascending",
        itemCount: 42,
        activeLocation: "/Users/test/Documents",
        lastCrashReport: "Exception: NSRangeException"
    )
    let logs = ["[2026-12-18T15:52:00Z] Scan error: permission denied"]

    let full = BugReportBuilder.formatMarkdownReport(
        title: "Scroll lag in large folder",
        category: .performance,
        description: "1. Open folder\n2. Scroll rapidly",
        includeDiagnostics: true,
        includeLogs: true,
        stateSummary: summary,
        logs: logs
    )
    check(full.contains("# [Performance] Scroll lag in large folder"), "heading includes category and title")
    check(full.contains("**Category:** Performance"), "category line")
    check(full.contains("1. Open folder\n2. Scroll rapidly"), "description included")
    check(full.contains("Mac Explorer 0.3.0"), "app name and version included")
    check(full.contains(ProcessInfo.processInfo.operatingSystemVersionString), "OS version included")
    check(full.contains("**Tab Count:** 3"), "tab count included")
    check(full.contains("**Active View Mode:** Details"), "view mode included")
    check(full.contains("**Sort:** Name (Ascending)"), "sort included")
    check(full.contains("**Item Count:** 42"), "item count included")
    check(full.contains("Exception: NSRangeException"), "last crash report included")
    check(full.contains("Scan error: permission denied"), "logs included")

    let minimal = BugReportBuilder.formatMarkdownReport(
        title: "Button misaligned",
        category: .ui,
        description: "Sidebar overlap",
        includeDiagnostics: false,
        includeLogs: false,
        stateSummary: summary,
        logs: logs
    )
    check(minimal.contains("# [UI / Layout] Button misaligned"), "minimal heading")
    check(!minimal.contains("## System & App Diagnostics"), "diagnostics excluded when false")
    check(!minimal.contains("## Recent Logs"), "logs excluded when false")
}

runTest("BugReportBuilder.saveReportToDisk") {
    let fm = FileManager.default
    let tmpDir = fm.temporaryDirectory.appendingPathComponent("MacExplorerBugReportTest_\(UUID().uuidString)", isDirectory: true)
    defer { try? fm.removeItem(at: tmpDir) }

    let fixedDate = Date(timeIntervalSince1970: 1_700_000_000)
    let md = "# [Bug] Test Report\n\nBody text\n"
    let saved1 = try BugReportBuilder.saveReportToDisk(markdown: md, directory: tmpDir, date: fixedDate)
    check(fm.fileExists(atPath: saved1.path), "report file created")
    check(saved1.lastPathComponent.hasPrefix("bug-report-"), "filename starts with bug-report-")
    checkEqual(saved1.pathExtension, "md", "markdown extension")
    checkEqual(try String(contentsOf: saved1, encoding: .utf8), md, "saved markdown matches")

    let saved2 = try BugReportBuilder.saveReportToDisk(markdown: md, directory: tmpDir, date: fixedDate)
    check(saved1.path != saved2.path, "collision produces distinct file")
    check(fm.fileExists(atPath: saved2.path), "second report file exists")
}

runTest("BugReportBuilder.githubIssueURL") {
    let url = BugReportBuilder.githubIssueURL(title: "[Bug] Crash on rename", body: "Steps to reproduce:\n1. Rename file")
    check(url != nil, "valid GitHub issue URL built")
    if let url = url {
        checkEqual(url.scheme, "https", "https scheme")
        checkEqual(url.host, "github.com", "github.com host")
        checkEqual(url.path, "/Kertik-Creative/rust-explorer/issues/new", "target repo issues/new path")
        let comps = URLComponents(url: url, resolvingAgainstBaseURL: false)
        let titleItem = comps?.queryItems?.first(where: { $0.name == "title" })?.value
        let bodyItem = comps?.queryItems?.first(where: { $0.name == "body" })?.value
        checkEqual(titleItem, "[Bug] Crash on rename", "title query param preserved")
        checkEqual(bodyItem, "Steps to reproduce:\n1. Rename file", "body query param preserved")
    }
}

runTest("BugReportBuilder path redaction and fence closure") {
    let home = NSHomeDirectory()
    let raw = "Home=\(home)/Documents Other=/Users/alice/Desktop/notes.txt Exact='\(home)'"
    let redacted = BugReportBuilder.redactPaths(raw)
    check(!redacted.contains("/Users/alice"), "other username redacted")
    if home.hasPrefix("/Users/") {
        check(!redacted.contains(home), "home path redacted")
    }
    check(redacted.contains("~/Documents"), "home subpath replaced with ~")
    check(redacted.contains("/Users/<redacted>/Desktop/notes.txt"), "other user path replaced with /Users/<redacted>")

    let summary = BugReportStateSummary(
        tabCount: 1,
        activeViewMode: "Details",
        sortColumn: "Name",
        sortOrder: "Ascending",
        itemCount: 3,
        activeLocation: "\(home)/Projects",
        lastCrashReport: "Crashed accessing /Users/bob/Library/foo"
    )
    let logs = ["[2026-12-18T17:00:00Z] Error opening '\(home)/Secret' and '/Users/carol/Private'"]
    let report = BugReportBuilder.formatMarkdownReport(
        title: "Privacy check",
        category: .bug,
        description: "Test redaction",
        includeDiagnostics: true,
        includeLogs: true,
        stateSummary: summary,
        logs: logs
    )
    check(report.contains("`~/Projects`"), "activeLocation redacted")
    check(report.contains("/Users/<redacted>/Library/foo"), "lastCrashReport redacted")
    check(report.contains("'~/Secret'"), "home path in logs redacted")
    check(report.contains("'/Users/<redacted>/Private'"), "other user path in logs redacted")
    check(!report.contains("/Users/bob"), "bob not leaked")
    check(!report.contains("/Users/carol"), "carol not leaked")

    let longFenceBody = "Intro\n```\n" + String(repeating: "log line\n", count: 900) + "```\n"
    let truncatedURL = BugReportBuilder.githubIssueURL(title: "Long", body: longFenceBody)
    check(truncatedURL != nil, "truncated GitHub issue URL built")
    if let truncatedURL = truncatedURL,
       let comps = URLComponents(url: truncatedURL, resolvingAgainstBaseURL: false),
       let bodyParam = comps.queryItems?.first(where: { $0.name == "body" })?.value {
        let fenceCount = bodyParam.components(separatedBy: "```").count - 1
        checkEqual(fenceCount % 2, 0, "open triple-backtick code fence closed before truncation notice")
        check(
            bodyParam.contains("```\n\n[Truncated due to URL length limit"),
            "truncation notice appears after closing fence"
        )
    }
}

// MARK: - 7. Backward-Compatible Config Tests

runTest("ExplorerConfig backward-compatible decoding") {
    let oldJSON = """
    {
      "showHidden": true,
      "showExtensions": false,
      "showDetailsPane": true,
      "navPaneWidth": 250.0,
      "detailsPaneWidth": 300.0,
      "pinnedFolders": ["/tmp"],
      "folderPrefs": {}
    }
    """
    let data = Data(oldJSON.utf8)
    let decoded = try JSONDecoder().decode(ExplorerConfig.self, from: data)
    checkEqual(decoded.showHidden, true, "showHidden decoded")
    checkEqual(decoded.showExtensions, false, "showExtensions decoded")
    checkEqual(decoded.sharedFolders, [], "missing shared_folders defaults to empty")
    checkEqual(decoded.checkUpdatesOnStartup, true, "missing check_updates_on_startup defaults to true")

    let share = SharedFolderConfig(
        shareId: "abc123",
        path: "/tmp/shared",
        name: "Shared",
        writable: true,
        pin: "654321"
    )
    var cfg = decoded
    cfg.sharedFolders = [share]
    cfg.checkUpdatesOnStartup = false
    let reencoded = try JSONEncoder().encode(cfg)
    let jsonObj = try JSONSerialization.jsonObject(with: reencoded) as? [String: Any]
    check(jsonObj?["shared_folders"] != nil, "shared_folders uses snake_case key")
    checkEqual(jsonObj?["check_updates_on_startup"] as? Bool, false, "check_updates_on_startup uses snake_case key")
    let roundtrip = try JSONDecoder().decode(ExplorerConfig.self, from: reencoded)
    checkEqual(roundtrip, cfg, "ExplorerConfig with shared folders roundtrips")
}

// MARK: - 8. LanShare Unit & Wire Protocol Tests

runTest("LanShare wire JSON encoding/decoding matches Rust serde format") {
    let encoder = JSONEncoder()
    let decoder = JSONDecoder()

    let helloData = try encoder.encode(LanRequest.hello)
    let helloObj = try JSONSerialization.jsonObject(with: helloData) as? [String: Any]
    checkEqual(helloObj?["op"] as? String, "Hello", "Hello op tag")

    let listReq = LanRequest.listDir(shareId: "s1", relPath: "docs", pin: "123456")
    let listData = try encoder.encode(listReq)
    let listObj = try JSONSerialization.jsonObject(with: listData) as? [String: Any]
    checkEqual(listObj?["op"] as? String, "ListDir", "ListDir op tag")
    checkEqual(listObj?["share_id"] as? String, "s1", "share_id key")
    checkEqual(listObj?["rel_path"] as? String, "docs", "rel_path key")
    checkEqual(listObj?["pin"] as? String, "123456", "pin key")
    checkEqual(try decoder.decode(LanRequest.self, from: listData), listReq, "ListDir roundtrip")

    let rustRespJSON = """
    {"status":"Error","code":"PinRequired","message":"A PIN is required."}
    """
    let errResp = try decoder.decode(LanResponse.self, from: Data(rustRespJSON.utf8))
    checkEqual(errResp, .error(code: .pinRequired, message: "A PIN is required."), "Rust Error response decoded")

    let beaconJSON = """
    {"magic":"rust-explorer-lan-v1","peer_id":"deadbeef","host_name":"WIN-PC","tcp_port":45778,"shares":[{"share_id":"s1","name":"Docs","writable":true,"pin_required":false}]}
    """
    let beacon = try decoder.decode(DiscoveryBeacon.self, from: Data(beaconJSON.utf8))
    checkEqual(beacon.magic, LanShare.magic, "beacon magic matches")
    checkEqual(beacon.peerId, "deadbeef", "beacon peer_id")
    checkEqual(beacon.hostName, "WIN-PC", "beacon host_name")
    checkEqual(beacon.tcpPort, 45778, "beacon tcp_port")
    checkEqual(beacon.shares.count, 1, "beacon shares count")
    checkEqual(beacon.shares[0].pinRequired, false, "beacon pin_required")
}

runTest("LanShare helpers: FILETIME, PIN, constantTimeEqual, normalizeManualAddr, URI, Location") {
    let sampleUnix: TimeInterval = 1_700_000_000.25
    let ft = LanShare.unixToFiletime(sampleUnix)
    let back = LanShare.filetimeToUnix(ft)
    check(abs(back - sampleUnix) < 0.001, "FILETIME roundtrip within 1ms")
    checkEqual(LanShare.filetimeToUnix(0), 0, "FILETIME 0 returns 0")

    let pin = LanShare.generateSixDigitPin()
    checkEqual(pin.count, 6, "PIN length is 6")
    check(pin.allSatisfy { $0.isASCII && $0.isNumber }, "PIN is numeric digits")

    let hexId = LanShare.generateRandomHexId()
    checkEqual(hexId.count, 16, "random hex id length is 16")

    check(LanShare.constantTimeEqual("123456", "123456"), "constantTimeEqual matches")
    check(!LanShare.constantTimeEqual("123456", "123457"), "constantTimeEqual rejects mismatch")
    check(!LanShare.constantTimeEqual("1234", "123456"), "constantTimeEqual rejects length mismatch")

    checkEqual(try LanShare.normalizeManualAddr("192.168.1.50"), "192.168.1.50:45778", "appends default port")
    checkEqual(try LanShare.normalizeManualAddr("lan://192.168.1.50:50000/abc/def"), "192.168.1.50:50000", "strips lan:// and path")
    var threwEmpty = false
    do { _ = try LanShare.normalizeManualAddr("   ") } catch { threwEmpty = true }
    check(threwEmpty, "empty address rejected")

    let netLoc = Location.network
    checkEqual(netLoc.displayName, "Network", "network displayName")
    checkEqual(netLoc.parent, .home, "network parent is home")

    let shareRoot = Location.lanShare(addr: "10.0.0.2:45778", hostName: "PC", shareId: "s1", shareName: "Docs", relPath: "")
    checkEqual(shareRoot.parent, .network, "share root parent is network")
    checkEqual(shareRoot.lanURI, "lan://10.0.0.2:45778/s1", "share root URI")
    let shareSub = Location.lanShare(addr: "10.0.0.2:45778", hostName: "PC", shareId: "s1", shareName: "Docs", relPath: "a/b")
    checkEqual(shareSub.displayName, "b", "share subpath displayName")
    checkEqual(shareSub.parent, .lanShare(addr: "10.0.0.2:45778", hostName: "PC", shareId: "s1", shareName: "Docs", relPath: "a"), "share subpath parent")
}

runTest("LanShare.resolveJailedPath security guards") {
    let fm = FileManager.default
    let tmp = fm.temporaryDirectory.appendingPathComponent("MacExplorerJailTest_\(UUID().uuidString)", isDirectory: true)
    let root = tmp.appendingPathComponent("share_root", isDirectory: true)
    let sub = root.appendingPathComponent("docs", isDirectory: true)
    let outside = tmp.appendingPathComponent("secret.txt")
    try fm.createDirectory(at: sub, withIntermediateDirectories: true)
    try Data("ok".utf8).write(to: sub.appendingPathComponent("note.txt"))
    try Data("secret".utf8).write(to: outside)
    let symlinkPath = root.appendingPathComponent("escape_link").path
    try fm.createSymbolicLink(atPath: symlinkPath, withDestinationPath: outside.path)
    defer { try? fm.removeItem(at: tmp) }

    _ = try LanShare.resolveJailedPath(root: root, relPath: "", mustExist: true)
    _ = try LanShare.resolveJailedPath(root: root, relPath: "docs/note.txt", mustExist: true)
    _ = try LanShare.resolveJailedPath(root: root, relPath: "docs/new_file.txt", mustExist: false)

    for bad in ["../secret.txt", "/etc/passwd", "\\Windows\\System32", "C:\\Windows", "docs\0evil", "escape_link", "docs/../note.txt"] {
        var threwInvalid = false
        do {
            _ = try LanShare.resolveJailedPath(root: root, relPath: bad, mustExist: true)
        } catch LanError.invalidPath {
            threwInvalid = true
        }
        check(threwInvalid, "resolveJailedPath rejects '\(bad)'")
    }

    var threwNotFound = false
    do {
        _ = try LanShare.resolveJailedPath(root: root, relPath: "docs/missing.txt", mustExist: true)
    } catch LanError.notFound {
        threwNotFound = true
    }
    check(threwNotFound, "missing file throws notFound")
}

// MARK: - 9. LanShare Localhost TCP Integration Tests

runTest("LanShareService TCP round-trip: RO, PIN, RW CRUD") {
    let fm = FileManager.default
    let tmp = fm.temporaryDirectory.appendingPathComponent("MacExplorerLanIntTest_\(UUID().uuidString)", isDirectory: true)
    let roDir = tmp.appendingPathComponent("ro_share", isDirectory: true)
    let rwDir = tmp.appendingPathComponent("rw_share", isDirectory: true)
    let dlDir = tmp.appendingPathComponent("downloads", isDirectory: true)
    try fm.createDirectory(at: roDir, withIntermediateDirectories: true)
    try fm.createDirectory(at: rwDir, withIntermediateDirectories: true)
    try fm.createDirectory(at: dlDir, withIntermediateDirectories: true)
    defer { try? fm.removeItem(at: tmp) }

    try Data("hello over lan!".utf8).write(to: roDir.appendingPathComponent("hello.txt"))
    let uploadSrc = tmp.appendingPathComponent("upload_me.txt")
    let uploadPayload = Data("uploaded binary payload 0123456789".utf8)
    try uploadPayload.write(to: uploadSrc)

    let server = try LanShareService.startForTest(
        tcpPort: 0,
        enableDiscovery: false,
        initialShares: [
            SharedFolderConfig(shareId: "ro1", path: roDir.path, name: "RO", writable: false, pin: nil),
            SharedFolderConfig(shareId: "rw1", path: rwDir.path, name: "RW", writable: true, pin: "246810")
        ]
    )
    defer { server.shutdown() }

    let addr = server.localAddrDisplay()
    let peer = try LanShare.hello(addr: addr)
    checkEqual(peer.shares.count, 2, "hello returns 2 shares")

    // Read-only browse & download
    let roList = try LanShare.listDir(addr: addr, shareId: "ro1", relPath: "", pin: nil)
    checkEqual(roList.writable, false, "RO share writable is false")
    checkEqual(roList.entries.count, 1, "RO share has 1 entry")
    checkEqual(roList.entries[0].name, "hello.txt", "RO entry name matches")

    let dlPath = dlDir.appendingPathComponent("hello.txt")
    let dlBytes = try LanShare.downloadFile(addr: addr, shareId: "ro1", relPath: "hello.txt", pin: nil, destURL: dlPath)
    checkEqual(dlBytes, UInt64("hello over lan!".utf8.count), "downloaded size matches")
    checkEqual(try Data(contentsOf: dlPath), Data("hello over lan!".utf8), "downloaded content matches")

    // Read-only enforces ReadOnly on write ops
    var roDenied = false
    do {
        try LanShare.createDir(addr: addr, shareId: "ro1", relPath: "forbidden", pin: nil)
    } catch LanError.readOnly {
        roDenied = true
    }
    check(roDenied, "RO share denies createDir")

    // PIN enforcement
    var gotPinRequired = false
    do {
        _ = try LanShare.listDir(addr: addr, shareId: "rw1", relPath: "", pin: nil)
    } catch LanError.pinRequired {
        gotPinRequired = true
    }
    check(gotPinRequired, "missing PIN throws pinRequired")

    var gotInvalidPin = false
    do {
        _ = try LanShare.listDir(addr: addr, shareId: "rw1", relPath: "", pin: "000000")
    } catch LanError.invalidPin {
        gotInvalidPin = true
    }
    check(gotInvalidPin, "wrong PIN throws invalidPin")

    // Valid PIN CRUD round-trip
    let validPin = "246810"
    try LanShare.createDir(addr: addr, shareId: "rw1", relPath: "sub", pin: validPin)
    try LanShare.uploadFile(addr: addr, shareId: "rw1", relPath: "sub/item.txt", pin: validPin, srcURL: uploadSrc)
    try LanShare.rename(addr: addr, shareId: "rw1", relPath: "sub/item.txt", newName: "renamed.txt", pin: validPin)
    let subList = try LanShare.listDir(addr: addr, shareId: "rw1", relPath: "sub", pin: validPin)
    checkEqual(subList.writable, true, "RW share writable is true")
    checkEqual(subList.entries.map { $0.name }, ["renamed.txt"], "uploaded & renamed file listed")

    let dlRW = dlDir.appendingPathComponent("renamed.txt")
    _ = try LanShare.downloadFile(addr: addr, shareId: "rw1", relPath: "sub/renamed.txt", pin: validPin, destURL: dlRW)
    checkEqual(try Data(contentsOf: dlRW), uploadPayload, "RW upload/download roundtrip matches")

    try LanShare.delete(addr: addr, shareId: "rw1", relPath: "sub", pin: validPin)
    let afterDel = try LanShare.listDir(addr: addr, shareId: "rw1", relPath: "", pin: validPin)
    check(afterDel.entries.isEmpty, "deleted directory removed")
}

// MARK: - 10. Updater Unit Tests

runTest("AppUpdater SemVer parsing and comparison") {
    checkEqual(AppUpdater.parseSemVer("v0.3.0"), SemVer(major: 0, minor: 3, patch: 0), "standard tag")
    checkEqual(AppUpdater.parseSemVer("V1.12.3-beta.1+build5"), SemVer(major: 1, minor: 12, patch: 3), "prerelease+build tag")
    checkEqual(AppUpdater.parseSemVer("rust-explorer-macos-feat-v0.3.0"), SemVer(major: 0, minor: 3, patch: 0), "prefixed macOS tag")
    checkEqual(AppUpdater.parseSemVer("not-a-version"), nil, "invalid tag returns nil")

    check(AppUpdater.isNewerVersion(current: "0.2.0", remoteTag: "v0.3.0"), "0.3.0 > 0.2.0")
    check(AppUpdater.isNewerVersion(current: "0.2.0", remoteTag: "rust-explorer-macos-lan-v0.3.0"), "prefixed 0.3.0 > 0.2.0")
    check(AppUpdater.isNewerVersion(current: "0.3.0-rc1", remoteTag: "v0.3.0"), "release > prerelease")
    check(!AppUpdater.isNewerVersion(current: "0.3.0", remoteTag: "v0.3.0"), "equal is not newer")
    check(!AppUpdater.isNewerVersion(current: "0.3.0", remoteTag: "v0.2.9"), "older is not newer")
    check(!AppUpdater.isNewerVersion(current: "0.3.0", remoteTag: "v0.3.0-rc1"), "prerelease not newer than release")
}

runTest("AppUpdater release JSON parsing & magic validation") {
    let json = """
    [
      {
        "tag_name": "v0.9.0",
        "draft": true,
        "prerelease": false,
        "assets": []
      },
      {
        "tag_name": "v0.5.0-rc1",
        "draft": false,
        "prerelease": true,
        "assets": []
      },
      {
        "tag_name": "rust-explorer-macos-v0.3.0",
        "name": "Mac Explorer v0.3.0",
        "html_url": "https://github.com/Kertik-Creative/rust-explorer/releases/tag/rust-explorer-macos-v0.3.0",
        "body": "Adds LAN share and updater.",
        "draft": false,
        "prerelease": false,
        "assets": [
          {
            "name": "mac-explorer-setup",
            "browser_download_url": "https://github.com/Kertik-Creative/rust-explorer/releases/download/v0.3.0/mac-explorer-setup",
            "size": 1500000
          },
          {
            "name": "Mac.Explorer.Installer.pkg",
            "browser_download_url": "https://github.com/Kertik-Creative/rust-explorer/releases/download/v0.3.0/Mac.Explorer.Installer.pkg",
            "size": 2400000
          }
        ]
      }
    ]
    """
    let rel = try AppUpdater.parseGitHubReleasesJSON(json)
    checkEqual(rel.tagName, "rust-explorer-macos-v0.3.0", "ignores draft and prerelease")
    checkEqual(rel.assetKind, .pkg, "prefers .pkg over setup binary")
    checkEqual(rel.assetName, "Mac.Explorer.Installer.pkg", "selected pkg asset name")
    checkEqual(rel.sizeBytes, 2_400_000, "pkg size extracted")

    let httpOnly = json.replacingOccurrences(of: "https://github.com/Kertik-Creative/rust-explorer/releases/download", with: "http://github.com/Kertik-Creative/rust-explorer/releases/download")
    let relHTTP = try AppUpdater.parseGitHubReleasesJSON(httpOnly)
    check(relHTTP.downloadURL == nil, "rejects non-HTTPS asset URLs")

    check(AppUpdater.isValidXarMagic([0x78, 0x61, 0x72, 0x21]), "valid xar! magic")
    check(!AppUpdater.isValidXarMagic([0x4d, 0x5a, 0x90, 0x00]), "MZ rejected as xar!")
    check(AppUpdater.isValidMachOMagic([0xcf, 0xfa, 0xed, 0xfe]), "valid Mach-O 64 LE magic")
    check(AppUpdater.isValidMachOMagic([0xfe, 0xed, 0xfa, 0xcf]), "valid Mach-O 64 BE magic")
    check(AppUpdater.isValidMachOMagic([0xca, 0xfe, 0xba, 0xbe]), "valid FAT Mach-O magic")
    check(!AppUpdater.isValidMachOMagic([0x78, 0x61, 0x72, 0x21]), "xar! rejected as Mach-O")
}

// MARK: - Summary

print("SelfTest complete: \(passedCount) passed, \(failedCount) failed")
if failedCount > 0 {
    exit(1)
}
