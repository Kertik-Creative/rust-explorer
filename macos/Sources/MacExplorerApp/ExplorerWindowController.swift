import AppKit
import MacExplorerCore
import Quartz

typealias SortOrder = MacExplorerCore.SortOrder

final class ExplorerAppState {
    static let shared = ExplorerAppState()

    var config: ExplorerConfig
    var windows: [ExplorerWindowController] = []
    private var bugReporterWC: BugReporterWindowController?
    private var nextTabIDCounter: UInt64 = 1

    private var clipboardIsCut: Bool = false
    private var clipboardChangeCount: Int = -1
    private(set) var lanService: LanShareService?
    private var pinCache: [String: String] = [:]
    private var updateCheckInFlight = false

    private init() {
        self.config = ExplorerConfig.load()
    }

    func startLanService() {
        guard lanService == nil else { return }
        do {
            let service = try LanShareService.start(initialShares: config.sharedFolders) {
                DispatchQueue.main.async {
                    ExplorerAppState.shared.syncLanPeersAcrossWindows()
                }
            }
            self.lanService = service
            DiagnosticLog.shared.record("LAN share service listening on \(service.localAddrDisplay())")
        } catch {
            DiagnosticLog.shared.record("Failed to start LAN share service: \(error.localizedDescription)")
        }
    }

    func stopLanService() {
        lanService?.shutdown()
        lanService = nil
    }

    func lanPeers() -> [DiscoveredPeer] {
        lanService?.peers() ?? []
    }

    func syncLanPeersAcrossWindows() {
        let peers = lanPeers()
        for win in windows {
            win.applyLanPeersUpdate(peers)
        }
    }

    func persistLanSharesFromService() {
        guard let service = lanService else { return }
        config.sharedFolders = service.localShares()
        saveConfig()
        syncConfigAcrossWindows()
    }

    func cachedPin(addr: String, shareId: String) -> String? {
        pinCache["\(addr.lowercased())|\(shareId)"]
    }

    func setCachedPin(_ pin: String?, addr: String, shareId: String) {
        let key = "\(addr.lowercased())|\(shareId)"
        if let p = pin, !p.isEmpty {
            pinCache[key] = p
        } else {
            pinCache.removeValue(forKey: key)
        }
    }

    func checkForUpdates(silentIfUpToDate: Bool) {
        guard !updateCheckInFlight else { return }
        updateCheckInFlight = true
        AppUpdater.checkLatestRelease { result in
            DispatchQueue.main.async {
                ExplorerAppState.shared.updateCheckInFlight = false
                switch result {
                case .success(.upToDate(let current, let latestTag)):
                    if !silentIfUpToDate {
                        LanDialogs.showInfo(
                            title: "Up to Date",
                            message: "Mac Explorer v\(current) is up to date (latest release: \(latestTag))."
                        )
                    }
                case .success(.available(let current, let release)):
                    let choice = LanDialogs.promptUpdateAvailable(current: current, release: release)
                    switch choice {
                    case .downloadAndInstall:
                        guard let kind = release.assetKind else { return }
                        AppUpdater.downloadInstaller(release: release) { dlResult in
                            DispatchQueue.main.async {
                                switch dlResult {
                                case .success(let installerURL):
                                    do {
                                        try AppUpdater.launchInstaller(at: installerURL, kind: kind)
                                        if kind == .setupBinary {
                                            NSApp.terminate(nil)
                                        }
                                    } catch {
                                        LanDialogs.showInfo(
                                            title: "Install Failed",
                                            message: "Could not launch installer: \(error.localizedDescription)",
                                            isError: true
                                        )
                                    }
                                case .failure(let err):
                                    LanDialogs.showInfo(
                                        title: "Download Failed",
                                        message: err.localizedDescription,
                                        isError: true
                                    )
                                }
                            }
                        }
                    case .openReleasesPage:
                        if let url = URL(string: release.htmlURL) {
                            NSWorkspace.shared.open(url)
                        }
                    case .later:
                        break
                    }
                case .failure(let err):
                    if !silentIfUpToDate {
                        LanDialogs.showInfo(
                            title: "Update Check Failed",
                            message: err.localizedDescription,
                            isError: true
                        )
                    }
                }
            }
        }
    }

    func allocateTabID() -> UInt64 {
        let id = nextTabIDCounter
        nextTabIDCounter += 1
        return id
    }

    func saveConfig() {
        try? config.save()
    }

    func recordClipboard(isCut: Bool, pasteboardChangeCount: Int) {
        clipboardIsCut = isCut
        clipboardChangeCount = pasteboardChangeCount
    }

    func clearCutState() {
        clipboardIsCut = false
    }

    func isCutActive() -> Bool {
        clipboardIsCut && NSPasteboard.general.changeCount == clipboardChangeCount
    }

    func pasteboardFileURLs() -> [URL] {
        let pb = NSPasteboard.general
        let opts: [NSPasteboard.ReadingOptionKey: Any] = [.urlReadingFileURLsOnly: true]
        return (pb.readObjects(forClasses: [NSURL.self], options: opts) as? [URL]) ?? []
    }

    func syncConfigAcrossWindows() {
        for win in windows {
            win.applyConfigChanges()
        }
    }

    func openWindow(initialLocation: Location) -> ExplorerWindowController {
        let wc = ExplorerWindowController(initialLocation: initialLocation)
        windows.append(wc)
        wc.showWindow(nil)
        wc.window?.makeKeyAndOrderFront(nil)
        return wc
    }

    func openWindow(initialTab: ExplorerTabModel, screenPoint: NSPoint) -> ExplorerWindowController {
        let wc = ExplorerWindowController(initialTab: initialTab, originScreenPoint: screenPoint)
        windows.append(wc)
        wc.showWindow(nil)
        wc.window?.makeKeyAndOrderFront(nil)
        return wc
    }

    func removeWindow(_ wc: ExplorerWindowController) {
        windows.removeAll { $0 === wc }
    }

    func handleIpcOpen(path: String?) {
        let loc: Location
        if let path = path, !path.isEmpty {
            let expanded = (path as NSString).expandingTildeInPath
            let url = URL(fileURLWithPath: expanded).standardizedFileURL
            var isDir: ObjCBool = false
            if FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue {
                loc = .path(url)
            } else {
                loc = DirectoryScanner.resolveFallbackLocation(for: url)
            }
        } else {
            loc = .home
        }

        if let targetWin = windows.first(where: { $0.window?.isKeyWindow == true }) ?? windows.first {
            targetWin.addTab(location: loc, select: true)
            targetWin.window?.makeKeyAndOrderFront(nil)
        } else {
            _ = openWindow(initialLocation: loc)
        }
        NSApp.activate(ignoringOtherApps: true)
    }

    func openBugReporter(from windowController: ExplorerWindowController? = nil) {
        let sourceWC = windowController
            ?? (NSApp.keyWindow?.windowController as? ExplorerWindowController)
            ?? windows.first
        let summary = sourceWC?.currentDiagnosticStateSummary()
            ?? BugReportStateSummary(lastCrashReport: BugReportBuilder.loadLastCrashReport())
        let logs = DiagnosticLog.shared.recentLogs()
        if let existing = bugReporterWC {
            existing.updateContext(stateSummary: summary, logs: logs)
            existing.showWindow(nil)
            existing.window?.makeKeyAndOrderFront(nil)
        } else {
            let wc = BugReporterWindowController(stateSummary: summary, logs: logs)
            bugReporterWC = wc
            wc.showWindow(nil)
            wc.window?.makeKeyAndOrderFront(nil)
        }
        NSApp.activate(ignoringOtherApps: true)
    }
}

private final class SplitterView: NSView {
    var onDragDelta: ((CGFloat) -> Void)?
    var onDragEnded: (() -> Void)?
    private var lastScreenX: CGFloat = 0
    private var trackingRef: NSTrackingArea?

    override var isFlipped: Bool { true }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingRef { removeTrackingArea(t) }
        let t = NSTrackingArea(
            rect: bounds,
            options: [.mouseEnteredAndExited, .cursorUpdate, .activeAlways],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(t)
        trackingRef = t
    }

    override func cursorUpdate(with event: NSEvent) {
        NSCursor.resizeLeftRight.set()
    }

    override func mouseEntered(with event: NSEvent) {
        NSCursor.resizeLeftRight.set()
    }

    override func mouseExited(with event: NSEvent) {
        NSCursor.arrow.set()
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.chromeBg.setFill()
        bounds.fill()
        theme.borderHairline.setFill()
        NSRect(x: 1.5, y: 0, width: 1, height: bounds.height).fill()
    }

    override func mouseDown(with event: NSEvent) {
        lastScreenX = NSEvent.mouseLocation.x
        NSCursor.resizeLeftRight.push()
    }

    override func mouseDragged(with event: NSEvent) {
        let curX = NSEvent.mouseLocation.x
        let delta = curX - lastScreenX
        lastScreenX = curX
        if abs(delta) > 0.01 {
            onDragDelta?(delta)
        }
    }

