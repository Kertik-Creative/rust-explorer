import AppKit
import MacExplorerCore

enum ExplorerCommandAction {
    case newFolder
    case newFile
    case cut
    case copy
    case paste
    case rename
    case delete(permanent: Bool)
    case restore
    case emptyTrash
    case setSortCol(SortColumn)
    case setSortOrder(SortOrder)
    case setViewMode(ViewMode)
    case toggleDetailsPane
    case selectAll
    case refresh
    case toggleShowHidden
    case toggleShowExtensions
    case openTerminal
    case reportBug
    // LAN Sharing
    case shareFolder(writable: Bool, withPin: Bool)
    case shareFolderDialog
    case manageShares
    case toggleShareWritable
    case rotateSharePin
    case clearSharePin
    case copyShareAddress
    case stopSharingFolder
    case connectLanPeer
    case openNetworkView
    case downloadRemoteSelected
    case enterSharePin
    // Updater
    case checkForUpdates
    case toggleCheckUpdatesOnStartup
}

protocol CommandBarDelegate: AnyObject {
    func commandBar(_ bar: CommandBarView, didTrigger action: ExplorerCommandAction)
}

final class CommandBarView: NSView {
    weak var delegate: CommandBarDelegate?

    var location: Location = .home { didSet { needsDisplay = true } }
    var selectionCount: Int = 0 { didSet { needsDisplay = true } }
    var canPaste: Bool = false { didSet { needsDisplay = true } }
    var itemCount: Int = 0 { didSet { needsDisplay = true } }
    var detailsOpen: Bool = false { didSet { needsDisplay = true } }
    var currentViewMode: ViewMode = .details { didSet { needsDisplay = true } }
    var currentSortCol: SortColumn = .name { didSet { needsDisplay = true } }
    var currentSortOrder: SortOrder = .ascending { didSet { needsDisplay = true } }
    var showHidden: Bool = false
    var showExtensions: Bool = true
    var lanWritable: Bool = false { didSet { needsDisplay = true } }
    var checkUpdatesOnStartup: Bool = true
    var currentShare: SharedFolderConfig? = nil

    private enum BtnKind {
        case newMenu
        case cut
        case copy
        case paste
        case rename
        case delete
        case restore
        case emptyTrash
        case shareMenu
        case sortMenu
        case viewMenu
        case moreMenu
        case detailsToggle
    }

    private struct BtnItem {
        let rect: CGRect
        let kind: BtnKind
        let symbol: String
        let label: String
        let enabled: Bool
        let active: Bool
    }

    private var buttons: [BtnItem] = []
    private var separators: [CGFloat] = []
    private var hoverIdx: Int?
    private var trackingRef: NSTrackingArea?

