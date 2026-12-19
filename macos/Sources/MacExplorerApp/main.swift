import AppKit
import MacExplorerCore

final class ExplorerAppDelegate: NSObject, NSApplicationDelegate, NSMenuItemValidation {
    private let initialLocation: Location
    private let smokeExitMs: Int?
    private var ipcServer: ExplorerIpcServer?

    init(initialLocation: Location, smokeExitMs: Int?) {
        self.initialLocation = initialLocation
        self.smokeExitMs = smokeExitMs
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        NSApp.mainMenu = buildMainMenu()

        if smokeExitMs == nil {
            let server = ExplorerIpcServer { msg in
                DispatchQueue.main.async {
                    ExplorerAppState.shared.handleIpcOpen(path: msg.path)
                }
            }
            server.start()
            self.ipcServer = server
            ExplorerAppState.shared.startLanService()
        }

        _ = ExplorerAppState.shared.openWindow(initialLocation: initialLocation)
        NSApp.activate(ignoringOtherApps: true)

        if smokeExitMs == nil && ExplorerAppState.shared.config.checkUpdatesOnStartup {
            DispatchQueue.main.asyncAfter(deadline: .now() + 2.0) {
                ExplorerAppState.shared.checkForUpdates(silentIfUpToDate: true)
            }
        }

        if let ms = smokeExitMs {
            DispatchQueue.main.asyncAfter(deadline: .now() + .milliseconds(max(10, ms))) {
                NSApp.terminate(nil)
            }
        }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        return true
    }

    func applicationWillTerminate(_ notification: Notification) {
        ExplorerAppState.shared.stopLanService()
        ipcServer?.stop()
        ipcServer = nil
    }

    // MARK: - Menu Actions

    private var activeWC: ExplorerWindowController? {
        NSApp.keyWindow?.windowController as? ExplorerWindowController
    }

    private var isEditingText: Bool {
        NSApp.keyWindow?.firstResponder is NSText
    }

    func validateMenuItem(_ menuItem: NSMenuItem) -> Bool {
        switch menuItem.action {
        case #selector(menuNewWindow(_:)),
             #selector(menuReportBug(_:)),
             #selector(menuCheckForUpdates(_:)):
            return true
        case #selector(menuCloseTab(_:)):
            return NSApp.keyWindow != nil
        case #selector(menuNewFolder(_:)),
             #selector(menuRename(_:)),
             #selector(menuMoveToTrash(_:)),
             #selector(menuDeleteImmediately(_:)),
             #selector(menuUp(_:)):
            return activeWC != nil && !isEditingText
        case #selector(menuNewTab(_:)),
             #selector(menuFocusAddress(_:)),
             #selector(menuFocusSearch(_:)),
             #selector(menuRefresh(_:)),
             #selector(menuToggleDetailsPane(_:)),
             #selector(menuToggleHidden(_:)),
             #selector(menuViewDetails(_:)),
             #selector(menuViewLargeIcons(_:)),
             #selector(menuBack(_:)),
             #selector(menuForward(_:)):
            return activeWC != nil
        default:
            return true
        }
    }

    @objc private func menuNewTab(_ sender: Any?) {
        activeWC?.addTab(location: .home, select: true)
    }

    @objc private func menuNewWindow(_ sender: Any?) {
        _ = ExplorerAppState.shared.openWindow(initialLocation: .home)
    }

    @objc private func menuCloseTab(_ sender: Any?) {
        if let wc = NSApp.keyWindow?.windowController as? ExplorerWindowController {
            wc.closeActiveTab()
        } else {
            NSApp.keyWindow?.performClose(sender)
        }
    }

    @objc private func menuNewFolder(_ sender: Any?) {
        guard !isEditingText else { return }
        activeWC?.triggerCommand(.newFolder)
    }

    @objc private func menuRename(_ sender: Any?) {
        guard !isEditingText else { return }
        activeWC?.triggerCommand(.rename)
    }

    @objc private func menuMoveToTrash(_ sender: Any?) {
        guard !isEditingText else { return }
        activeWC?.triggerCommand(.delete(permanent: false))
    }

    @objc private func menuDeleteImmediately(_ sender: Any?) {
        guard !isEditingText else { return }
        activeWC?.triggerCommand(.delete(permanent: true))
    }

    @objc private func menuFocusAddress(_ sender: Any?) {
        activeWC?.focusAddressBar()
    }

    @objc private func menuFocusSearch(_ sender: Any?) {
        activeWC?.focusSearchBox()
    }

    @objc private func menuRefresh(_ sender: Any?) {
        activeWC?.triggerCommand(.refresh)
    }