    override func mouseUp(with event: NSEvent) {
        NSCursor.pop()
        onDragEnded?()
    }
}

private final class ExplorerRootView: NSView {
    var onLayout: ((CGSize) -> Void)?
    override var isFlipped: Bool { true }

    override func layout() {
        super.layout()
        onLayout?(bounds.size)
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.chromeBg.setFill()
        bounds.fill()
    }
}

final class ExplorerWindowController: NSWindowController,
    NSWindowDelegate,
    ExplorerTabStripDelegate,
    NavBarDelegate,
    CommandBarDelegate,
    NavPaneDelegate,
    HomeViewDelegate,
    FileViewportDelegate,
    StatusBarDelegate,
    QLPreviewPanelDataSource,
    QLPreviewPanelDelegate
{
    private let rootView = ExplorerRootView()
    private let tabStrip = ExplorerTabStripView()
    private let navBar = NavBarView()
    private let commandBar = CommandBarView()
    private let navPane = NavPaneView()
    private let navSplitter = SplitterView()
    private let homeView = HomeView()
    private let viewport = FileViewportView()
    private let detailsSplitter = SplitterView()
    private let detailsPane = DetailsPaneView()
    private let statusBar = StatusBarView()

    private var tabs: [ExplorerTabModel] = []
    private var activeTabIndex: Int = 0
    private var cachedVolumes: [VolumeInfo] = []
    private var quickLookURLs: [URL] = []

    convenience init(initialLocation: Location) {
        let win = Self.makeWindow(origin: nil)
        self.init(window: win)
        setupHierarchy()
        let firstTab = makeTab(location: initialLocation)
        tabs = [firstTab]
        activeTabIndex = 0
        refreshVolumesAsync()
        syncAllViews(reloadActive: true)
    }

    convenience init(initialTab: ExplorerTabModel, originScreenPoint: NSPoint) {
        let win = Self.makeWindow(origin: originScreenPoint)
        self.init(window: win)
        setupHierarchy()
        var tab = initialTab
        tab.watcher?.stop()
        tab.watcher = nil
        tab.searchHandle?.cancel()
        tab.searchHandle = nil
        tabs = [tab]
        activeTabIndex = 0
        refreshVolumesAsync()
        syncAllViews(reloadActive: true)
    }

    private static func makeWindow(origin: NSPoint?) -> NSWindow {
        let rect = NSRect(x: 0, y: 0, width: 1180, height: 740)
        let win = NSWindow(
            contentRect: rect,
            styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
            backing: .buffered,
            defer: false
        )
        win.isReleasedWhenClosed = false
        win.titlebarAppearsTransparent = true
        win.titleVisibility = .hidden
        win.minSize = NSSize(width: 680, height: 420)
        win.isMovableByWindowBackground = false
        win.tabbingMode = .disallowed
        if let pt = origin {
            win.setFrameOrigin(NSPoint(x: pt.x - 120, y: pt.y - 700))
        } else {
            win.center()
        }
        return win
    }

    private func setupHierarchy() {
        guard let win = window else { return }
        win.delegate = self
        win.contentView = rootView

        tabStrip.delegate = self
        navBar.delegate = self
        commandBar.delegate = self
        navPane.delegate = self
        homeView.delegate = self
        viewport.delegate = self
        statusBar.delegate = self

        navSplitter.onDragDelta = { [weak self] delta in
            guard let self = self else { return }
            let cur = CGFloat(ExplorerAppState.shared.config.navPaneWidth)
            let clamped = min(480.0, max(140.0, cur + delta))
            ExplorerAppState.shared.config.navPaneWidth = Double(clamped)
            self.performLayout()
        }
        navSplitter.onDragEnded = {
            ExplorerAppState.shared.saveConfig()
        }

        detailsSplitter.onDragDelta = { [weak self] delta in
            guard let self = self else { return }
            let cur = CGFloat(ExplorerAppState.shared.config.detailsPaneWidth)
            let clamped = min(520.0, max(180.0, cur - delta))
            ExplorerAppState.shared.config.detailsPaneWidth = Double(clamped)
            self.performLayout()
        }
        detailsSplitter.onDragEnded = {
            ExplorerAppState.shared.saveConfig()
        }

        rootView.onLayout = { [weak self] _ in
            self?.performLayout()
        }

        rootView.addSubview(tabStrip)
        rootView.addSubview(navBar)
        rootView.addSubview(commandBar)
        rootView.addSubview(navPane)
        rootView.addSubview(navSplitter)
        rootView.addSubview(homeView)
        rootView.addSubview(viewport)
        rootView.addSubview(detailsSplitter)
        rootView.addSubview(detailsPane)
        rootView.addSubview(statusBar)

        performLayout()
    }

    private func performLayout() {
        let cfg = ExplorerAppState.shared.config
        let size = rootView.bounds.size
        let layout = ExplorerLayout.compute(
            width: size.width,
            height: size.height,
            navWidth: CGFloat(cfg.navPaneWidth),
            detailsWidth: CGFloat(cfg.detailsPaneWidth),
            showDetailsPane: cfg.showDetailsPane
        )
        tabStrip.frame = layout.tabStrip
        navBar.frame = layout.navBar
        commandBar.frame = layout.commandBar
        navPane.frame = layout.navPane
        navSplitter.frame = layout.navSplitter
        homeView.frame = layout.viewport
        viewport.frame = layout.viewport
        detailsSplitter.isHidden = !cfg.showDetailsPane
        detailsPane.isHidden = !cfg.showDetailsPane
        detailsSplitter.frame = layout.detailsSplitter
        detailsPane.frame = layout.detailsPane
        statusBar.frame = layout.statusBar
    }

    private func makeTab(location: Location) -> ExplorerTabModel {
        let prefs = ExplorerAppState.shared.config.viewPrefs(for: location.key)
        return ExplorerTabModel(
            id: ExplorerAppState.shared.allocateTabID(),
            location: location,
            history: [location],
            historyIndex: 0,
            viewMode: prefs.viewMode,
            sortCol: prefs.sortCol,
            sortOrder: prefs.sortOrder,
            searchQueryText: "",
            searchActive: false,
            snapshot: DirSnapshot(),
            viewIndices: [],
            selectedIndices: [],
            focusedIndex: nil,
            anchorIndex: nil,
            scrollY: 0,
            loading: false,
            statusError: nil,
            watcher: nil,
            generation: 0,
            searchHandle: nil,
            selectionVersion: 0,
            pendingSelectNames: nil,
            pendingRenameName: nil
        )
    }

    private func refreshVolumesAsync() {
        DispatchQueue.global(qos: .utility).async { [weak self] in
            let vols = DirectoryScanner.enumerateVolumes()
            DispatchQueue.main.async {
                guard let self = self else { return }
                self.cachedVolumes = vols
                self.navPane.volumes = vols
                self.homeView.volumes = vols
                self.applyConfigChanges()
            }
        }
    }

    func applyConfigChanges() {
        let cfg = ExplorerAppState.shared.config
        let pinnedURLs = cfg.pinnedFolders.map { URL(fileURLWithPath: $0) }
        navPane.pinnedFolders = pinnedURLs
        navPane.lanPeers = ExplorerAppState.shared.lanPeers()
        homeView.pinnedFolders = pinnedURLs
        viewport.showExtensions = cfg.showExtensions
        commandBar.showHidden = cfg.showHidden
        commandBar.showExtensions = cfg.showExtensions
        commandBar.checkUpdatesOnStartup = cfg.checkUpdatesOnStartup
        commandBar.detailsOpen = cfg.showDetailsPane
        performLayout()
        if !tabs.isEmpty {
            rebuildActiveTabViewIndices()
            syncUIStateFromActiveTab()
        }
    }

    func applyLanPeersUpdate(_ peers: [DiscoveredPeer]) {
        navPane.lanPeers = peers
        if activeTabIndex >= 0 && activeTabIndex < tabs.count && tabs[activeTabIndex].location == .network {
            reloadActiveTab(resetScroll: false)
        }
    }

    // MARK: - Window Delegate & Lifecycle

    func windowWillClose(_ notification: Notification) {
        for i in 0..<tabs.count {
            tabs[i].watcher?.stop()
            tabs[i].watcher = nil
            tabs[i].searchHandle?.cancel()
            tabs[i].searchHandle = nil
        }
        ExplorerAppState.shared.removeWindow(self)
    }

    // MARK: - Tab Management

    func addTab(location: Location, select: Bool = true) {
        let tab = makeTab(location: location)
        tabs.append(tab)
        if select {
            saveActiveScrollState()
            activeTabIndex = tabs.count - 1
            syncAllViews(reloadActive: true)
        } else {
            tabStrip.tabs = tabs
        }
    }

    func closeActiveTab() {
        closeTab(at: activeTabIndex)
    }

    private func closeTab(at index: Int) {
        guard index >= 0 && index < tabs.count else { return }
        if tabs.count == 1 {
            window?.close()
            return
        }
        tabs[index].watcher?.stop()
        tabs[index].searchHandle?.cancel()
        tabs.remove(at: index)
        if activeTabIndex >= tabs.count {
            activeTabIndex = tabs.count - 1
        } else if index < activeTabIndex {
            activeTabIndex -= 1
        }
        syncAllViews(reloadActive: false)
    }

    private func saveActiveScrollState() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        tabs[activeTabIndex].scrollY = viewport.scrollY
    }

    private func syncAllViews(reloadActive: Bool) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        syncUIStateFromActiveTab()
        if reloadActive {
            reloadActiveTab(resetScroll: true)
        } else {
            viewport.setScrollY(tabs[activeTabIndex].scrollY)
        }
    }

    private func syncUIStateFromActiveTab() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let tab = tabs[activeTabIndex]
        let cfg = ExplorerAppState.shared.config

        window?.title = "\(tab.title) — MacExplorer"
        tabStrip.tabs = tabs
        tabStrip.activeIndex = activeTabIndex

        navBar.location = tab.location
        navBar.canBack = tab.historyIndex > 0
        navBar.canForward = tab.historyIndex + 1 < tab.history.count
        navBar.canUp = canNavigateUp(from: tab.location)
        navBar.isLoading = tab.loading
        navBar.searchText = tab.searchQueryText

        navPane.activeLocation = tab.location

        let isHomeOrPC = (tab.location == .home || tab.location == .thisPc)
        homeView.isHidden = !isHomeOrPC
        viewport.isHidden = isHomeOrPC

        if isHomeOrPC {
            homeView.location = tab.location
            homeView.volumes = cachedVolumes
            homeView.pinnedFolders = cfg.pinnedFolders.map { URL(fileURLWithPath: $0) }
        } else {
            viewport.location = tab.location
            viewport.viewMode = tab.viewMode
            viewport.sortCol = tab.sortCol
            viewport.sortOrder = tab.sortOrder
            viewport.showExtensions = cfg.showExtensions
            viewport.searchActive = tab.searchActive
            viewport.snapshot = tab.snapshot
            viewport.viewIndices = tab.viewIndices
            viewport.selectedIndices = tab.selectedIndices
            viewport.focusedIndex = tab.focusedIndex
            viewport.anchorIndex = tab.anchorIndex
        }

        let selectedEntries = activeSelectedEntries()
        let totalCount = isHomeOrPC ? (cachedVolumes.count + 6) : tab.viewIndices.count
        let pasteCount = ExplorerAppState.shared.pasteboardFileURLs().count

        commandBar.location = tab.location
        commandBar.selectionCount = selectedEntries.count
        commandBar.canPaste = pasteCount > 0
        commandBar.itemCount = totalCount
        commandBar.detailsOpen = cfg.showDetailsPane
        commandBar.currentViewMode = tab.viewMode
        commandBar.currentSortCol = tab.sortCol
        commandBar.currentSortOrder = tab.sortOrder
        commandBar.showHidden = cfg.showHidden
        commandBar.showExtensions = cfg.showExtensions
        commandBar.checkUpdatesOnStartup = cfg.checkUpdatesOnStartup
        commandBar.lanWritable = tab.lanWritable
        if case .path(let url) = tab.location {
            commandBar.currentShare = ExplorerAppState.shared.lanService?.findShare(byPath: url.path)
        } else {
            commandBar.currentShare = nil
        }

        detailsPane.location = tab.location
        detailsPane.totalItemCount = totalCount
        detailsPane.selectedEntries = selectedEntries

        var selBytes: UInt64 = 0
        var hasFiles = false
        for e in selectedEntries where !e.isDir {
            selBytes += e.size
            hasFiles = true
        }
        statusBar.totalCount = totalCount
        statusBar.selectionCount = isHomeOrPC ? homeView.selectedURLs().count : selectedEntries.count
        statusBar.selectedBytes = selBytes
        statusBar.hasSelectedFiles = hasFiles
        statusBar.statusNote = tab.statusError ?? (tab.loading ? "Loading..." : nil)
        statusBar.currentViewMode = tab.viewMode
        statusBar.showsViewButtons = !isHomeOrPC
    }

    private func activeSelectedEntries() -> [FileEntry] {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return [] }
        let tab = tabs[activeTabIndex]
        if tab.location == .home || tab.location == .thisPc {
            return []
        }
        return tab.selectedIndices.sorted().compactMap { pos in
            guard pos >= 0 && pos < tab.viewIndices.count else { return nil }
            let entryIdx = tab.viewIndices[pos]
            guard entryIdx >= 0 && entryIdx < tab.snapshot.count else { return nil }
            return tab.snapshot.entries[entryIdx]
        }
    }

    // MARK: - Navigation & History

    private func canNavigateUp(from loc: Location) -> Bool {
        switch loc {
        case .home: return false
        case .thisPc, .recycleBin, .network, .lanShare, .path: return true
        }
    }

    func navigate(to loc: Location, pushHistory: Bool = true) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        if pushHistory && tabs[activeTabIndex].location == loc && !tabs[activeTabIndex].searchActive {
            reloadActiveTab(resetScroll: false)
            return
        }

        tabs[activeTabIndex].watcher?.stop()
        tabs[activeTabIndex].watcher = nil
        tabs[activeTabIndex].searchHandle?.cancel()
        tabs[activeTabIndex].searchHandle = nil
        tabs[activeTabIndex].searchActive = false
        tabs[activeTabIndex].searchQueryText = ""
        tabs[activeTabIndex].selectedIndices = []
        tabs[activeTabIndex].focusedIndex = nil
        tabs[activeTabIndex].anchorIndex = nil
        tabs[activeTabIndex].scrollY = 0
        tabs[activeTabIndex].statusError = nil

        if pushHistory {
            let idx = tabs[activeTabIndex].historyIndex
            if idx + 1 < tabs[activeTabIndex].history.count {
                tabs[activeTabIndex].history.removeSubrange((idx + 1)..<tabs[activeTabIndex].history.count)
            }
            if tabs[activeTabIndex].history.last != loc {
                tabs[activeTabIndex].history.append(loc)
            }
            tabs[activeTabIndex].historyIndex = tabs[activeTabIndex].history.count - 1
        }

        tabs[activeTabIndex].location = loc
        tabs[activeTabIndex].lanWritable = false
        let prefs = ExplorerAppState.shared.config.viewPrefs(for: loc.key)
        tabs[activeTabIndex].viewMode = prefs.viewMode
        tabs[activeTabIndex].sortCol = prefs.sortCol
        tabs[activeTabIndex].sortOrder = prefs.sortOrder

        syncUIStateFromActiveTab()
        reloadActiveTab(resetScroll: true)
    }

    func goBack() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let idx = tabs[activeTabIndex].historyIndex
        guard idx > 0 else { return }
        tabs[activeTabIndex].historyIndex = idx - 1
        let target = tabs[activeTabIndex].history[idx - 1]
        navigate(to: target, pushHistory: false)
    }

    func goForward() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let idx = tabs[activeTabIndex].historyIndex
        guard idx + 1 < tabs[activeTabIndex].history.count else { return }
        tabs[activeTabIndex].historyIndex = idx + 1
        let target = tabs[activeTabIndex].history[idx + 1]
        navigate(to: target, pushHistory: false)
    }

    func goUp() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let loc = tabs[activeTabIndex].location
        switch loc {
        case .home:
            return
        case .thisPc, .recycleBin, .network:
            navigate(to: .home)
        case .lanShare(let addr, let hostName, let shareId, let shareName, let relPath):
            if let parentRel = LanShare.popRelPath(relPath) {
                navigate(to: .lanShare(addr: addr, hostName: hostName, shareId: shareId, shareName: shareName, relPath: parentRel))
            } else {
                navigate(to: .network)
            }
        case .path(let url):
            let std = url.standardizedFileURL.path
            if std == "/" {
                navigate(to: .thisPc)
            } else {
                navigate(to: .path(url.deletingLastPathComponent()))
            }
        }
    }

    // MARK: - Directory Scanning, Watcher & Search

    func reloadActiveTab(resetScroll: Bool = false) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let tabID = tabs[activeTabIndex].id
        let loc = tabs[activeTabIndex].location

        tabs[activeTabIndex].generation &+= 1
        let gen = tabs[activeTabIndex].generation
        tabs[activeTabIndex].loading = true
        tabs[activeTabIndex].statusError = nil

        if resetScroll {
            tabs[activeTabIndex].scrollY = 0
            viewport.setScrollY(0)
        }

        switch loc {
        case .home, .thisPc:
            tabs[activeTabIndex].loading = false
            refreshVolumesAsync()
            syncUIStateFromActiveTab()
        case .recycleBin:
            syncUIStateFromActiveTab()
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let snap = DirectoryScanner.scanTrash()
                DispatchQueue.main.async {
                    self?.applyScannedSnapshot(snap, error: nil, tabID: tabID, gen: gen)
                }
            }
        case .network:
            let peers = ExplorerAppState.shared.lanPeers()
            var entries: [FileEntry] = []
            for peer in peers {
                for share in peer.shares {
                    let badge = share.writable ? "RW" : "RO"
                    let lock = share.pinRequired ? " [PIN]" : ""
                    let display = "\(share.name) on \(peer.hostName) (\(badge)\(lock))"
                    let relEncoded = "\(peer.addr)|\(peer.hostName)|\(share.shareId)|\(share.name)"
                    let url = URL(string: "lan://\(peer.addr)/\(share.shareId)") ?? URL(fileURLWithPath: "/")
                    entries.append(FileEntry(
                        name: display,
                        ext: "",
                        relPath: relEncoded,
                        size: 0,
                        modifiedAt: 0,
                        createdAt: 0,
                        flags: [.dir],
                        fullURL: url
                    ))
                }
            }
            applyScannedSnapshot(DirSnapshot(entries: entries), error: nil, tabID: tabID, gen: gen)
        case .lanShare(let addr, let hostName, let shareId, let shareName, let relPath):
            syncUIStateFromActiveTab()
            let pin = ExplorerAppState.shared.cachedPin(addr: addr, shareId: shareId)
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    let res = try LanShare.listDir(addr: addr, shareId: shareId, relPath: relPath, pin: pin)
                    let fileEntries = res.entries.map { $0.toFileEntry(addr: addr, shareId: shareId, relDir: relPath) }
                    DispatchQueue.main.async {
                        guard let self = self else { return }
                        if let idx = self.tabs.firstIndex(where: { $0.id == tabID }), self.tabs[idx].generation == gen {
                            self.tabs[idx].lanWritable = res.writable
                        }
                        self.applyScannedSnapshot(DirSnapshot(entries: fileEntries), error: nil, tabID: tabID, gen: gen)
                    }
                } catch let lanErr as LanError {
                    DispatchQueue.main.async {
                        guard let self = self else { return }
                        guard let idx = self.tabs.firstIndex(where: { $0.id == tabID }), self.tabs[idx].generation == gen else { return }
                        if lanErr == .pinRequired || lanErr == .invalidPin {
                            let msg = lanErr == .invalidPin
                                ? "Incorrect PIN. Try again for '\(shareName)' on \(hostName):"
                                : "Enter the PIN for '\(shareName)' on \(hostName):"
                            if let newPin = LanDialogs.promptPin(shareName: shareName, hostName: hostName, message: msg) {
                                ExplorerAppState.shared.setCachedPin(newPin, addr: addr, shareId: shareId)
                                self.reloadActiveTab(resetScroll: false)
                                return
                            }
                        }
                        self.applyScannedSnapshot(DirSnapshot(), error: lanErr.localizedDescription, tabID: tabID, gen: gen)
                    }
                } catch {
                    DispatchQueue.main.async {
                        self?.applyScannedSnapshot(DirSnapshot(), error: error.localizedDescription, tabID: tabID, gen: gen)
                    }
                }
            }
        case .path(let url):
            if tabs[activeTabIndex].watcher == nil {
                tabs[activeTabIndex].watcher = DirWatcher(url: url) { [weak self] in
                    guard let self = self else { return }
                    guard let idx = self.tabs.firstIndex(where: { $0.id == tabID }) else { return }
                    if idx == self.activeTabIndex && !self.tabs[idx].searchActive {
                        self.reloadActiveTab(resetScroll: false)
                    }
                }
            }
            syncUIStateFromActiveTab()
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    let snap = try DirectoryScanner.scanDirectory(at: url)
                    DispatchQueue.main.async {
                        self?.applyScannedSnapshot(snap, error: nil, tabID: tabID, gen: gen)
                    }
                } catch {
                    DiagnosticLog.shared.record("Scan error for '\(url.path)': \(error.localizedDescription)")
                    DispatchQueue.main.async {
                        self?.applyScannedSnapshot(DirSnapshot(), error: error.localizedDescription, tabID: tabID, gen: gen)
                    }
                }
            }
        }
    }

    private func applyScannedSnapshot(_ snap: DirSnapshot, error: String?, tabID: UInt64, gen: UInt64) {
        guard let idx = tabs.firstIndex(where: { $0.id == tabID }), tabs[idx].generation == gen else { return }

        let oldSelectedNames: Set<String> = Set(tabs[idx].selectedIndices.compactMap { pos in
            guard pos < tabs[idx].viewIndices.count else { return nil }
            return tabs[idx].snapshot.entries[tabs[idx].viewIndices[pos]].name
        })

        tabs[idx].loading = false
        tabs[idx].statusError = error
        tabs[idx].snapshot = snap

        let pendingNames = tabs[idx].pendingSelectNames
        let pendingRename = tabs[idx].pendingRenameName
        tabs[idx].pendingSelectNames = nil
        tabs[idx].pendingRenameName = nil

        rebuildViewIndices(forTabAt: idx)

        let restoreNames = pendingNames ?? oldSelectedNames
        if !restoreNames.isEmpty {
            var newSel = Set<Int>()
            for (pos, entryIdx) in tabs[idx].viewIndices.enumerated() {
                if restoreNames.contains(snap.entries[entryIdx].name) {
                    newSel.insert(pos)
                }
            }
            tabs[idx].selectedIndices = newSel
            tabs[idx].focusedIndex = newSel.min()
            tabs[idx].anchorIndex = newSel.min()
        } else {
            tabs[idx].selectedIndices = []
            tabs[idx].focusedIndex = nil
            tabs[idx].anchorIndex = nil
        }

        if idx == activeTabIndex {
            syncUIStateFromActiveTab()
            if let renameTarget = pendingRename,
               let pos = tabs[idx].viewIndices.firstIndex(where: { snap.entries[$0].name == renameTarget }) {
                viewport.scrollToEntry(atPos: pos)
                viewport.beginInlineRename(atPos: pos)
            }
        }
    }

    private func rebuildActiveTabViewIndices() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        rebuildViewIndices(forTabAt: activeTabIndex)
    }

    private func rebuildViewIndices(forTabAt idx: Int) {
        let tab = tabs[idx]
        let cfg = ExplorerAppState.shared.config
        let filter: SearchQuery? = (tab.searchActive && !tab.searchQueryText.isEmpty)
            ? SearchEngine.parseQuery(tab.searchQueryText)
            : nil
        tabs[idx].viewIndices = NaturalSort.buildViewIndices(
            snapshot: tab.snapshot,
            showHidden: cfg.showHidden,
            filter: filter,
            sortCol: tab.sortCol,
            sortOrder: tab.sortOrder,
            foldersFirst: true
        )
    }

    private func startRecursiveSearch(queryText: String) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        tabs[activeTabIndex].searchHandle?.cancel()
        tabs[activeTabIndex].searchHandle = nil

        let trimmed = queryText.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else {
            tabs[activeTabIndex].searchActive = false
            tabs[activeTabIndex].searchQueryText = ""
            reloadActiveTab(resetScroll: true)
            return
        }

        guard case .path(let rootURL) = tabs[activeTabIndex].location else {
            tabs[activeTabIndex].searchActive = true
            tabs[activeTabIndex].searchQueryText = trimmed
            rebuildActiveTabViewIndices()
            syncUIStateFromActiveTab()
            return
        }

        let tabID = tabs[activeTabIndex].id
        tabs[activeTabIndex].generation &+= 1
        let gen = tabs[activeTabIndex].generation
        tabs[activeTabIndex].searchActive = true
        tabs[activeTabIndex].searchQueryText = trimmed
        tabs[activeTabIndex].loading = true
        tabs[activeTabIndex].snapshot = DirSnapshot()
        tabs[activeTabIndex].viewIndices = []
        tabs[activeTabIndex].selectedIndices = []
        tabs[activeTabIndex].focusedIndex = nil

        let query = SearchEngine.parseQuery(trimmed)
        let handle = SearchEngine.startRecursiveSearch(root: rootURL, query: query, generation: gen) { [weak self] batchGen, batch, done in
            DispatchQueue.main.async {
                guard let self = self else { return }
                guard let idx = self.tabs.firstIndex(where: { $0.id == tabID }),
                      self.tabs[idx].generation == batchGen else { return }
                if !batch.isEmpty {
                    self.tabs[idx].snapshot.entries.append(contentsOf: batch)
                    self.rebuildViewIndices(forTabAt: idx)
                }
                if done {
                    self.tabs[idx].loading = false
                }
                if idx == self.activeTabIndex {
                    self.syncUIStateFromActiveTab()
                }
            }
        }
        tabs[activeTabIndex].searchHandle = handle
        syncUIStateFromActiveTab()
    }

    // MARK: - Actions & File Operations

    func triggerCommand(_ action: ExplorerCommandAction) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let tab = tabs[activeTabIndex]

        switch action {
        case .newFolder:
            if case .lanShare(let addr, _, let shareId, _, let relPath) = tab.location {
                guard tab.lanWritable else { return }
                let pin = ExplorerAppState.shared.cachedPin(addr: addr, shareId: shareId)
                let alert = NSAlert()
                alert.messageText = "New Remote Folder"
                alert.informativeText = "Enter folder name:"
                alert.addButton(withTitle: "Create")
                alert.addButton(withTitle: "Cancel")
                let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 260, height: 24))
                field.stringValue = "New folder"
                alert.accessoryView = field
                alert.window.initialFirstResponder = field
                guard alert.runModal() == .alertFirstButtonReturn else { return }
                let name = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
                guard !name.isEmpty else { return }
                let targetRel = LanShare.joinRelPath(relPath, name)
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    do {
                        try LanShare.createDir(addr: addr, shareId: shareId, relPath: targetRel, pin: pin)
                        DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                    } catch {
                        DispatchQueue.main.async { self?.showError(error) }
                    }
                }
                return
            }
            guard case .path(let dir) = tab.location else { return }
            do {
                let url = try FileOps.createNewFolder(in: dir)
                tabs[activeTabIndex].pendingSelectNames = [url.lastPathComponent]
                tabs[activeTabIndex].pendingRenameName = url.lastPathComponent
                reloadActiveTab(resetScroll: false)
            } catch {
                showError(error)
            }

        case .newFile:
            guard case .path(let dir) = tab.location else { return }
            do {
                let url = try FileOps.createNewFile(in: dir)
                tabs[activeTabIndex].pendingSelectNames = [url.lastPathComponent]
                tabs[activeTabIndex].pendingRenameName = url.lastPathComponent
                reloadActiveTab(resetScroll: false)
            } catch {
                showError(error)
            }

        case .cut:
            let urls = activeSelectedEntries().map { $0.fullURL }
            guard !urls.isEmpty else { return }
            let pb = NSPasteboard.general
            pb.clearContents()
            pb.writeObjects(urls as [NSURL])
            ExplorerAppState.shared.recordClipboard(isCut: true, pasteboardChangeCount: pb.changeCount)
            syncUIStateFromActiveTab()

        case .copy:
            if case .lanShare = tab.location {
                downloadSelectedRemoteItems()
                return
            }
            let urls = activeSelectedEntries().map { $0.fullURL }
            guard !urls.isEmpty else { return }
            let pb = NSPasteboard.general
            pb.clearContents()
            pb.writeObjects(urls as [NSURL])
            ExplorerAppState.shared.recordClipboard(isCut: false, pasteboardChangeCount: pb.changeCount)
            syncUIStateFromActiveTab()

        case .paste:
            if case .lanShare(let addr, _, let shareId, _, let relPath) = tab.location {
                guard tab.lanWritable else { return }
                let urls = ExplorerAppState.shared.pasteboardFileURLs()
                guard !urls.isEmpty else { return }
                let pin = ExplorerAppState.shared.cachedPin(addr: addr, shareId: shareId)
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    do {
                        for localURL in urls {
                            try LanShare.uploadPathRecursive(addr: addr, shareId: shareId, destRelDir: relPath, pin: pin, localURL: localURL)
                        }
                        DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                    } catch {
                        DispatchQueue.main.async { self?.showError(error) }
                    }
                }
                return
            }
            guard case .path(let destDir) = tab.location else { return }
            let urls = ExplorerAppState.shared.pasteboardFileURLs()
            guard !urls.isEmpty else { return }
            let isCut = ExplorerAppState.shared.isCutActive()
            let tabID = tab.id
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    let resultURLs = isCut
                        ? try FileOps.moveItems(urls, to: destDir)
                        : try FileOps.copyItems(urls, to: destDir)
                    DispatchQueue.main.async {
                        if isCut { ExplorerAppState.shared.clearCutState() }
                        if let idx = self?.tabs.firstIndex(where: { $0.id == tabID }) {
                            self?.tabs[idx].pendingSelectNames = Set(resultURLs.map { $0.lastPathComponent })
                        }
                        self?.reloadActiveTab(resetScroll: false)
                    }
                } catch {
                    DispatchQueue.main.async { self?.showError(error) }
                }
            }

        case .rename:
            viewport.beginInlineRenameForSelection()

        case .delete(let permanent):
            if case .lanShare(let addr, _, let shareId, _, _) = tab.location {
                guard tab.lanWritable else { return }
                let entries = activeSelectedEntries()
                guard !entries.isEmpty else { return }
                let alert = NSAlert()
                alert.messageText = "Delete Remote Item(s)?"
                alert.informativeText = "Are you sure you want to permanently delete \(entries.count) item(s) from the remote share? This cannot be undone."
                alert.alertStyle = .warning
                alert.addButton(withTitle: "Delete")
                alert.addButton(withTitle: "Cancel")
                guard alert.runModal() == .alertFirstButtonReturn else { return }
                let pin = ExplorerAppState.shared.cachedPin(addr: addr, shareId: shareId)
                let relPaths = entries.map { $0.relPath }
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    do {
                        for rel in relPaths {
                            try LanShare.delete(addr: addr, shareId: shareId, relPath: rel, pin: pin)
                        }
                        DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                    } catch {
                        DispatchQueue.main.async { self?.showError(error) }
                    }
                }
                return
            }
            let urls = activeSelectedEntries().map { $0.fullURL }
            guard !urls.isEmpty else { return }
            let effectivePerm = permanent || (tab.location == .recycleBin)
            if effectivePerm {
                let alert = NSAlert()
                alert.messageText = "Delete Permanently?"
                alert.informativeText = "Are you sure you want to permanently delete \(urls.count) item(s)? This cannot be undone."
                alert.alertStyle = .warning
                alert.addButton(withTitle: "Delete")
                alert.addButton(withTitle: "Cancel")
                guard alert.runModal() == .alertFirstButtonReturn else { return }
            }
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    try FileOps.deleteItems(urls, permanent: effectivePerm)
                    DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                } catch {
                    DispatchQueue.main.async { self?.showError(error) }
                }
            }

        case .restore:
            guard tab.location == .recycleBin else { return }
            let urls = activeSelectedEntries().map { $0.fullURL }
            guard !urls.isEmpty else { return }
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    try FileOps.restoreFromTrash(urls)
                    DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                } catch {
                    DispatchQueue.main.async { self?.showError(error) }
                }
            }

        case .emptyTrash:
            let alert = NSAlert()
            alert.messageText = "Empty Trash?"
            alert.informativeText = "All items in the Trash will be permanently erased."
            alert.alertStyle = .warning
            alert.addButton(withTitle: "Empty Trash")
            alert.addButton(withTitle: "Cancel")
            guard alert.runModal() == .alertFirstButtonReturn else { return }
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    try FileOps.emptyTrash()
                    DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                } catch {
                    DispatchQueue.main.async { self?.showError(error) }
                }
            }

        case .setSortCol(let col):
            if tabs[activeTabIndex].sortCol == col {
                tabs[activeTabIndex].sortOrder = tabs[activeTabIndex].sortOrder.toggled()
            } else {
                tabs[activeTabIndex].sortCol = col
                tabs[activeTabIndex].sortOrder = .ascending
            }
            persistActiveFolderPrefs()
            rebuildActiveTabViewIndices()
            syncUIStateFromActiveTab()

        case .setSortOrder(let order):
            tabs[activeTabIndex].sortOrder = order
            persistActiveFolderPrefs()
            rebuildActiveTabViewIndices()
            syncUIStateFromActiveTab()

        case .setViewMode(let mode):
            tabs[activeTabIndex].viewMode = mode
            persistActiveFolderPrefs()
            syncUIStateFromActiveTab()

        case .toggleDetailsPane:
            ExplorerAppState.shared.config.showDetailsPane.toggle()
            ExplorerAppState.shared.saveConfig()
            ExplorerAppState.shared.syncConfigAcrossWindows()

        case .selectAll:
            let count = tabs[activeTabIndex].viewIndices.count
            if count > 0 {
                tabs[activeTabIndex].selectedIndices = Set(0..<count)
                tabs[activeTabIndex].focusedIndex = 0
                tabs[activeTabIndex].anchorIndex = 0
                syncUIStateFromActiveTab()
            }

        case .refresh:
            IconThumbCache.shared.clearThumbnails()
            reloadActiveTab(resetScroll: false)

        case .toggleShowHidden:
            ExplorerAppState.shared.config.showHidden.toggle()
            ExplorerAppState.shared.saveConfig()
            ExplorerAppState.shared.syncConfigAcrossWindows()

        case .toggleShowExtensions:
            ExplorerAppState.shared.config.showExtensions.toggle()
            ExplorerAppState.shared.saveConfig()
            ExplorerAppState.shared.syncConfigAcrossWindows()

        case .openTerminal:
            if let firstDir = activeSelectedEntries().first(where: { $0.isDir })?.fullURL {
                openInTerminal(url: firstDir)
            } else if case .path(let dir) = tab.location {
                openInTerminal(url: dir)
            }

        case .reportBug:
            openBugReporter()

        // MARK: - LAN Sharing Commands
        case .shareFolder(let writable, let withPin):
            guard case .path(let dir) = tab.location, let svc = ExplorerAppState.shared.lanService else { return }
            let pin = withPin ? LanShare.generateSixDigitPin() : nil
            let cfg = svc.upsertShare(path: dir.path, writable: writable, pin: pin)
            ExplorerAppState.shared.persistLanSharesFromService()
            let uri = svc.shareLanURI(shareId: cfg.shareId)
            if let p = cfg.pin {
                LanDialogs.showInfo(title: "Folder Shared", message: "'\(cfg.name)' is now shared.\nAddress: \(uri)\nPIN: \(p)")
            } else {
                LanDialogs.showInfo(title: "Folder Shared", message: "'\(cfg.name)' is now shared.\nAddress: \(uri)")
            }

        case .shareFolderDialog:
            guard case .path(let dir) = tab.location, let svc = ExplorerAppState.shared.lanService else { return }
            let existing = svc.findShare(byPath: dir.path)
            if let result = LanDialogs.promptShareFolder(folderURL: dir, existing: existing, localAddr: svc.localAddrDisplay()) {
                _ = svc.upsertShare(path: dir.path, name: result.name, writable: result.writable, pin: result.pin)
                ExplorerAppState.shared.persistLanSharesFromService()
            }

        case .manageShares:
            showManageSharesDialog()

        case .toggleShareWritable:
            guard case .path(let dir) = tab.location,
                  let svc = ExplorerAppState.shared.lanService,
                  let existing = svc.findShare(byPath: dir.path) else { return }
            _ = svc.upsertShare(path: existing.path, name: existing.name, writable: !existing.writable, pin: existing.pin)
            ExplorerAppState.shared.persistLanSharesFromService()

        case .rotateSharePin:
            guard case .path(let dir) = tab.location,
                  let svc = ExplorerAppState.shared.lanService,
                  let existing = svc.findShare(byPath: dir.path) else { return }
            let newPin = LanShare.generateSixDigitPin()
            _ = svc.upsertShare(path: existing.path, name: existing.name, writable: existing.writable, pin: newPin)
            ExplorerAppState.shared.persistLanSharesFromService()
            LanDialogs.showInfo(title: "PIN Updated", message: "New PIN for '\(existing.name)': \(newPin)")

        case .clearSharePin:
            guard case .path(let dir) = tab.location,
                  let svc = ExplorerAppState.shared.lanService,
                  let existing = svc.findShare(byPath: dir.path) else { return }
            _ = svc.upsertShare(path: existing.path, name: existing.name, writable: existing.writable, pin: nil)
            ExplorerAppState.shared.persistLanSharesFromService()

        case .copyShareAddress:
            guard let svc = ExplorerAppState.shared.lanService else { return }
            let uri: String?
            if case .path(let dir) = tab.location, let existing = svc.findShare(byPath: dir.path) {
                uri = svc.shareLanURI(shareId: existing.shareId)
            } else {
                uri = tab.location.lanURI
            }
            if let u = uri {
                let pb = NSPasteboard.general
                pb.clearContents()
                pb.setString(u, forType: .string)
            }

        case .stopSharingFolder:
            guard case .path(let dir) = tab.location, let svc = ExplorerAppState.shared.lanService else { return }
            svc.removeShare(byPath: dir.path)
            ExplorerAppState.shared.persistLanSharesFromService()

        case .connectLanPeer:
            guard let addrInput = LanDialogs.promptConnectByIP() else { return }
            guard let svc = ExplorerAppState.shared.lanService else { return }
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    let peer = try svc.connectManualPeer(addrInput)
                    DispatchQueue.main.async {
                        self?.navigate(to: .network)
                        if peer.shares.isEmpty {
                            LanDialogs.showInfo(title: "Connected", message: "Connected to \(peer.hostName) (\(peer.addr)), but no folders are currently shared.")
                        }
                    }
                } catch {
                    DispatchQueue.main.async {
                        LanDialogs.showInfo(title: "Connection Failed", message: error.localizedDescription, isError: true)
                    }
                }
            }

        case .openNetworkView:
            navigate(to: .network)

        case .downloadRemoteSelected:
            downloadSelectedRemoteItems()

        case .enterSharePin:
            guard case .lanShare(let addr, let hostName, let shareId, let shareName, _) = tab.location else { return }
            if let newPin = LanDialogs.promptPin(shareName: shareName, hostName: hostName) {
                ExplorerAppState.shared.setCachedPin(newPin, addr: addr, shareId: shareId)
                reloadActiveTab(resetScroll: false)
            }

        // MARK: - Updater Commands
        case .checkForUpdates:
            ExplorerAppState.shared.checkForUpdates(silentIfUpToDate: false)

        case .toggleCheckUpdatesOnStartup:
            ExplorerAppState.shared.config.checkUpdatesOnStartup.toggle()
            ExplorerAppState.shared.saveConfig()
            ExplorerAppState.shared.syncConfigAcrossWindows()
        }
    }

    private func downloadSelectedRemoteItems() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        guard case .lanShare(let addr, _, let shareId, _, _) = tabs[activeTabIndex].location else { return }
        let entries = activeSelectedEntries().filter { !$0.isDir }
        guard !entries.isEmpty else {
            LanDialogs.showInfo(title: "Download", message: "Select one or more files to download to ~/Downloads.")
            return
        }
        let pin = ExplorerAppState.shared.cachedPin(addr: addr, shareId: shareId)
        let downloadsDir = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
            ?? URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent("Downloads", isDirectory: true)
        DispatchQueue.global(qos: .userInitiated).async {
            do {
                for entry in entries {
                    let dest = downloadsDir.appendingPathComponent(entry.name)
                    _ = try LanShare.downloadFile(addr: addr, shareId: shareId, relPath: entry.relPath, pin: pin, destURL: dest)
                }
                DispatchQueue.main.async {
                    LanDialogs.showInfo(title: "Download Complete", message: "Downloaded \(entries.count) file(s) to \(downloadsDir.path).")
                }
            } catch {
                DispatchQueue.main.async {
                    LanDialogs.showInfo(title: "Download Failed", message: error.localizedDescription, isError: true)
                }
            }
        }
    }

    private func showManageSharesDialog() {
        guard let svc = ExplorerAppState.shared.lanService else { return }
        LanDialogs.promptManageShares(
            shares: svc.localShares(),
            localAddr: svc.localAddrDisplay(),
            onCopyAddress: { cfg in
                let pb = NSPasteboard.general
                pb.clearContents()
                pb.setString(svc.shareLanURI(shareId: cfg.shareId), forType: .string)
            },
            onToggleWritable: { cfg in
                _ = svc.upsertShare(path: cfg.path, name: cfg.name, writable: !cfg.writable, pin: cfg.pin)
                ExplorerAppState.shared.persistLanSharesFromService()
            },
            onRotatePin: { cfg in
                let newPin = LanShare.generateSixDigitPin()
                _ = svc.upsertShare(path: cfg.path, name: cfg.name, writable: cfg.writable, pin: newPin)
                ExplorerAppState.shared.persistLanSharesFromService()
                LanDialogs.showInfo(title: "PIN Generated", message: "PIN for '\(cfg.name)': \(newPin)")
            },
            onClearPin: { cfg in
                _ = svc.upsertShare(path: cfg.path, name: cfg.name, writable: cfg.writable, pin: nil)
                ExplorerAppState.shared.persistLanSharesFromService()
            },
            onRemove: { cfg in
                svc.removeShare(byId: cfg.shareId)
                ExplorerAppState.shared.persistLanSharesFromService()
            }
        )
    }

    private func persistActiveFolderPrefs() {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let tab = tabs[activeTabIndex]
        let prefs = FolderViewPrefs(viewMode: tab.viewMode, sortCol: tab.sortCol, sortOrder: tab.sortOrder)
        ExplorerAppState.shared.config.setViewPrefs(prefs, for: tab.location.key)
        ExplorerAppState.shared.saveConfig()
    }

    private func togglePin(url: URL) {
        let std = url.standardizedFileURL.path
        var pinned = ExplorerAppState.shared.config.pinnedFolders
        if let idx = pinned.firstIndex(where: { URL(fileURLWithPath: $0).standardizedFileURL.path == std }) {
            pinned.remove(at: idx)
        } else {
            pinned.append(std)
        }
        ExplorerAppState.shared.config.pinnedFolders = pinned
        ExplorerAppState.shared.saveConfig()
        ExplorerAppState.shared.syncConfigAcrossWindows()
    }

    private func openInTerminal(url: URL) {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        proc.arguments = ["-a", "Terminal", url.path]
        do {
            try proc.run()
        } catch {
            DiagnosticLog.shared.record("Open in Terminal failed for '\(url.path)': \(error.localizedDescription)")
        }
    }

    private func showGetInfo(for url: URL) {
        let fm = FileManager.default
        let attrs = (try? fm.attributesOfItem(atPath: url.path)) ?? [:]
        let isDir = (attrs[.type] as? FileAttributeType) == .typeDirectory
        let size = (attrs[.size] as? NSNumber)?.uint64Value ?? 0
        let mod = (attrs[.modificationDate] as? Date).map { DateFormatter.localizedString(from: $0, dateStyle: .medium, timeStyle: .short) } ?? "—"
        let crt = (attrs[.creationDate] as? Date).map { DateFormatter.localizedString(from: $0, dateStyle: .medium, timeStyle: .short) } ?? "—"
        let perm = (attrs[.posixPermissions] as? NSNumber).map { String(format: "%03o", $0.intValue & 0o777) } ?? "—"

        let alert = NSAlert()
        alert.messageText = url.lastPathComponent.isEmpty ? url.path : url.lastPathComponent
        alert.informativeText = """
        Kind: \(isDir ? "Folder" : (url.pathExtension.isEmpty ? "Document" : "\(url.pathExtension.uppercased()) File"))
        Path: \(url.path)
        Size: \(isDir ? "Folder" : "\(DirSnapshot.formatByteSize(size)) (\(size) bytes)")
        Created: \(crt)
        Modified: \(mod)
        Permissions: \(perm)
        """
        alert.addButton(withTitle: "OK")
        alert.addButton(withTitle: "Show in Finder")
        if alert.runModal() == .alertSecondButtonReturn {
            NSWorkspace.shared.activateFileViewerSelecting([url])
        }
    }

    private func showError(_ error: Error) {
        DiagnosticLog.shared.record("File operation error: \(error.localizedDescription)")
        let alert = NSAlert()
        alert.messageText = "Operation failed"
        alert.informativeText = error.localizedDescription
        alert.alertStyle = .warning
        alert.runModal()
    }

    // MARK: - Bug Reporter & Diagnostics

    func openBugReporter() {
        ExplorerAppState.shared.openBugReporter(from: self)
    }

    func currentDiagnosticStateSummary() -> BugReportStateSummary {
        let tabCount = tabs.count
        let lastCrash = BugReportBuilder.loadLastCrashReport()
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else {
            return BugReportStateSummary(tabCount: tabCount, lastCrashReport: lastCrash)
        }
        let tab = tabs[activeTabIndex]
        let isHomeOrPC = (tab.location == .home || tab.location == .thisPc)
        let itemCount = isHomeOrPC ? (cachedVolumes.count + 6) : tab.viewIndices.count
        return BugReportStateSummary(
            tabCount: tabCount,
            activeViewMode: tab.viewMode.label,
            sortColumn: tab.sortCol.rawValue,
            sortOrder: tab.sortOrder.rawValue,
            itemCount: itemCount,
            activeLocation: tab.location.editText,
            lastCrashReport: lastCrash
        )
    }

    // MARK: - Shortcut Helpers (called from Menu Bar / Responder Chain)

    func focusAddressBar() { navBar.focusAddressBar() }
    func focusSearchBox() { navBar.focusSearchBox() }

    // MARK: - ExplorerTabStripDelegate

    func tabStrip(_ strip: ExplorerTabStripView, didSelectTab index: Int) {
        guard index >= 0 && index < tabs.count && index != activeTabIndex else { return }
        saveActiveScrollState()
        activeTabIndex = index
        syncAllViews(reloadActive: false)
    }

    func tabStrip(_ strip: ExplorerTabStripView, didCloseTab index: Int) {
        closeTab(at: index)
    }

    func tabStripDidClickAdd(_ strip: ExplorerTabStripView) {
        addTab(location: .home, select: true)
    }

    func tabStrip(_ strip: ExplorerTabStripView, didMoveTabFrom fromIdx: Int, to toIdx: Int) {
        guard fromIdx != toIdx,
              fromIdx >= 0 && fromIdx < tabs.count,
              toIdx >= 0 && toIdx < tabs.count else { return }
        let moved = tabs.remove(at: fromIdx)
        tabs.insert(moved, at: toIdx)
        if activeTabIndex == fromIdx {
            activeTabIndex = toIdx
        } else if fromIdx < activeTabIndex && toIdx >= activeTabIndex {
            activeTabIndex -= 1
        } else if fromIdx > activeTabIndex && toIdx <= activeTabIndex {
            activeTabIndex += 1
        }
        tabStrip.tabs = tabs
        tabStrip.activeIndex = activeTabIndex
    }

    func tabStrip(_ strip: ExplorerTabStripView, didTearOffTab index: Int, screenPoint: NSPoint) {
        guard tabs.count > 1, index >= 0 && index < tabs.count else { return }
        let detached = tabs.remove(at: index)
        if activeTabIndex == index {
            activeTabIndex = min(index, tabs.count - 1)
        } else if index < activeTabIndex {
            activeTabIndex -= 1
        }
        syncAllViews(reloadActive: false)
        _ = ExplorerAppState.shared.openWindow(initialTab: detached, screenPoint: screenPoint)
    }

    // MARK: - NavBarDelegate

    func navBarDidClickBack(_ bar: NavBarView) { goBack() }
    func navBarDidClickForward(_ bar: NavBarView) { goForward() }
    func navBarDidClickUp(_ bar: NavBarView) { goUp() }
    func navBarDidClickRefresh(_ bar: NavBarView) { triggerCommand(.refresh) }
    func navBar(_ bar: NavBarView, didNavigateTo location: Location) { navigate(to: location) }

    func navBar(_ bar: NavBarView, didSubmitAddressText text: String) {
        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !trimmed.isEmpty else { return }
        let lower = trimmed.lowercased()
        if lower == "home" {
            navigate(to: .home)
            return
        }
        if lower == "this mac" || lower == "this pc" || lower == "computer" {
            navigate(to: .thisPc)
            return
        }
        if lower == "trash" || lower == "recycle bin" {
            navigate(to: .recycleBin)
            return
        }
        if lower == "network" {
            navigate(to: .network)
            return
        }
        if lower.hasPrefix("lan://") {
            let afterScheme = String(trimmed.dropFirst("lan://".count))
            let parts = afterScheme.split(separator: "/", omittingEmptySubsequences: true).map(String.init)
            guard let hostPart = parts.first, !hostPart.isEmpty else {
                navigate(to: .network)
                return
            }
            if parts.count >= 2 {
                let addr = (try? LanShare.normalizeManualAddr(hostPart)) ?? "\(hostPart):\(LanShare.defaultTcpPort)"
                let shareId = parts[1]
                let relPath = parts.count > 2 ? parts.dropFirst(2).joined(separator: "/") : ""
                navigate(to: .lanShare(addr: addr, hostName: hostPart, shareId: shareId, shareName: shareId, relPath: relPath))
            } else if let svc = ExplorerAppState.shared.lanService {
                DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                    if let _ = try? svc.connectManualPeer(trimmed) {
                        DispatchQueue.main.async { self?.navigate(to: .network) }
                    }
                }
            }
            return
        }
        let expanded = (trimmed as NSString).expandingTildeInPath
        let url = URL(fileURLWithPath: expanded).standardizedFileURL
        var isDir: ObjCBool = false
        if FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir) {
            if isDir.boolValue {
                navigate(to: .path(url))
            } else if !NSWorkspace.shared.open(url) {
                DiagnosticLog.shared.record("Navigation error: failed to open '\(url.path)'")
            }
        } else {
            DiagnosticLog.shared.record("Navigation error: location not found '\(trimmed)'")
            let alert = NSAlert()
            alert.messageText = "Location not found"
            alert.informativeText = "Cannot find '\(trimmed)'."
            alert.alertStyle = .warning
            alert.runModal()
        }
    }

    func navBar(_ bar: NavBarView, didUpdateSearchText text: String, commit: Bool) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        if commit {
            startRecursiveSearch(queryText: text)
            return
        }
        tabs[activeTabIndex].searchHandle?.cancel()
        tabs[activeTabIndex].searchHandle = nil

        let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if trimmed.isEmpty {
            let wasSearch = tabs[activeTabIndex].searchActive
            tabs[activeTabIndex].searchActive = false
            tabs[activeTabIndex].searchQueryText = ""
            if wasSearch {
                reloadActiveTab(resetScroll: true)
            } else {
                rebuildActiveTabViewIndices()
                syncUIStateFromActiveTab()
            }
        } else {
            tabs[activeTabIndex].searchActive = true
            tabs[activeTabIndex].searchQueryText = trimmed
            rebuildActiveTabViewIndices()
            syncUIStateFromActiveTab()
        }
    }

    func navBar(_ bar: NavBarView, didRequestHistoryMenu isForward: Bool, anchorPoint: NSPoint) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let tab = tabs[activeTabIndex]
        let menu = NSMenu()
        if isForward {
            guard tab.historyIndex + 1 < tab.history.count else { return }
            for i in (tab.historyIndex + 1)..<tab.history.count {
                let item = menu.addItem(withTitle: tab.history[i].title, action: #selector(onHistoryPick(_:)), keyEquivalent: "")
                item.target = self
                item.tag = i
            }
        } else {
            guard tab.historyIndex > 0 else { return }
            for i in stride(from: tab.historyIndex - 1, through: 0, by: -1) {
                let item = menu.addItem(withTitle: tab.history[i].title, action: #selector(onHistoryPick(_:)), keyEquivalent: "")
                item.target = self
                item.tag = i
            }
        }
        menu.popUp(positioning: nil, at: anchorPoint, in: navBar)
    }

    @objc private func onHistoryPick(_ sender: NSMenuItem) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let idx = sender.tag
        guard idx >= 0 && idx < tabs[activeTabIndex].history.count else { return }
        tabs[activeTabIndex].historyIndex = idx
        navigate(to: tabs[activeTabIndex].history[idx], pushHistory: false)
    }

    // MARK: - CommandBarDelegate

    func commandBar(_ bar: CommandBarView, didTrigger action: ExplorerCommandAction) {
        triggerCommand(action)
    }

    // MARK: - NavPaneDelegate

    func navPane(_ pane: NavPaneView, didNavigateTo location: Location) {
        navigate(to: location)
    }

    func navPane(_ pane: NavPaneView, didRightClickPath url: URL, screenPoint: NSPoint) {
        let menu = NSMenu()
        let openItem = menu.addItem(withTitle: "Open", action: #selector(navCtxOpen(_:)), keyEquivalent: "")
        openItem.target = self
        openItem.representedObject = url

        let tabItem = menu.addItem(withTitle: "Open in new tab", action: #selector(navCtxNewTab(_:)), keyEquivalent: "")
        tabItem.target = self
        tabItem.representedObject = url

        let std = url.standardizedFileURL.path
        let isPinned = ExplorerAppState.shared.config.pinnedFolders.contains { URL(fileURLWithPath: $0).standardizedFileURL.path == std }
        let pinItem = menu.addItem(withTitle: isPinned ? "Unpin from Quick Access" : "Pin to Quick Access", action: #selector(navCtxPin(_:)), keyEquivalent: "")
        pinItem.target = self
        pinItem.representedObject = url

        menu.addItem(.separator())
        let termItem = menu.addItem(withTitle: "Open in Terminal", action: #selector(navCtxTerminal(_:)), keyEquivalent: "")
        termItem.target = self
        termItem.representedObject = url

        let finderItem = menu.addItem(withTitle: "Show in Finder", action: #selector(navCtxFinder(_:)), keyEquivalent: "")
        finderItem.target = self
        finderItem.representedObject = url

        menu.popUp(positioning: nil, at: NSEvent.mouseLocation, in: nil)
    }

    @objc private func navCtxOpen(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { navigate(to: .path(u)) }
    }
    @objc private func navCtxNewTab(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { addTab(location: .path(u), select: true) }
    }
    @objc private func navCtxPin(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { togglePin(url: u) }
    }
    @objc private func navCtxTerminal(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { openInTerminal(url: u) }
    }
    @objc private func navCtxFinder(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { NSWorkspace.shared.activateFileViewerSelecting([u]) }
    }

    // MARK: - HomeViewDelegate

    func homeView(_ view: HomeView, didNavigateTo location: Location) {
        navigate(to: location)
    }

    func homeView(_ view: HomeView, didOpenInNewTab location: Location) {
        addTab(location: location, select: true)
    }

    func homeView(_ view: HomeView, didUpdateSelection selectedURLs: [URL]) {
        statusBar.selectionCount = selectedURLs.count
        statusBar.hasSelectedFiles = false
    }

    func homeView(_ view: HomeView, didTogglePin url: URL) {
        togglePin(url: url)
    }

    func homeView(_ view: HomeView, didOpenInTerminal url: URL) {
        openInTerminal(url: url)
    }

    func homeView(_ view: HomeView, didShowGetInfo url: URL) {
        showGetInfo(for: url)
    }

    // MARK: - FileViewportDelegate

    func fileViewportDidUpdateSelection(_ view: FileViewportView) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        tabs[activeTabIndex].selectedIndices = view.selectedIndices
        tabs[activeTabIndex].focusedIndex = view.focusedIndex
        tabs[activeTabIndex].anchorIndex = view.anchorIndex
        syncUIStateFromActiveTab()
    }

    func fileViewport(_ view: FileViewportView, didActivateEntry entry: FileEntry) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let loc = tabs[activeTabIndex].location
        if loc == .network {
            let parts = entry.relPath.split(separator: "|", maxSplits: 3, omittingEmptySubsequences: false).map(String.init)
            if parts.count == 4 {
                navigate(to: .lanShare(addr: parts[0], hostName: parts[1], shareId: parts[2], shareName: parts[3], relPath: ""))
            }
            return
        }
        if case .lanShare(let addr, let hostName, let shareId, let shareName, _) = loc {
            if entry.isDir {
                navigate(to: .lanShare(addr: addr, hostName: hostName, shareId: shareId, shareName: shareName, relPath: entry.relPath))
            } else {
                downloadSelectedRemoteItems()
            }
            return
        }
        if entry.isDir {
            navigate(to: .path(entry.fullURL))
        } else if !NSWorkspace.shared.open(entry.fullURL) {
            DiagnosticLog.shared.record("Open file failed: '\(entry.fullURL.path)'")
        }
    }

    func fileViewport(_ view: FileViewportView, didClickSortColumn col: SortColumn) {
        triggerCommand(.setSortCol(col))
    }

    func fileViewport(_ view: FileViewportView, didChangeViewMode mode: ViewMode) {
        triggerCommand(.setViewMode(mode))
    }

    func fileViewport(_ view: FileViewportView, didRequestRename entry: FileEntry, to newName: String) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        if case .lanShare(let addr, _, let shareId, _, _) = tabs[activeTabIndex].location {
            guard tabs[activeTabIndex].lanWritable else { return }
            let pin = ExplorerAppState.shared.cachedPin(addr: addr, shareId: shareId)
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                do {
                    try LanShare.rename(addr: addr, shareId: shareId, relPath: entry.relPath, newName: newName, pin: pin)
                    DispatchQueue.main.async { self?.reloadActiveTab(resetScroll: false) }
                } catch {
                    DispatchQueue.main.async { self?.showError(error) }
                }
            }
            return
        }
        do {
            let dest = try FileOps.renameItem(at: entry.fullURL, to: newName)
            tabs[activeTabIndex].pendingSelectNames = [dest.lastPathComponent]
            reloadActiveTab(resetScroll: false)
        } catch {
            showError(error)
        }
    }

    func fileViewport(_ view: FileViewportView, didTrigger action: ExplorerCommandAction) {
        triggerCommand(action)
    }

    func fileViewport(_ view: FileViewportView, didTogglePin url: URL) {
        togglePin(url: url)
    }

    func fileViewport(_ view: FileViewportView, didQuickLook entries: [FileEntry]) {
        quickLookURLs = entries.map { $0.fullURL }
        guard !quickLookURLs.isEmpty, let panel = QLPreviewPanel.shared() else { return }
        if QLPreviewPanel.sharedPreviewPanelExists() && panel.isVisible {
            panel.reloadData()
        } else {
            panel.makeKeyAndOrderFront(nil)
        }
    }

    func fileViewport(_ view: FileViewportView, didShowGetInfo url: URL) {
        showGetInfo(for: url)
    }

    func fileViewport(_ view: FileViewportView, didReceiveDrop urls: [URL], to destDir: URL, isCopy: Bool) {
        guard activeTabIndex >= 0 && activeTabIndex < tabs.count else { return }
        let tabID = tabs[activeTabIndex].id
        DispatchQueue.global(qos: .userInitiated).async { [weak self] in
            do {
                let res = isCopy
                    ? try FileOps.copyItems(urls, to: destDir)
                    : try FileOps.moveItems(urls, to: destDir)
                DispatchQueue.main.async {
                    if let idx = self?.tabs.firstIndex(where: { $0.id == tabID }),
                       case .path(let cur) = self?.tabs[idx].location,
                       cur.standardizedFileURL == destDir.standardizedFileURL {
                        self?.tabs[idx].pendingSelectNames = Set(res.map { $0.lastPathComponent })
                    }
                    self?.reloadActiveTab(resetScroll: false)
                }
            } catch {
                DispatchQueue.main.async { self?.showError(error) }
            }
        }
    }

    func fileViewportCanPaste(_ view: FileViewportView) -> Bool {
        !ExplorerAppState.shared.pasteboardFileURLs().isEmpty
    }

    func fileViewportIsPinned(_ view: FileViewportView, url: URL) -> Bool {
        let std = url.standardizedFileURL.path
        return ExplorerAppState.shared.config.pinnedFolders.contains {
            URL(fileURLWithPath: $0).standardizedFileURL.path == std
        }
    }

    // MARK: - StatusBarDelegate

    func statusBar(_ bar: StatusBarView, didSelectViewMode mode: ViewMode) {
        triggerCommand(.setViewMode(mode))
    }

    // MARK: - QLPreviewPanel

    override func acceptsPreviewPanelControl(_ panel: QLPreviewPanel!) -> Bool {
        return true
    }

    override func beginPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = self
        panel.delegate = self
    }

    override func endPreviewPanelControl(_ panel: QLPreviewPanel!) {
        panel.dataSource = nil
        panel.delegate = nil
    }

    func numberOfPreviewItems(in panel: QLPreviewPanel!) -> Int {
        quickLookURLs.count
    }

    func previewPanel(_ panel: QLPreviewPanel!, previewItemAt index: Int) -> (any QLPreviewItem)! {
        guard index >= 0 && index < quickLookURLs.count else { return nil }
        return quickLookURLs[index] as NSURL
    }
}
