import Foundation

public struct SemVer: Comparable, Equatable, Sendable {
    public let major: UInt64
    public let minor: UInt64
    public let patch: UInt64

    public init(major: UInt64, minor: UInt64, patch: UInt64) {
        self.major = major
        self.minor = minor
        self.patch = patch
    }

    public static func < (lhs: SemVer, rhs: SemVer) -> Bool {
        if lhs.major != rhs.major { return lhs.major < rhs.major }
        if lhs.minor != rhs.minor { return lhs.minor < rhs.minor }
        return lhs.patch < rhs.patch
    }
}

public enum UpdateAssetKind: String, Equatable, Sendable {
    case pkg
    case setupBinary
}

public struct ReleaseInfo: Equatable, Sendable {
    public let tagName: String
    public let name: String
    public let htmlURL: String
    public let assetName: String?
    public let assetKind: UpdateAssetKind?
    public let downloadURL: String?
    public let sizeBytes: UInt64?
    public let body: String

    public init(
        tagName: String,
        name: String,
        htmlURL: String,
        assetName: String?,
        assetKind: UpdateAssetKind?,
        downloadURL: String?,
        sizeBytes: UInt64?,
        body: String
    ) {
        self.tagName = tagName
        self.name = name
        self.htmlURL = htmlURL
        self.assetName = assetName
        self.assetKind = assetKind
        self.downloadURL = downloadURL
        self.sizeBytes = sizeBytes
        self.body = body
    }
}

public enum UpdateCheckResult: Equatable, Sendable {
    case upToDate(current: String, latestTag: String)
    case available(current: String, release: ReleaseInfo)
}

public enum UpdaterError: Error, LocalizedError, Equatable, Sendable {
    case insecureURL
    case network(String)
    case parse(String)
    case noRelease
    case noAsset(String)
    case sizeMismatch(expected: UInt64, actual: UInt64)
    case invalidBinary(String)
    case io(String)

    public var errorDescription: String? {
        switch self {
        case .insecureURL: return "Only HTTPS URLs are permitted for updates."
        case .network(let msg): return "Update check failed: \(msg)"
        case .parse(let msg): return "Failed to parse release metadata: \(msg)"
        case .noRelease: return "No published release was found."
        case .noAsset(let tag): return "Release \(tag) does not contain a compatible macOS HTTPS installer asset."
        case .sizeMismatch(let expected, let actual): return "Downloaded installer size mismatch (expected \(expected) bytes, got \(actual))."
        case .invalidBinary(let msg): return msg
        case .io(let msg): return "Update file error: \(msg)"
        }
    }
}

public enum AppUpdater {
    public static let githubReleasesURL = "https://api.github.com/repos/Kertik-Creative/rust-explorer/releases?per_page=20"
    public static let githubReleasesPage = "https://github.com/Kertik-Creative/rust-explorer/releases"
    public static let currentVersion = BugReportBuilder.appVersion
    public static let maxReleaseJSONBytes = 2 * 1024 * 1024
    public static let maxInstallerBytes: UInt64 = 128 * 1024 * 1024

    // MARK: - SemVer Parsing & Comparison

    /// Extracts the trailing version token if `raw` is a prefixed tag like `rust-explorer-macos-feat-v0.3.0`.
    private static func extractVersionToken(_ raw: String) -> (token: String, isPrerelease: Bool)? {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return nil }

        // Direct version like "v0.3.0", "V1.2.3-rc1+build5", "0.3.0"
        if parseDirectSemVer(trimmed) != nil {
            return (trimmed, isDirectPrerelease(trimmed))
        }