    @objc private func menuToggleDetailsPane(_ sender: Any?) {
        activeWC?.triggerCommand(.toggleDetailsPane)
    }

    @objc private func menuToggleHidden(_ sender: Any?) {
        activeWC?.triggerCommand(.toggleShowHidden)
    }

    @objc private func menuViewDetails(_ sender: Any?) {
        activeWC?.triggerCommand(.setViewMode(.details))
    }

    @objc private func menuViewLargeIcons(_ sender: Any?) {
        activeWC?.triggerCommand(.setViewMode(.largeIcons))
    }

    @objc private func menuBack(_ sender: Any?) {
        activeWC?.goBack()
    }

    @objc private func menuForward(_ sender: Any?) {
        activeWC?.goForward()
    }

    @objc private func menuUp(_ sender: Any?) {
        guard !isEditingText else { return }
        activeWC?.goUp()
    }

    @objc private func menuReportBug(_ sender: Any?) {
        ExplorerAppState.shared.openBugReporter(from: activeWC)
    }

    @objc private func menuCheckForUpdates(_ sender: Any?) {
        ExplorerAppState.shared.checkForUpdates(silentIfUpToDate: false)
    }

    // MARK: - Main Menu Construction

    private func buildMainMenu() -> NSMenu {
        let mainMenu = NSMenu()

        // App menu
        let appItem = NSMenuItem()
        let appMenu = NSMenu(title: "MacExplorer")
        appMenu.addItem(withTitle: "About MacExplorer", action: #selector(NSApplication.orderFrontStandardAboutPanel(_:)), keyEquivalent: "")
        appMenu.addItem(makeItem("Check for Updates...", action: #selector(menuCheckForUpdates(_:)), key: "", mods: []))
        appMenu.addItem(.separator())
        appMenu.addItem(withTitle: "Quit MacExplorer", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        appItem.submenu = appMenu
        mainMenu.addItem(appItem)

        // File menu
        let fileItem = NSMenuItem()
        let fileMenu = NSMenu(title: "File")
        fileMenu.addItem(makeItem("New Tab", action: #selector(menuNewTab(_:)), key: "t", mods: [.command]))
        fileMenu.addItem(makeItem("New Window", action: #selector(menuNewWindow(_:)), key: "n", mods: [.command]))
        fileMenu.addItem(makeItem("New Folder", action: #selector(menuNewFolder(_:)), key: "n", mods: [.command, .shift]))
        fileMenu.addItem(.separator())
        fileMenu.addItem(makeItem("Close Tab", action: #selector(menuCloseTab(_:)), key: "w", mods: [.command]))
        fileItem.submenu = fileMenu
        mainMenu.addItem(fileItem)

        // Edit menu (Cut/Copy/Paste/SelectAll go through First Responder so NSTextField & FileViewportView both work)
        let editItem = NSMenuItem()
        let editMenu = NSMenu(title: "Edit")
        editMenu.addItem(withTitle: "Cut", action: #selector(NSText.cut(_:)), keyEquivalent: "x")
        editMenu.addItem(withTitle: "Copy", action: #selector(NSText.copy(_:)), keyEquivalent: "c")
        editMenu.addItem(withTitle: "Paste", action: #selector(NSText.paste(_:)), keyEquivalent: "v")
        editMenu.addItem(withTitle: "Select All", action: #selector(NSResponder.selectAll(_:)), keyEquivalent: "a")
        editMenu.addItem(.separator())
        editMenu.addItem(makeItem("Rename", action: #selector(menuRename(_:)), key: "", mods: []))
        editMenu.addItem(makeItem("Move to Trash", action: #selector(menuMoveToTrash(_:)), key: "\u{08}", mods: [.command]))
        editMenu.addItem(makeItem("Delete Immediately", action: #selector(menuDeleteImmediately(_:)), key: "\u{08}", mods: [.command, .option]))
        editItem.submenu = editMenu
        mainMenu.addItem(editItem)

        // View menu
        let viewItem = NSMenuItem()
        let viewMenu = NSMenu(title: "View")
        viewMenu.addItem(makeItem("Details", action: #selector(menuViewDetails(_:)), key: "1", mods: [.command]))
        viewMenu.addItem(makeItem("Large Icons", action: #selector(menuViewLargeIcons(_:)), key: "2", mods: [.command]))
        viewMenu.addItem(.separator())
        viewMenu.addItem(makeItem("Toggle Details Pane", action: #selector(menuToggleDetailsPane(_:)), key: "p", mods: [.option, .shift]))
        viewMenu.addItem(makeItem("Show Hidden Files", action: #selector(menuToggleHidden(_:)), key: ".", mods: [.command, .shift]))
        viewMenu.addItem(.separator())
        let f5Key = String(UnicodeScalar(NSF5FunctionKey)!)
        viewMenu.addItem(makeItem("Refresh", action: #selector(menuRefresh(_:)), key: f5Key, mods: []))
        viewMenu.addItem(makeItem("Reload", action: #selector(menuRefresh(_:)), key: "r", mods: [.command]))
        viewItem.submenu = viewMenu
        mainMenu.addItem(viewItem)

        // Go menu
        let goItem = NSMenuItem()
        let goMenu = NSMenu(title: "Go")
        goMenu.addItem(makeItem("Back", action: #selector(menuBack(_:)), key: "[", mods: [.command]))
        goMenu.addItem(makeItem("Forward", action: #selector(menuForward(_:)), key: "]", mods: [.command]))
        let upKey = String(UnicodeScalar(NSUpArrowFunctionKey)!)
        goMenu.addItem(makeItem("Enclosing Folder", action: #selector(menuUp(_:)), key: upKey, mods: [.command]))
        goMenu.addItem(.separator())
        goMenu.addItem(makeItem("Focus Address Bar", action: #selector(menuFocusAddress(_:)), key: "l", mods: [.command]))
        goMenu.addItem(makeItem("Search", action: #selector(menuFocusSearch(_:)), key: "f", mods: [.command]))
        goItem.submenu = goMenu
        mainMenu.addItem(goItem)

        // Window menu
        let winItem = NSMenuItem()
        let winMenu = NSMenu(title: "Window")
        winMenu.addItem(withTitle: "Minimize", action: #selector(NSWindow.performMiniaturize(_:)), keyEquivalent: "m")
        winMenu.addItem(withTitle: "Zoom", action: #selector(NSWindow.performZoom(_:)), keyEquivalent: "")
        winItem.submenu = winMenu
        mainMenu.addItem(winItem)

        // Help menu
        let helpItem = NSMenuItem()
        let helpMenu = NSMenu(title: "Help")
        helpMenu.addItem(makeItem("Check for Updates...", action: #selector(menuCheckForUpdates(_:)), key: "", mods: []))
        helpMenu.addItem(.separator())
        helpMenu.addItem(makeItem("Report a Bug...", action: #selector(menuReportBug(_:)), key: "b", mods: [.command, .option]))
        helpItem.submenu = helpMenu
        mainMenu.addItem(helpItem)

        return mainMenu
    }

    private func makeItem(_ title: String, action: Selector, key: String, mods: NSEvent.ModifierFlags) -> NSMenuItem {
        let item = NSMenuItem(title: title, action: action, keyEquivalent: key)
        item.target = self
        item.keyEquivalentModifierMask = mods
        return item
    }
}

// MARK: - CLI Parsing & Entry Point

private func parseCLIArguments(_ args: [String]) -> (pathArg: String?, smokeExitMs: Int?) {
    var pathArg: String? = nil
    var smokeExitMs: Int? = nil
    var i = 1
    while i < args.count {
        let arg = args[i]
        if arg == "--smoke-exit-ms", i + 1 < args.count {
            smokeExitMs = Int(args[i + 1])
            i += 2
            continue
        }
        if !arg.hasPrefix("-") && pathArg == nil {
            pathArg = arg
        }
        i += 1
    }
    return (pathArg, smokeExitMs)
}

private func resolveInitialLocation(pathArg: String?) -> (Location, String?) {
    guard let raw = pathArg, !raw.isEmpty else {
        return (.home, nil)
    }
    let expanded = (raw as NSString).expandingTildeInPath
    let url: URL
    if expanded.hasPrefix("/") {
        url = URL(fileURLWithPath: expanded).standardizedFileURL
    } else {
        let cwd = URL(fileURLWithPath: FileManager.default.currentDirectoryPath, isDirectory: true)
        url = cwd.appendingPathComponent(expanded).standardizedFileURL
    }
    let loc = DirectoryScanner.resolveFallbackLocation(for: url)
    return (loc, url.path)
}

NSSetUncaughtExceptionHandler { exception in
    BugReportBuilder.recordUncaughtException(exception)
}

let (cliPath, cliSmokeMs) = parseCLIArguments(CommandLine.arguments)
let (initialLocation, resolvedPath) = resolveInitialLocation(pathArg: cliPath)

if cliSmokeMs == nil {
    if ExplorerIpc.trySend(ExplorerIpcMessage(path: resolvedPath)) {
        exit(0)
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.regular)
let delegate = ExplorerAppDelegate(initialLocation: initialLocation, smokeExitMs: cliSmokeMs)
app.delegate = delegate
app.run()
