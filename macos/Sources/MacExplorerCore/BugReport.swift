import Darwin
import Foundation

/// Thread-safe ring buffer holding up to `maxEntries` (default 200) timestamped diagnostic log lines.
public final class DiagnosticLog: @unchecked Sendable {
    public static let shared = DiagnosticLog()

    public let maxEntries: Int
    private let lock = NSLock()
    private var entries: [String] = []
    private let timestampFormatter: ISO8601DateFormatter

    public init(maxEntries: Int = 200) {
        self.maxEntries = max(1, maxEntries)
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        self.timestampFormatter = formatter
    }

    public func record(_ message: String) {
        let trimmed = message.trimmingCharacters(in: .newlines)
        lock.lock()
        let stamp = timestampFormatter.string(from: Date())
        entries.append("[\(stamp)] \(trimmed)")
        if entries.count > maxEntries {
            entries.removeFirst(entries.count - maxEntries)
        }
        lock.unlock()
    }

    public func recentLogs() -> [String] {
        lock.lock()
        let copy = entries
        lock.unlock()
        return copy
    }

    public func clear() {
        lock.lock()
        entries.removeAll()
        lock.unlock()
    }
}

/// Classification for user-submitted bug reports.
public enum BugReportCategory: String, CaseIterable, Sendable {
    case bug = "Bug"
    case crash = "Crash"
    case ui = "UI / Layout"
    case performance = "Performance"
    case feature = "Feature Request"
}

/// Snapshot of active Explorer window state included in bug report diagnostics.
public struct BugReportStateSummary: Equatable, Sendable {
    public var tabCount: Int
    public var activeViewMode: String
    public var sortColumn: String
    public var sortOrder: String
    public var itemCount: Int
    public var activeLocation: String?
    public var lastCrashReport: String?

    public init(
        tabCount: Int = 0,
        activeViewMode: String = "Details",
        sortColumn: String = "Name",
        sortOrder: String = "Ascending",
        itemCount: Int = 0,
        activeLocation: String? = nil,
        lastCrashReport: String? = nil
    ) {
        self.tabCount = tabCount
        self.activeViewMode = activeViewMode
        self.sortColumn = sortColumn
        self.sortOrder = sortOrder
        self.itemCount = itemCount
        self.activeLocation = activeLocation
        self.lastCrashReport = lastCrashReport
    }
}

/// Collects system/app diagnostics, formats Markdown bug reports, persists reports, and builds GitHub issue URLs.
public enum BugReportBuilder {
    public static let appName = "Mac Explorer"
    public static let appVersion = "0.3.0"
    public static let githubNewIssueBaseURL = "https://github.com/Kertik-Creative/rust-explorer/issues/new"

    public static var osVersionString: String {
        ProcessInfo.processInfo.operatingSystemVersionString
    }

    public static var architecture: String {
        var sys = utsname()
        if uname(&sys) == 0 {
            let machine = withUnsafePointer(to: &sys.machine) { ptr in
                ptr.withMemoryRebound(to: CChar.self, capacity: Int(_SYS_NAMELEN)) {
                    String(cString: $0)
                }
            }
            if !machine.isEmpty {
                return machine
            }
        }
        #if arch(arm64)
        return "arm64"
        #elseif arch(x86_64)
        return "x86_64"
        #else
        return "unknown"
        #endif
    }

