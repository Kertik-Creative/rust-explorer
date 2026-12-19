import Foundation

public struct FolderViewPrefs: Codable, Equatable, Sendable {
    public var viewMode: ViewMode
    public var sortCol: SortColumn
    public var sortOrder: SortOrder

    public init(
        viewMode: ViewMode = .details,
        sortCol: SortColumn = .name,
        sortOrder: SortOrder = .ascending
    ) {
        self.viewMode = viewMode
        self.sortCol = sortCol
        self.sortOrder = sortOrder
    }
}

public struct SharedFolderConfig: Codable, Equatable, Sendable {
    public var shareId: String
    public var path: String
    public var name: String
    public var writable: Bool
    public var pin: String?

    enum CodingKeys: String, CodingKey {
        case shareId = "share_id"
        case path
        case name
        case writable
        case pin
    }

    public init(
        shareId: String,
        path: String,
        name: String,
        writable: Bool,
        pin: String? = nil
    ) {
        self.shareId = shareId
        self.path = path
        self.name = name
        self.writable = writable
        self.pin = pin
    }

    public var hasPin: Bool {
        if let p = pin, !p.isEmpty { return true }
        return false
    }
}

public struct ExplorerConfig: Codable, Equatable, Sendable {
    public var showHidden: Bool
    public var showExtensions: Bool
    public var showDetailsPane: Bool
    public var navPaneWidth: Double
    public var detailsPaneWidth: Double
    public var pinnedFolders: [String]
    public var folderPrefs: [String: FolderViewPrefs]
    public var sharedFolders: [SharedFolderConfig]
    public var checkUpdatesOnStartup: Bool

    enum CodingKeys: String, CodingKey {
        case showHidden
        case showExtensions
        case showDetailsPane
        case navPaneWidth
        case detailsPaneWidth
        case pinnedFolders
        case folderPrefs
        case sharedFolders = "shared_folders"
        case checkUpdatesOnStartup = "check_updates_on_startup"
    }

    public init(
        showHidden: Bool = false,
        showExtensions: Bool = true,
        showDetailsPane: Bool = false,
        navPaneWidth: Double = 220.0,
        detailsPaneWidth: Double = 280.0,
        pinnedFolders: [String] = [],
        folderPrefs: [String: FolderViewPrefs] = [:],
        sharedFolders: [SharedFolderConfig] = [],
        checkUpdatesOnStartup: Bool = true
    ) {
        self.showHidden = showHidden
        self.showExtensions = showExtensions
        self.showDetailsPane = showDetailsPane
        self.navPaneWidth = navPaneWidth
        self.detailsPaneWidth = detailsPaneWidth
        self.pinnedFolders = pinnedFolders
        self.folderPrefs = folderPrefs
        self.sharedFolders = sharedFolders
        self.checkUpdatesOnStartup = checkUpdatesOnStartup
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.showHidden = try c.decodeIfPresent(Bool.self, forKey: .showHidden) ?? false
        self.showExtensions = try c.decodeIfPresent(Bool.self, forKey: .showExtensions) ?? true
        self.showDetailsPane = try c.decodeIfPresent(Bool.self, forKey: .showDetailsPane) ?? false
        self.navPaneWidth = try c.decodeIfPresent(Double.self, forKey: .navPaneWidth) ?? 220.0
        self.detailsPaneWidth = try c.decodeIfPresent(Double.self, forKey: .detailsPaneWidth) ?? 280.0
        self.pinnedFolders = try c.decodeIfPresent([String].self, forKey: .pinnedFolders) ?? []
        self.folderPrefs = try c.decodeIfPresent([String: FolderViewPrefs].self, forKey: .folderPrefs) ?? [:]
        self.sharedFolders = try c.decodeIfPresent([SharedFolderConfig].self, forKey: .sharedFolders) ?? []
        self.checkUpdatesOnStartup = try c.decodeIfPresent(Bool.self, forKey: .checkUpdatesOnStartup) ?? true
    }

    public static func defaultPath() -> URL {
        let appSupport = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Library/Application Support", isDirectory: true)
        return appSupport
            .appendingPathComponent("MacExplorer", isDirectory: true)
            .appendingPathComponent("config.json")
    }

    public static func load(from url: URL = defaultPath()) -> ExplorerConfig {
        guard let data = try? Data(contentsOf: url),
              let cfg = try? JSONDecoder().decode(ExplorerConfig.self, from: data) else {
            return ExplorerConfig()
        }
        return cfg
    }

    public func save(to url: URL = defaultPath()) throws {
        let dir = url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        let data = try encoder.encode(self)
        try data.write(to: url, options: .atomic)
    }

    public func viewPrefs(for locKey: String) -> FolderViewPrefs {
        folderPrefs[locKey] ?? FolderViewPrefs()
    }

    public mutating func setViewPrefs(_ prefs: FolderViewPrefs, for locKey: String) {
        folderPrefs[locKey] = prefs
    }
}