    override var isFlipped: Bool { true }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingRef { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways], owner: self, userInfo: nil)
        addTrackingArea(t)
        trackingRef = t
    }

    private func rebuild() {
        buttons.removeAll()
        separators.removeAll()
        let isPath: Bool
        if case .path = location { isPath = true } else { isPath = false }
        let isLanShare: Bool
        if case .lanShare = location { isLanShare = true } else { isLanShare = false }
        let isTrash = (location == .recycleBin)
        let canWrite = isPath || (isLanShare && lanWritable)

        var x: CGFloat = 10
        let y: CGFloat = 7
        let h: CGFloat = 34

        func add(_ w: CGFloat, _ kind: BtnKind, _ sym: String, _ lbl: String, enabled: Bool, active: Bool = false) {
            buttons.append(BtnItem(rect: CGRect(x: x, y: y, width: w, height: h), kind: kind, symbol: sym, label: lbl, enabled: enabled, active: active))
            x += w + 4
        }
        func sep() {
            separators.append(x + 3)
            x += 10
        }

        if !isTrash {
            add(72, .newMenu, "plus.circle", "New ▾", enabled: canWrite)
            sep()
            add(36, .cut, "scissors", "", enabled: isPath && selectionCount > 0)
            add(36, .copy, "doc.on.doc", "", enabled: (isPath || isLanShare) && selectionCount > 0)
            add(36, .paste, "doc.on.clipboard", "", enabled: canWrite && canPaste)
            add(36, .rename, "pencil", "", enabled: canWrite && selectionCount == 1)
            add(36, .delete, "trash", "", enabled: canWrite && selectionCount > 0)
            sep()
            add(82, .shareMenu, "square.and.arrow.up", "Share ▾", enabled: true)
        } else {
            add(82, .restore, "arrow.uturn.backward", "Restore", enabled: selectionCount > 0)
            add(78, .emptyTrash, "trash.slash", "Empty", enabled: itemCount > 0)
            add(36, .delete, "trash", "", enabled: selectionCount > 0)
        }
        sep()
        add(72, .sortMenu, "arrow.up.arrow.down", "Sort ▾", enabled: true)
        add(74, .viewMenu, "square.grid.2x2", "View ▾", enabled: true)
        sep()
        add(36, .moreMenu, "ellipsis", "", enabled: true)

        let detW: CGFloat = 86
        let detX = max(x + 8, bounds.width - detW - 12)
        buttons.append(BtnItem(rect: CGRect(x: detX, y: y, width: detW, height: h), kind: .detailsToggle, symbol: "sidebar.right", label: "Details", enabled: true, active: detailsOpen))
    }

    override func draw(_ dirtyRect: NSRect) {
        rebuild()
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.chromeBg.setFill()
        bounds.fill()

        theme.borderHairline.setFill()
        NSRect(x: 0, y: bounds.height - 1, width: bounds.width, height: 1).fill()

        for sx in separators {
            NSRect(x: sx, y: 12, width: 1, height: 24).fill()
        }

        for (i, b) in buttons.enumerated() {
            let path = NSBezierPath(roundedRect: b.rect, xRadius: 5, yRadius: 5)
            if b.active {
                theme.rowSelected.setFill()
                path.fill()
            } else if b.enabled && hoverIdx == i {
                theme.controlHover.setFill()
                path.fill()
            }

            let fg = b.enabled ? theme.textPrimary : theme.textDisabled
            if let img = NSImage(systemSymbolName: b.symbol, accessibilityDescription: nil) {
                img.isTemplate = true
                fg.set()
                let imgX = b.label.isEmpty ? (b.rect.minX + (b.rect.width - 15) * 0.5) : (b.rect.minX + 9)
                img.draw(in: CGRect(x: imgX, y: b.rect.minY + 9, width: 15, height: 15))
            }
            if !b.label.isEmpty {
                (b.label as NSString).draw(in: CGRect(x: b.rect.minX + 28, y: b.rect.minY + 9, width: b.rect.width - 32, height: 18), withAttributes: [
                    .font: NSFont.systemFont(ofSize: 12.5),
                    .foregroundColor: fg
                ])
            }
        }
    }

    override func mouseMoved(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let nh = buttons.firstIndex(where: { $0.rect.contains(pt) })
        if nh != hoverIdx {
            hoverIdx = nh
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        hoverIdx = nil
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        guard let b = buttons.first(where: { $0.rect.contains(pt) }), b.enabled else { return }
        switch b.kind {
        case .newMenu:
            let menu = NSMenu()
            menu.addItem(withTitle: "Folder", action: #selector(onNewFolder), keyEquivalent: "").target = self
            menu.addItem(.separator())
            menu.addItem(withTitle: "Text Document", action: #selector(onNewFile), keyEquivalent: "").target = self
            menu.popUp(positioning: nil, at: NSPoint(x: b.rect.minX, y: b.rect.maxY + 2), in: self)
        case .cut: delegate?.commandBar(self, didTrigger: .cut)
        case .copy: delegate?.commandBar(self, didTrigger: .copy)
        case .paste: delegate?.commandBar(self, didTrigger: .paste)
        case .rename: delegate?.commandBar(self, didTrigger: .rename)
        case .delete:
            let perm = event.modifierFlags.contains(.shift)
            delegate?.commandBar(self, didTrigger: .delete(permanent: perm))
        case .restore: delegate?.commandBar(self, didTrigger: .restore)
        case .emptyTrash: delegate?.commandBar(self, didTrigger: .emptyTrash)
        case .shareMenu: showShareMenu(at: NSPoint(x: b.rect.minX, y: b.rect.maxY + 2))
        case .sortMenu: showSortMenu(at: NSPoint(x: b.rect.minX, y: b.rect.maxY + 2))
        case .viewMenu: showViewMenu(at: NSPoint(x: b.rect.minX, y: b.rect.maxY + 2))
        case .moreMenu: showMoreMenu(at: NSPoint(x: b.rect.minX, y: b.rect.maxY + 2))
        case .detailsToggle: delegate?.commandBar(self, didTrigger: .toggleDetailsPane)
        }
    }

    private func showSortMenu(at pt: NSPoint) {
        let menu = NSMenu()
        let cols: [(String, SortColumn)] = location == .recycleBin
            ? [("Name", .name), ("Original location", .originalLocation), ("Date deleted", .dateDeleted), ("Size", .size)]
            : [("Name", .name), ("Date modified", .dateModified), ("Type", .itemType), ("Size", .size)]
        for (title, col) in cols {
            let item = menu.addItem(withTitle: title, action: #selector(onSortCol(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = col
            item.state = (currentSortCol == col) ? .on : .off
        }
        menu.addItem(.separator())
        let asc = menu.addItem(withTitle: "Ascending", action: #selector(onSortAsc), keyEquivalent: "")
        asc.target = self
        asc.state = (currentSortOrder == .ascending) ? .on : .off
        let desc = menu.addItem(withTitle: "Descending", action: #selector(onSortDesc), keyEquivalent: "")
        desc.target = self
        desc.state = (currentSortOrder == .descending) ? .on : .off
        menu.popUp(positioning: nil, at: pt, in: self)
    }

    private func showViewMenu(at pt: NSPoint) {
        let menu = NSMenu()
        for mode in ViewMode.allCases {
            let item = menu.addItem(withTitle: mode.label, action: #selector(onViewMode(_:)), keyEquivalent: "")
            item.target = self
            item.representedObject = mode
            item.state = (currentViewMode == mode) ? .on : .off
        }
        menu.addItem(.separator())
        let det = menu.addItem(withTitle: "Details pane", action: #selector(onToggleDetails), keyEquivalent: "")
        det.target = self
        det.state = detailsOpen ? .on : .off
        menu.popUp(positioning: nil, at: pt, in: self)
    }

    private func showShareMenu(at pt: NSPoint) {
        let menu = NSMenu()
        switch location {
        case .path:
            if let cfg = currentShare {
                menu.addItem(withTitle: "Copy share address", action: #selector(onCopyShareAddr), keyEquivalent: "").target = self
                menu.addItem(.separator())
                let rw = menu.addItem(withTitle: "Allow editing (Read-Write)", action: #selector(onToggleShareWritable), keyEquivalent: "")
                rw.target = self
                rw.state = cfg.writable ? .on : .off
                let pinTitle = (cfg.pin?.isEmpty == false) ? "PIN: \(cfg.pin!) (Rotate PIN)" : "Set 6-digit PIN"
                let pinItem = menu.addItem(withTitle: pinTitle, action: #selector(onRotateSharePin), keyEquivalent: "")
                pinItem.target = self
                pinItem.state = cfg.hasPin ? .on : .off
                if cfg.hasPin {
                    menu.addItem(withTitle: "Remove PIN", action: #selector(onClearSharePin), keyEquivalent: "").target = self
                }
                menu.addItem(withTitle: "Edit share settings...", action: #selector(onShareFolderDialog), keyEquivalent: "").target = self
                menu.addItem(.separator())
                menu.addItem(withTitle: "Stop sharing folder", action: #selector(onStopSharing), keyEquivalent: "").target = self
                menu.addItem(.separator())
                menu.addItem(withTitle: "Manage shared folders...", action: #selector(onManageShares), keyEquivalent: "").target = self
                menu.addItem(withTitle: "Connect to PC/Mac by IP...", action: #selector(onConnectLanPeer), keyEquivalent: "").target = self
            } else {
                menu.addItem(withTitle: "Share folder (Read-only)", action: #selector(onShareRO), keyEquivalent: "").target = self
                menu.addItem(withTitle: "Share folder (Read-Write)", action: #selector(onShareRW), keyEquivalent: "").target = self
                menu.addItem(withTitle: "Share with 6-digit PIN", action: #selector(onShareWithPin), keyEquivalent: "").target = self
                menu.addItem(withTitle: "Share folder options...", action: #selector(onShareFolderDialog), keyEquivalent: "").target = self
                menu.addItem(.separator())
                menu.addItem(withTitle: "Manage shared folders...", action: #selector(onManageShares), keyEquivalent: "").target = self
                menu.addItem(withTitle: "Connect to PC/Mac by IP...", action: #selector(onConnectLanPeer), keyEquivalent: "").target = self
                menu.addItem(withTitle: "Open Network view", action: #selector(onOpenNetworkView), keyEquivalent: "").target = self
            }
        case .lanShare:
            let dl = menu.addItem(withTitle: "Download to Downloads", action: #selector(onDownloadRemote), keyEquivalent: "")
            dl.target = self
            dl.isEnabled = selectionCount > 0
            menu.addItem(withTitle: "Copy share address", action: #selector(onCopyShareAddr), keyEquivalent: "").target = self
            menu.addItem(.separator())
            menu.addItem(withTitle: "Enter / change PIN...", action: #selector(onEnterSharePin), keyEquivalent: "").target = self
            menu.addItem(.separator())
            let modeItem = menu.addItem(withTitle: lanWritable ? "Mode: Read-Write" : "Mode: Read-only", action: nil, keyEquivalent: "")
            modeItem.isEnabled = false
            modeItem.state = lanWritable ? .on : .off
        default:
            menu.addItem(withTitle: "Connect to PC/Mac by IP...", action: #selector(onConnectLanPeer), keyEquivalent: "").target = self
            menu.addItem(withTitle: "Manage shared folders...", action: #selector(onManageShares), keyEquivalent: "").target = self
            menu.addItem(withTitle: "Open Network view", action: #selector(onOpenNetworkView), keyEquivalent: "").target = self
        }
        menu.popUp(positioning: nil, at: pt, in: self)
    }

    private func showMoreMenu(at pt: NSPoint) {
        let menu = NSMenu()
        menu.addItem(withTitle: "Select all", action: #selector(onSelectAll), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Refresh", action: #selector(onRefresh), keyEquivalent: "").target = self
        menu.addItem(.separator())
        let hid = menu.addItem(withTitle: "Hidden items", action: #selector(onToggleHidden), keyEquivalent: "")
        hid.target = self
        hid.state = showHidden ? .on : .off
        let ext = menu.addItem(withTitle: "File name extensions", action: #selector(onToggleExt), keyEquivalent: "")
        ext.target = self
        ext.state = showExtensions ? .on : .off
        menu.addItem(.separator())
        menu.addItem(withTitle: "Open in Terminal", action: #selector(onOpenTerminal), keyEquivalent: "").target = self
        menu.addItem(.separator())
        menu.addItem(withTitle: "Check for Updates...", action: #selector(onCheckUpdates), keyEquivalent: "").target = self
        let autoChk = menu.addItem(withTitle: "Auto-Check for Updates", action: #selector(onToggleAutoUpdate), keyEquivalent: "")
        autoChk.target = self
        autoChk.state = checkUpdatesOnStartup ? .on : .off
        menu.addItem(.separator())
        menu.addItem(withTitle: "Report a Bug...", action: #selector(onReportBug), keyEquivalent: "").target = self
        menu.popUp(positioning: nil, at: pt, in: self)
    }

    @objc private func onNewFolder() { delegate?.commandBar(self, didTrigger: .newFolder) }
    @objc private func onNewFile() { delegate?.commandBar(self, didTrigger: .newFile) }
    @objc private func onSortCol(_ sender: NSMenuItem) {
        if let c = sender.representedObject as? SortColumn { delegate?.commandBar(self, didTrigger: .setSortCol(c)) }
    }
    @objc private func onSortAsc() { delegate?.commandBar(self, didTrigger: .setSortOrder(.ascending)) }
    @objc private func onSortDesc() { delegate?.commandBar(self, didTrigger: .setSortOrder(.descending)) }
    @objc private func onViewMode(_ sender: NSMenuItem) {
        if let m = sender.representedObject as? ViewMode { delegate?.commandBar(self, didTrigger: .setViewMode(m)) }
    }
    @objc private func onToggleDetails() { delegate?.commandBar(self, didTrigger: .toggleDetailsPane) }
    @objc private func onSelectAll() { delegate?.commandBar(self, didTrigger: .selectAll) }
    @objc private func onRefresh() { delegate?.commandBar(self, didTrigger: .refresh) }
    @objc private func onToggleHidden() { delegate?.commandBar(self, didTrigger: .toggleShowHidden) }
    @objc private func onToggleExt() { delegate?.commandBar(self, didTrigger: .toggleShowExtensions) }
    @objc private func onOpenTerminal() { delegate?.commandBar(self, didTrigger: .openTerminal) }
    @objc private func onReportBug() { delegate?.commandBar(self, didTrigger: .reportBug) }
    @objc private func onShareRO() { delegate?.commandBar(self, didTrigger: .shareFolder(writable: false, withPin: false)) }
    @objc private func onShareRW() { delegate?.commandBar(self, didTrigger: .shareFolder(writable: true, withPin: false)) }
    @objc private func onShareWithPin() { delegate?.commandBar(self, didTrigger: .shareFolder(writable: true, withPin: true)) }
    @objc private func onShareFolderDialog() { delegate?.commandBar(self, didTrigger: .shareFolderDialog) }
    @objc private func onManageShares() { delegate?.commandBar(self, didTrigger: .manageShares) }
    @objc private func onToggleShareWritable() { delegate?.commandBar(self, didTrigger: .toggleShareWritable) }
    @objc private func onRotateSharePin() { delegate?.commandBar(self, didTrigger: .rotateSharePin) }
    @objc private func onClearSharePin() { delegate?.commandBar(self, didTrigger: .clearSharePin) }
    @objc private func onCopyShareAddr() { delegate?.commandBar(self, didTrigger: .copyShareAddress) }
    @objc private func onStopSharing() { delegate?.commandBar(self, didTrigger: .stopSharingFolder) }
    @objc private func onConnectLanPeer() { delegate?.commandBar(self, didTrigger: .connectLanPeer) }
    @objc private func onOpenNetworkView() { delegate?.commandBar(self, didTrigger: .openNetworkView) }
    @objc private func onDownloadRemote() { delegate?.commandBar(self, didTrigger: .downloadRemoteSelected) }
    @objc private func onEnterSharePin() { delegate?.commandBar(self, didTrigger: .enterSharePin) }
    @objc private func onCheckUpdates() { delegate?.commandBar(self, didTrigger: .checkForUpdates) }
    @objc private func onToggleAutoUpdate() { delegate?.commandBar(self, didTrigger: .toggleCheckUpdatesOnStartup) }
}