        // Prefixed tag like "rust-explorer-macos-lan-v0.3.0" or "rust-explorer-macos-v0.3.0-rc1"
        if let range = trimmed.range(of: "-v", options: [.backwards, .caseInsensitive]) {
            let suffix = String(trimmed[trimmed.index(after: range.lowerBound)...])
            if parseDirectSemVer(suffix) != nil {
                return (suffix, isDirectPrerelease(suffix))
            }
        }
        return nil
    }

    private static func isDirectPrerelease(_ raw: String) -> Bool {
        let trimmed = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        let withoutBuild = trimmed.split(separator: "+", maxSplits: 1).first.map(String.init) ?? trimmed
        return withoutBuild.contains("-")
    }

    private static func parseDirectSemVer(_ raw: String) -> SemVer? {
        var s = raw.trimmingCharacters(in: .whitespacesAndNewlines)
        if s.hasPrefix("v") || s.hasPrefix("V") {
            s.removeFirst()
        }
        let core = s.split(whereSeparator: { $0 == "-" || $0 == "+" }).first.map(String.init)?.trimmingCharacters(in: .whitespaces) ?? ""
        guard !core.isEmpty else { return nil }
        let parts = core.split(separator: ".", omittingEmptySubsequences: false)
        guard parts.count >= 1 && parts.count <= 3 else { return nil }
        guard let major = UInt64(parts[0]) else { return nil }
        let minor: UInt64 = parts.count >= 2 ? (UInt64(parts[1]) ?? .max) : 0
        let patch: UInt64 = parts.count >= 3 ? (UInt64(parts[2]) ?? .max) : 0
        if parts.count >= 2 && UInt64(parts[1]) == nil { return nil }
        if parts.count >= 3 && UInt64(parts[2]) == nil { return nil }
        return SemVer(major: major, minor: minor, patch: patch)
    }

    public static func parseSemVer(_ raw: String) -> SemVer? {
        guard let (token, _) = extractVersionToken(raw) else { return nil }
        return parseDirectSemVer(token)
    }

    public static func isNewerVersion(current: String, remoteTag: String) -> Bool {
        guard let (curTok, curPre) = extractVersionToken(current),
              let cur = parseDirectSemVer(curTok),
              let (remTok, remPre) = extractVersionToken(remoteTag),
              let rem = parseDirectSemVer(remTok) else {
            return false
        }
        if rem > cur { return true }
        if rem == cur { return curPre && !remPre }
        return false
    }

    // MARK: - GitHub Releases JSON Parsing

    private struct GhAsset: Decodable {
        let name: String
        let browserDownloadURL: String
        let size: UInt64

        enum CodingKeys: String, CodingKey {
            case name
            case browserDownloadURL = "browser_download_url"
            case size
        }
    }

    private struct GhRelease: Decodable {
        let tagName: String
        let name: String?
        let htmlURL: String?
        let body: String?
        let draft: Bool?
        let prerelease: Bool?
        let assets: [GhAsset]?

        enum CodingKeys: String, CodingKey {
            case tagName = "tag_name"
            case name
            case htmlURL = "html_url"
            case body
            case draft
            case prerelease
            case assets
        }
    }

    private static func isPkgInstallerAssetName(_ name: String) -> Bool {
        let lower = name.lowercased()
        guard lower.hasSuffix(".pkg") else { return false }
        let normalized = lower
            .replacingOccurrences(of: ".", with: " ")
            .replacingOccurrences(of: "-", with: " ")
            .replacingOccurrences(of: "_", with: " ")
        return normalized.contains("mac explorer installer")
    }

    private static func isSetupBinaryAssetName(_ name: String) -> Bool {
        name.lowercased() == "mac-explorer-setup"
    }

    private static func selectBestAsset(from assets: [GhAsset]) -> (GhAsset, UpdateAssetKind)? {
        let httpsAssets = assets.filter { $0.browserDownloadURL.lowercased().hasPrefix("https://") }
        if let pkg = httpsAssets.first(where: { isPkgInstallerAssetName($0.name) }) {
            return (pkg, .pkg)
        }
        if let setup = httpsAssets.first(where: { isSetupBinaryAssetName($0.name) }) {
            return (setup, .setupBinary)
        }
        return nil
    }

    public static func parseGitHubReleasesJSON(_ jsonString: String) throws -> ReleaseInfo {
        guard let data = jsonString.data(using: .utf8) else {
            throw UpdaterError.parse("Invalid UTF-8")
        }
        let releases: [GhRelease]
        do {
            releases = try JSONDecoder().decode([GhRelease].self, from: data)
        } catch {
            throw UpdaterError.parse(error.localizedDescription)
        }

        let validReleases = releases.filter {
            !($0.draft ?? false)
            && !($0.prerelease ?? false)
            && !$0.tagName.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
            && parseSemVer($0.tagName) != nil
        }

        func toInfo(_ rel: GhRelease) -> ReleaseInfo {
            let best = selectBestAsset(from: rel.assets ?? [])
            let safeHTML = (rel.htmlURL?.lowercased().hasPrefix("https://") == true) ? rel.htmlURL! : githubReleasesPage
            let title = rel.name?.trimmingCharacters(in: .whitespacesAndNewlines)
            return ReleaseInfo(
                tagName: rel.tagName,
                name: (title?.isEmpty == false) ? title! : rel.tagName,
                htmlURL: safeHTML,
                assetName: best?.0.name,
                assetKind: best?.1,
                downloadURL: best?.0.browserDownloadURL,
                sizeBytes: best?.0.size,
                body: rel.body ?? ""
            )
        }

        let candidates = validReleases.map(toInfo)
        guard !candidates.isEmpty else {
            throw UpdaterError.noRelease
        }

        func compareReleases(_ a: ReleaseInfo, _ b: ReleaseInfo) -> Bool {
            let va = parseSemVer(a.tagName) ?? SemVer(major: 0, minor: 0, patch: 0)
            let vb = parseSemVer(b.tagName) ?? SemVer(major: 0, minor: 0, patch: 0)
            if va != vb { return va > vb }
            let aHasAsset = a.downloadURL != nil
            let bHasAsset = b.downloadURL != nil
            if aHasAsset != bHasAsset { return aHasAsset }
            return false
        }

        // Prefer the highest-version release that carries a macOS asset; fall back to highest overall.
        let withAssets = candidates.filter { $0.downloadURL != nil }.sorted(by: compareReleases)
        if let top = withAssets.first {
            return top
        }
        return candidates.sorted(by: compareReleases)[0]
    }

    // MARK: - Binary Magic Validation

    public static func isValidXarMagic(_ bytes: [UInt8]) -> Bool {
        guard bytes.count >= 4 else { return false }
        // "xar!"
        return bytes[0] == 0x78 && bytes[1] == 0x61 && bytes[2] == 0x72 && bytes[3] == 0x21
    }

    public static func isValidMachOMagic(_ bytes: [UInt8]) -> Bool {
        guard bytes.count >= 4 else { return false }
        let magicBE = (UInt32(bytes[0]) << 24)
            | (UInt32(bytes[1]) << 16)
            | (UInt32(bytes[2]) << 8)
            | UInt32(bytes[3])
        switch magicBE {
        case 0xFEEDFACE, 0xCEFAEDFE, // MH_MAGIC, MH_CIGAM
             0xFEEDFACF, 0xCFFAEDFE, // MH_MAGIC_64, MH_CIGAM_64
             0xCAFEBABE, 0xBEBAFECA, // FAT_MAGIC, FAT_CIGAM
             0xCAFEBABF, 0xBFBAFECA: // FAT_MAGIC_64, FAT_CIGAM_64
            return true
        default:
            return false
        }
    }

    public static func validateInstallerMagic(at url: URL, kind: UpdateAssetKind) -> Bool {
        guard let fh = FileHandle(forReadingAtPath: url.path) else { return false }
        defer { try? fh.close() }
        guard let data = try? fh.read(upToCount: 4), data.count == 4 else { return false }
        let bytes = Array(data)
        switch kind {
        case .pkg: return isValidXarMagic(bytes)
        case .setupBinary: return isValidMachOMagic(bytes)
        }
    }

    // MARK: - Networking & Download

    public static func updateDirectory() -> URL {
        URL(fileURLWithPath: NSTemporaryDirectory(), isDirectory: true)
            .appendingPathComponent("mac-explorer-update", isDirectory: true)
    }

    public static func checkLatestRelease(
        current: String = currentVersion,
        completion: @escaping @Sendable (Result<UpdateCheckResult, UpdaterError>) -> Void
    ) {
        guard let url = URL(string: githubReleasesURL), url.scheme?.lowercased() == "https" else {
            completion(.failure(.insecureURL))
            return
        }
        var request = URLRequest(url: url, timeoutInterval: 15)
        request.setValue("application/vnd.github+json", forHTTPHeaderField: "Accept")
        request.setValue("2022-11-28", forHTTPHeaderField: "X-GitHub-Api-Version")
        request.setValue("mac-explorer/\(current)", forHTTPHeaderField: "User-Agent")

        URLSession.shared.dataTask(with: request) { data, response, error in
            if let error = error {
                completion(.failure(.network(error.localizedDescription)))
                return
            }
            if let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
                completion(.failure(.network("GitHub returned HTTP \(http.statusCode)")))
                return
            }
            guard let data = data, data.count <= maxReleaseJSONBytes else {
                completion(.failure(.parse("Response payload missing or too large.")))
                return
            }
            guard let jsonStr = String(data: data, encoding: .utf8) else {
                completion(.failure(.parse("GitHub API response was not valid UTF-8.")))
                return
            }
            do {
                let release = try parseGitHubReleasesJSON(jsonStr)
                if isNewerVersion(current: current, remoteTag: release.tagName) {
                    completion(.success(.available(current: current, release: release)))
                } else {
                    completion(.success(.upToDate(current: current, latestTag: release.tagName)))
                }
            } catch let err as UpdaterError {
                completion(.failure(err))
            } catch {
                completion(.failure(.parse(error.localizedDescription)))
            }
        }.resume()
    }

    public static func downloadInstaller(
        release: ReleaseInfo,
        completion: @escaping @Sendable (Result<URL, UpdaterError>) -> Void
    ) {
        guard let urlStr = release.downloadURL,
              let assetKind = release.assetKind,
              urlStr.lowercased().hasPrefix("https://"),
              let url = URL(string: urlStr) else {
            completion(.failure(.noAsset(release.tagName)))
            return
        }

        let dir = updateDirectory()
        do {
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        } catch {
            completion(.failure(.io(error.localizedDescription)))
            return
        }

        let safeTag = String(release.tagName.map { c in
            (c.isASCII && (c.isLetter || c.isNumber || c == "." || c == "-")) ? c : "_"
        })
        let ext = (assetKind == .pkg) ? ".pkg" : ""
        let finalURL = dir.appendingPathComponent("mac-explorer-update-\(safeTag)\(ext)")
        let partURL = dir.appendingPathComponent("mac-explorer-update-\(safeTag).part")

        var request = URLRequest(url: url, timeoutInterval: 120)
        request.setValue("application/octet-stream", forHTTPHeaderField: "Accept")
        request.setValue("mac-explorer/\(currentVersion)", forHTTPHeaderField: "User-Agent")

        URLSession.shared.downloadTask(with: request) { tempURL, response, error in
            let fm = FileManager.default
            if let error = error {
                completion(.failure(.network(error.localizedDescription)))
                return
            }
            if let http = response as? HTTPURLResponse, !(200...299).contains(http.statusCode) {
                completion(.failure(.network("Download returned HTTP \(http.statusCode)")))
                return
            }
            guard let tempURL = tempURL else {
                completion(.failure(.network("Download produced no file.")))
                return
            }

            do {
                if fm.fileExists(atPath: partURL.path) {
                    try fm.removeItem(at: partURL)
                }
                try fm.moveItem(at: tempURL, to: partURL)

                let attrs = try fm.attributesOfItem(atPath: partURL.path)
                let actualSize = (attrs[.size] as? NSNumber)?.uint64Value ?? 0
                if actualSize > maxInstallerBytes {
                    try? fm.removeItem(at: partURL)
                    completion(.failure(.io("Downloaded payload exceeded maximum allowed size.")))
                    return
                }
                if let expected = release.sizeBytes, expected > 0, actualSize != expected {
                    try? fm.removeItem(at: partURL)
                    completion(.failure(.sizeMismatch(expected: expected, actual: actualSize)))
                    return
                }
                guard validateInstallerMagic(at: partURL, kind: assetKind) else {
                    try? fm.removeItem(at: partURL)
                    let msg = assetKind == .pkg
                        ? "Downloaded installer is not a valid macOS .pkg (xar) archive."
                        : "Downloaded setup binary is not a valid Mach-O executable."
                    completion(.failure(.invalidBinary(msg)))
                    return
                }
                if fm.fileExists(atPath: finalURL.path) {
                    try fm.removeItem(at: finalURL)
                }
                try fm.moveItem(at: partURL, to: finalURL)
                if assetKind == .setupBinary {
                    try? fm.setAttributes([.posixPermissions: NSNumber(value: 0o755)], ofItemAtPath: finalURL.path)
                }
                completion(.success(finalURL))
            } catch {
                try? fm.removeItem(at: partURL)
                completion(.failure(.io(error.localizedDescription)))
            }
        }.resume()
    }

    public static func launchInstaller(at url: URL, kind: UpdateAssetKind) throws {
        let proc = Process()
        switch kind {
        case .pkg:
            proc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
            proc.arguments = [url.path]
        case .setupBinary:
            proc.executableURL = url
            proc.arguments = ["--install", "--silent", "--launch"]
        }
        try proc.run()
    }
}
