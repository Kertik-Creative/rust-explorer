import AppKit
import MacExplorerCore

protocol HomeViewDelegate: AnyObject {
    func homeView(_ view: HomeView, didNavigateTo location: Location)
    func homeView(_ view: HomeView, didOpenInNewTab location: Location)
    func homeView(_ view: HomeView, didUpdateSelection selectedURLs: [URL])
    func homeView(_ view: HomeView, didTogglePin url: URL)
    func homeView(_ view: HomeView, didOpenInTerminal url: URL)
    func homeView(_ view: HomeView, didShowGetInfo url: URL)
}

final class HomeView: NSView {
    weak var delegate: HomeViewDelegate?

    var location: Location = .home {
        didSet {
            selectedKey = nil
            rebuildCards()
            delegate?.homeView(self, didUpdateSelection: [])
        }
    }
    var volumes: [VolumeInfo] = [] {
        didSet { rebuildCards() }
    }
    var pinnedFolders: [URL] = [] {
        didSet { rebuildCards() }
    }

    private struct FolderCard {
        let key: String
        let title: String
        let subtitle: String
        let symbol: String
        let url: URL
        let isPinned: Bool
        var rect: CGRect
    }

    private struct DriveCard {
        let key: String
        let volume: VolumeInfo
        var rect: CGRect
    }

    private var folderCards: [FolderCard] = []
    private var driveCards: [DriveCard] = []
    private var folderHeaderY: CGFloat = 0
    private var driveHeaderY: CGFloat = 0
    private var contentHeight: CGFloat = 0
    private var scrollY: CGFloat = 0