    public static func logsDirectory() -> URL {
        let library = FileManager.default.urls(for: .libraryDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library", isDirectory: true)
        return library
            .appendingPathComponent("Logs", isDirectory: true)
            .appendingPathComponent("MacExplorer", isDirectory: true)
    }

    public static func lastCrashURL(in directory: URL = logsDirectory()) -> URL {
        directory.appendingPathComponent("last-crash.txt")
    }

    public static func loadLastCrashReport(from directory: URL = logsDirectory()) -> String? {
        let url = lastCrashURL(in: directory)
        guard let text = try? String(contentsOf: url, encoding: .utf8) else { return nil }
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    @discardableResult
    public static func saveCrashReport(_ content: String, to directory: URL = logsDirectory()) throws -> URL {
        try FileManager.default.createDirectory(at: directory, withIntermediateDirectories: true)
        let url = lastCrashURL(in: directory)
        try content.write(to: url, atomically: true, encoding: .utf8)
        return url
    }

    public static func recordUncaughtException(_ exception: NSException, directory: URL = logsDirectory()) {
        let formatter = ISO8601DateFormatter()
        let timestamp = formatter.string(from: Date())
        let name = exception.name.rawValue
        let reason = exception.reason ?? "(no reason)"
        let stack = exception.callStackSymbols.joined(separator: "\n")
        let report = """
        Timestamp: \(timestamp)
        Exception: \(name)
        Reason: \(reason)

        Call Stack:
        \(stack)
        """
        DiagnosticLog.shared.record("Uncaught exception: \(name) — \(reason)")
        _ = try? saveCrashReport(report, to: directory)
    }

    public static func redactPaths(_ text: String) -> String {
        var result = text
        let home = NSHomeDirectory()
        if !home.isEmpty && home != "/" {
            let escapedHome = NSRegularExpression.escapedPattern(for: home)
            if let homeRegex = try? NSRegularExpression(pattern: "\(escapedHome)(?=$|[/\\s'\"`),:;])", options: []) {
                let range = NSRange(result.startIndex..<result.endIndex, in: result)
                result = homeRegex.stringByReplacingMatches(in: result, options: [], range: range, withTemplate: "~")
            }
        }
        if let usersRegex = try? NSRegularExpression(pattern: #"/Users/[^/\s`'"]+"#, options: []) {
            let range = NSRange(result.startIndex..<result.endIndex, in: result)
            result = usersRegex.stringByReplacingMatches(in: result, options: [], range: range, withTemplate: "/Users/<redacted>")
        }
        return result
    }

    public static func formatDiagnosticsSection(stateSummary: BugReportStateSummary) -> String {
        var lines: [String] = [
            "- **App:** \(appName) \(appVersion)",
            "- **OS:** \(osVersionString)",
            "- **Architecture:** \(architecture)",
            "- **Tab Count:** \(stateSummary.tabCount)",
            "- **Active View Mode:** \(stateSummary.activeViewMode)",
            "- **Sort:** \(stateSummary.sortColumn) (\(stateSummary.sortOrder))",
            "- **Item Count:** \(stateSummary.itemCount)"
        ]
        if let loc = stateSummary.activeLocation, !loc.isEmpty {
            lines.append("- **Active Location:** `\(redactPaths(loc))`")
        }
        if let crash = stateSummary.lastCrashReport, !crash.isEmpty {
            lines.append("")
            lines.append("### Last Recorded Crash")
            lines.append("```")
            lines.append(redactPaths(crash))
            lines.append("```")
        }
        return lines.joined(separator: "\n")
    }

    public static func formatLogsSection(_ logs: [String]) -> String {
        let content = logs.isEmpty ? "(no recent logs)" : logs.map { redactPaths($0) }.joined(separator: "\n")
        return """
        ```
        \(content)
        ```
        """
    }

    public static func formatDiagnosticsPreview(
        includeDiagnostics: Bool,
        includeLogs: Bool,
        stateSummary: BugReportStateSummary,
        logs: [String]
    ) -> String {
        var sections: [String] = []
        if includeDiagnostics {
            sections.append("## System & App Diagnostics\n\n" + formatDiagnosticsSection(stateSummary: stateSummary))
        }
        if includeLogs {
            sections.append("## Recent Logs\n\n" + formatLogsSection(logs))
        }
        if sections.isEmpty {
            return "(Diagnostics and logs excluded by user)"
        }
        return sections.joined(separator: "\n\n")
    }

    public static func formatMarkdownReport(
        title: String,
        category: BugReportCategory,
        description: String,
        includeDiagnostics: Bool,
        includeLogs: Bool,
        stateSummary: BugReportStateSummary,
        logs: [String]
    ) -> String {
        let cleanTitle = title.trimmingCharacters(in: .whitespacesAndNewlines)
        let headingTitle = cleanTitle.isEmpty ? "Untitled Report" : cleanTitle
        let cleanDesc = description.trimmingCharacters(in: .whitespacesAndNewlines)
        let bodyDesc = cleanDesc.isEmpty ? "_No description provided._" : cleanDesc

        var parts: [String] = [
            "# [\(category.rawValue)] \(headingTitle)",
            "**Category:** \(category.rawValue)",
            "## Description\n\n\(bodyDesc)"
        ]

        if includeDiagnostics {
            parts.append("## System & App Diagnostics\n\n" + formatDiagnosticsSection(stateSummary: stateSummary))
        }
        if includeLogs {
            parts.append("## Recent Logs\n\n" + formatLogsSection(logs))
        }

        return parts.joined(separator: "\n\n") + "\n"
    }

    public static func suggestedFilename(date: Date = Date()) -> String {
        let fmt = DateFormatter()
        fmt.locale = Locale(identifier: "en_US_POSIX")
        fmt.dateFormat = "yyyy-MM-dd_HH-mm-ss"
        return "bug-report-\(fmt.string(from: date)).md"
    }

    public static func saveReportToDisk(
        markdown: String,
        directory: URL = logsDirectory(),
        date: Date = Date()
    ) throws -> URL {
        let fm = FileManager.default
        try fm.createDirectory(at: directory, withIntermediateDirectories: true)

        let baseFilename = suggestedFilename(date: date)
        let stem = (baseFilename as NSString).deletingPathExtension
        let ext = (baseFilename as NSString).pathExtension

        var targetURL = directory.appendingPathComponent(baseFilename)
        var suffix = 2
        while fm.fileExists(atPath: targetURL.path) {
            targetURL = directory.appendingPathComponent("\(stem)-\(suffix).\(ext)")
            suffix += 1
        }

        try markdown.write(to: targetURL, atomically: true, encoding: .utf8)
        return targetURL
    }

    public static func githubIssueURL(title: String, body: String) -> URL? {
        guard var comps = URLComponents(string: githubNewIssueBaseURL) else { return nil }
        let maxBodyLength = 6000
        let safeBody: String
        if body.count > maxBodyLength {
            var prefix = String(body.prefix(maxBodyLength))
            let fenceCount = prefix.components(separatedBy: "```").count - 1
            if fenceCount % 2 == 1 {
                prefix += "\n```"
            }
            safeBody = prefix + "\n\n[Truncated due to URL length limit — please paste the full report from clipboard or saved file]"
        } else {
            safeBody = body
        }
        comps.queryItems = [
            URLQueryItem(name: "title", value: title),
            URLQueryItem(name: "body", value: safeBody)
        ]
        return comps.url
    }
}
