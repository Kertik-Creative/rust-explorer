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
    check(full.contains("Mac Explorer 0.1.0"), "app name and version included")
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

// MARK: - Summary

print("SelfTest complete: \(passedCount) passed, \(failedCount) failed")
if failedCount > 0 {
    exit(1)
}