    private var selectedKey: String?
    private var hoverKey: String?
    private var trackingRef: NSTrackingArea?

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        rebuildCards()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) not supported")
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingRef { removeTrackingArea(t) }
        let t = NSTrackingArea(
            rect: bounds,
            options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways],
            owner: self,
            userInfo: nil
        )
        addTrackingArea(t)
        trackingRef = t
    }

    override func setFrameSize(_ newSize: NSSize) {
        super.setFrameSize(newSize)
        layoutCards()
    }

    func selectedURLs() -> [URL] {
        guard let key = selectedKey else { return [] }
        if let fc = folderCards.first(where: { $0.key == key }) {
            return [fc.url]
        }
        if let dc = driveCards.first(where: { $0.key == key }) {
            return [dc.volume.url]
        }
        return []
    }

    private func rebuildCards() {
        folderCards.removeAll()
        driveCards.removeAll()

        let homeDir = URL(fileURLWithPath: NSHomeDirectory())
        let known: [(String, String, String)] = [
            ("Desktop", "menubar.dock.rectangle", "Desktop"),
            ("Downloads", "arrow.down.circle", "Downloads"),
            ("Documents", "doc.text", "Documents"),
            ("Pictures", "photo", "Pictures"),
            ("Music", "music.note", "Music"),
            ("Movies", "film", "Movies"),
        ]

        var seen = Set<String>()
        let pinnedSet = Set(pinnedFolders.map { $0.standardizedFileURL.path })

        for (title, sym, sub) in known {
            let u = homeDir.appendingPathComponent(sub, isDirectory: true)
            let std = u.standardizedFileURL.path
            seen.insert(std)
            folderCards.append(FolderCard(
                key: "folder:\(std)",
                title: title,
                subtitle: "User folder",
                symbol: sym,
                url: u,
                isPinned: pinnedSet.contains(std),
                rect: .zero
            ))
        }

        if location == .home {
            for p in pinnedFolders {
                let std = p.standardizedFileURL.path
                if seen.insert(std).inserted {
                    folderCards.append(FolderCard(
                        key: "folder:\(std)",
                        title: p.lastPathComponent.isEmpty ? std : p.lastPathComponent,
                        subtitle: p.deletingLastPathComponent().path,
                        symbol: "folder.fill",
                        url: p,
                        isPinned: true,
                        rect: .zero
                    ))
                }
            }
        }

        for vol in volumes {
            let std = vol.url.standardizedFileURL.path
            driveCards.append(DriveCard(
                key: "drive:\(std)",
                volume: vol,
                rect: .zero
            ))
        }

        layoutCards()
        needsDisplay = true
    }

    private func layoutCards() {
        let padX: CGFloat = 24
        let padTop: CGFloat = 18
        let gapX: CGFloat = 12
        let gapY: CGFloat = 12
        let availW = max(210, bounds.width - padX * 2)

        var y = padTop
        folderHeaderY = y
        y += 28

        let fcW: CGFloat = 210
        let fcH: CGFloat = 58
        let fcCols = max(1, Int(floor((availW + gapX) / (fcW + gapX))))
        for i in 0..<folderCards.count {
            let col = i % fcCols
            let row = i / fcCols
            let rx = padX + CGFloat(col) * (fcW + gapX)
            let ry = y + CGFloat(row) * (fcH + gapY)
            folderCards[i].rect = CGRect(x: rx, y: ry, width: fcW, height: fcH)
        }
        let fcRows = folderCards.isEmpty ? 0 : ((folderCards.count + fcCols - 1) / fcCols)
        if fcRows > 0 {
            y += CGFloat(fcRows) * fcH + CGFloat(max(0, fcRows - 1)) * gapY + 24
        }

        driveHeaderY = y
        y += 28

        let dcW: CGFloat = 248
        let dcH: CGFloat = 76
        let dcCols = max(1, Int(floor((availW + gapX) / (dcW + gapX))))
        for i in 0..<driveCards.count {
            let col = i % dcCols
            let row = i / dcCols
            let rx = padX + CGFloat(col) * (dcW + gapX)
            let ry = y + CGFloat(row) * (dcH + gapY)
            driveCards[i].rect = CGRect(x: rx, y: ry, width: dcW, height: dcH)
        }
        let dcRows = driveCards.isEmpty ? 0 : ((driveCards.count + dcCols - 1) / dcCols)
        if dcRows > 0 {
            y += CGFloat(dcRows) * dcH + CGFloat(max(0, dcRows - 1)) * gapY + 24
        }

        contentHeight = y
        let maxScroll = max(0, contentHeight - bounds.height)
        scrollY = min(scrollY, maxScroll)
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.surfaceBase.setFill()
        bounds.fill()

        let headerAttrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 13.5, weight: .semibold),
            .foregroundColor: theme.textPrimary
        ]
        let para = NSMutableParagraphStyle()
        para.lineBreakMode = .byTruncatingTail

        if !folderCards.isEmpty {
            let secTitle = (location == .home) ? "Quick access" : "Folders"
            (secTitle as NSString).draw(at: NSPoint(x: 24, y: folderHeaderY - scrollY), withAttributes: headerAttrs)
        }

        for card in folderCards {
            let r = card.rect.offsetBy(dx: 0, dy: -scrollY)
            if r.maxY < 0 || r.minY > bounds.height { continue }

            let isSel = (selectedKey == card.key)
            let isHover = (hoverKey == card.key)
            let bgPath = NSBezierPath(roundedRect: r, xRadius: 8, yRadius: 8)

            if isSel {
                theme.rowSelected.setFill()
                bgPath.fill()
                theme.accent.setStroke()
            } else if isHover {
                theme.rowHover.setFill()
                bgPath.fill()
                theme.borderHairline.setStroke()
            } else {
                theme.surfaceSecondary.setFill()
                bgPath.fill()
                theme.borderHairline.setStroke()
            }
            bgPath.lineWidth = isSel ? 1.5 : 1.0
            bgPath.stroke()

            if let img = NSImage(systemSymbolName: card.symbol, accessibilityDescription: nil) {
                img.isTemplate = true
                let tint: NSColor = (card.symbol == "folder.fill") ? theme.folderAmber : theme.accent
                tint.set()
                img.draw(in: CGRect(x: r.minX + 12, y: r.minY + 15, width: 26, height: 26))
            }

            (card.title as NSString).draw(
                in: CGRect(x: r.minX + 48, y: r.minY + 11, width: r.width - 58, height: 18),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 13, weight: .medium),
                    .foregroundColor: theme.textPrimary,
                    .paragraphStyle: para
                ]
            )
            (card.subtitle as NSString).draw(
                in: CGRect(x: r.minX + 48, y: r.minY + 31, width: r.width - 58, height: 16),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 11),
                    .foregroundColor: theme.textSecondary,
                    .paragraphStyle: para
                ]
            )
        }

        if !driveCards.isEmpty {
            ("Devices and drives" as NSString).draw(at: NSPoint(x: 24, y: driveHeaderY - scrollY), withAttributes: headerAttrs)
        }

        for card in driveCards {
            let r = card.rect.offsetBy(dx: 0, dy: -scrollY)
            if r.maxY < 0 || r.minY > bounds.height { continue }

            let isSel = (selectedKey == card.key)
            let isHover = (hoverKey == card.key)
            let bgPath = NSBezierPath(roundedRect: r, xRadius: 8, yRadius: 8)

            if isSel {
                theme.rowSelected.setFill()
                bgPath.fill()
                theme.accent.setStroke()
            } else if isHover {
                theme.rowHover.setFill()
                bgPath.fill()
                theme.borderHairline.setStroke()
            } else {
                theme.surfaceSecondary.setFill()
                bgPath.fill()
                theme.borderHairline.setStroke()
            }
            bgPath.lineWidth = isSel ? 1.5 : 1.0
            bgPath.stroke()

            let symName = card.volume.isRemovable ? "externaldrive.fill" : "internaldrive.fill"
            if let img = NSImage(systemSymbolName: symName, accessibilityDescription: nil) {
                img.isTemplate = true
                theme.textSecondary.set()
                img.draw(in: CGRect(x: r.minX + 12, y: r.minY + 14, width: 32, height: 32))
            }

            let textX = r.minX + 54
            let textW = r.width - 66
            (card.volume.name as NSString).draw(
                in: CGRect(x: textX, y: r.minY + 11, width: textW, height: 18),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 13, weight: .medium),
                    .foregroundColor: theme.textPrimary,
                    .paragraphStyle: para
                ]
            )

            let barRect = CGRect(x: textX, y: r.minY + 34, width: textW, height: 10)
            theme.driveBarTrack.setFill()
            NSBezierPath(roundedRect: barRect, xRadius: 3, yRadius: 3).fill()

            let frac = min(1.0, max(0.0, card.volume.usedFraction))
            if frac > 0 {
                let fillColor = frac >= 0.9 ? theme.driveBarCritical : theme.driveBarFill
                fillColor.setFill()
                NSBezierPath(
                    roundedRect: CGRect(x: barRect.minX, y: barRect.minY, width: max(3, barRect.width * CGFloat(frac)), height: barRect.height),
                    xRadius: 3,
                    yRadius: 3
                ).fill()
            }

            let freeStr = DirSnapshot.formatByteSize(card.volume.freeBytes)
            let totalStr = DirSnapshot.formatByteSize(card.volume.totalBytes)
            let capText = "\(freeStr) free of \(totalStr)"
            (capText as NSString).draw(
                in: CGRect(x: textX, y: r.minY + 49, width: textW, height: 16),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 11),
                    .foregroundColor: theme.textSecondary,
                    .paragraphStyle: para
                ]
            )
        }
    }

    private func hitTestCard(at pt: NSPoint) -> (key: String, url: URL, isDrive: Bool, isPinned: Bool)? {
        let docPt = NSPoint(x: pt.x, y: pt.y + scrollY)
        for card in folderCards where card.rect.contains(docPt) {
            return (card.key, card.url, false, card.isPinned)
        }
        for card in driveCards where card.rect.contains(docPt) {
            return (card.key, card.volume.url, true, false)
        }
        return nil
    }

    override func mouseMoved(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let nh = hitTestCard(at: pt)?.key
        if nh != hoverKey {
            hoverKey = nh
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        if hoverKey != nil {
            hoverKey = nil
            needsDisplay = true
        }
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let pt = convert(event.locationInWindow, from: nil)
        if let hit = hitTestCard(at: pt) {
            selectedKey = hit.key
            needsDisplay = true
            delegate?.homeView(self, didUpdateSelection: [hit.url])
            if event.clickCount >= 2 {
                delegate?.homeView(self, didNavigateTo: .path(hit.url))
            }
        } else {
            if selectedKey != nil {
                selectedKey = nil
                needsDisplay = true
                delegate?.homeView(self, didUpdateSelection: [])
            }
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let pt = convert(event.locationInWindow, from: nil)
        guard let hit = hitTestCard(at: pt) else { return }
        selectedKey = hit.key
        needsDisplay = true
        delegate?.homeView(self, didUpdateSelection: [hit.url])

        let menu = NSMenu()
        let openItem = menu.addItem(withTitle: "Open", action: #selector(onCtxOpen(_:)), keyEquivalent: "")
        openItem.target = self
        openItem.representedObject = hit.url

        let tabItem = menu.addItem(withTitle: "Open in new tab", action: #selector(onCtxNewTab(_:)), keyEquivalent: "")
        tabItem.target = self
        tabItem.representedObject = hit.url

        if !hit.isDrive {
            let pinTitle = hit.isPinned ? "Unpin from Quick Access" : "Pin to Quick Access"
            let pinItem = menu.addItem(withTitle: pinTitle, action: #selector(onCtxPin(_:)), keyEquivalent: "")
            pinItem.target = self
            pinItem.representedObject = hit.url
        }

        menu.addItem(.separator())
        let termItem = menu.addItem(withTitle: "Open in Terminal", action: #selector(onCtxTerminal(_:)), keyEquivalent: "")
        termItem.target = self
        termItem.representedObject = hit.url

        let finderItem = menu.addItem(withTitle: "Show in Finder", action: #selector(onCtxFinder(_:)), keyEquivalent: "")
        finderItem.target = self
        finderItem.representedObject = hit.url

        let infoItem = menu.addItem(withTitle: "Get Info", action: #selector(onCtxInfo(_:)), keyEquivalent: "")
        infoItem.target = self
        infoItem.representedObject = hit.url

        menu.popUp(positioning: nil, at: pt, in: self)
    }

    override func keyDown(with event: NSEvent) {
        if event.keyCode == 36 || event.keyCode == 76 {
            if let url = selectedURLs().first {
                delegate?.homeView(self, didNavigateTo: .path(url))
                return
            }
        }
        super.keyDown(with: event)
    }

    override func scrollWheel(with event: NSEvent) {
        let maxScroll = max(0, contentHeight - bounds.height)
        scrollY = min(maxScroll, max(0, scrollY - event.scrollingDeltaY * 3))
        needsDisplay = true
    }

    @objc private func onCtxOpen(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { delegate?.homeView(self, didNavigateTo: .path(u)) }
    }
    @objc private func onCtxNewTab(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { delegate?.homeView(self, didOpenInNewTab: .path(u)) }
    }
    @objc private func onCtxPin(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { delegate?.homeView(self, didTogglePin: u) }
    }
    @objc private func onCtxTerminal(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { delegate?.homeView(self, didOpenInTerminal: u) }
    }
    @objc private func onCtxFinder(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { NSWorkspace.shared.activateFileViewerSelecting([u]) }
    }
    @objc private func onCtxInfo(_ sender: NSMenuItem) {
        if let u = sender.representedObject as? URL { delegate?.homeView(self, didShowGetInfo: u) }
    }
}
