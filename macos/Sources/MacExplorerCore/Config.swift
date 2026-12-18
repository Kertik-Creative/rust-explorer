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

public struct ExplorerConfig: Codable, Equatable, Sendable {
    public var showHidden: Bool
    public var showExtensions: Bool
    public var showDetailsPane: Bool
    public var navPaneWidth: Double
    public var detailsPaneWidth: Double
    public var pinnedFolders: [String]
    public var folderPrefs: [String: FolderViewPrefs]

    public init(
        showHidden: Bool = false,
        showExtensions: Bool = true,
        showDetailsPane: Bool = false,
        navPaneWidth: Double = 220.0,
        detailsPaneWidth: Double = 280.0,
        pinnedFolders: [String] = [],
        folderPrefs: [String: FolderViewPrefs] = [:]
    ) {
        self.showHidden = showHidden
        self.showExtensions = showExtensions
        self.showDetailsPane = showDetailsPane
        self.navPaneWidth = navPaneWidth
        self.detailsPaneWidth = detailsPaneWidth
        self.pinnedFolders = pinnedFolders
        self.folderPrefs = folderPrefs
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
        let tmp = url.appendingPathExtension("tmp")
        try data.write(to: tmp, options: .atomic)
        _ = try? FileManager.default.replaceItemAt(url, withItemAt: tmp)
    }

    public func viewPrefs(for locKey: String) -> FolderViewPrefs {
        folderPrefs[locKey] ?? FolderViewPrefs()
    }

    public mutating func setViewPrefs(_ prefs: FolderViewPrefs, for locKey: String) {
        folderPrefs[locKey] = prefs
    }
}
