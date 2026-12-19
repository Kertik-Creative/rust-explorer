import AppKit
import MacExplorerCore

protocol NavPaneDelegate: AnyObject {
    func navPane(_ pane: NavPaneView, didNavigateTo location: Location)
    func navPane(_ pane: NavPaneView, didRightClickPath url: URL, screenPoint: NSPoint)
}

final class NavPaneView: NSView {
    static let rowH: CGFloat = 30.0

    weak var delegate: NavPaneDelegate?
    var activeLocation: Location = .home { didSet { needsDisplay = true } }
    var volumes: [VolumeInfo] = [] { didSet { rebuildTree() } }
    var pinnedFolders: [URL] = [] { didSet { rebuildTree() } }
    var lanPeers: [DiscoveredPeer] = [] { didSet { rebuildTree() } }

    private final class TreeNode {
        let id: String
        let title: String
        let symbol: String
        let location: Location?
        let depth: Int
        var expanded: Bool
        var childrenLoaded: Bool
        var children: [TreeNode]
        let volume: VolumeInfo?

        init(id: String, title: String, symbol: String, location: Location?, depth: Int, expanded: Bool = false, childrenLoaded: Bool = true, volume: VolumeInfo? = nil) {
            self.id = id
            self.title = title
            self.symbol = symbol
            self.location = location
            self.depth = depth
            self.expanded = expanded
            self.childrenLoaded = childrenLoaded
            self.children = []
            self.volume = volume
        }
    }

    private var roots: [TreeNode] = []
    private var visibleRows: [TreeNode] = []
    private var scrollY: CGFloat = 0
    private var hoverRow: Int?
    private var trackingRef: NSTrackingArea?

    override var isFlipped: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        rebuildTree()
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) not supported")
    }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingRef { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways], owner: self, userInfo: nil)
        addTrackingArea(t)
        trackingRef = t
    }

    func rebuildTree() {
        var expandedIDs = Set<String>()
        var loadedChildrenByID: [String: [TreeNode]] = [:]
        func collectState(_ node: TreeNode) {
            if node.expanded {
                expandedIDs.insert(node.id)
            }
            if node.childrenLoaded && !node.children.isEmpty {
                loadedChildrenByID[node.id] = node.children
            }
            for c in node.children {
                collectState(c)
            }
        }
        if !roots.isEmpty {
            for r in roots { collectState(r) }
        } else {
            expandedIDs.insert("sec:qa")
            expandedIDs.insert("sec:pc")
        }

        func makeExpandableNode(id: String, title: String, symbol: String, location: Location?, depth: Int, volume: VolumeInfo? = nil) -> TreeNode {
            let node = TreeNode(
                id: id,
                title: title,
                symbol: symbol,
                location: location,
                depth: depth,
                expanded: expandedIDs.contains(id),
                childrenLoaded: false,
                volume: volume
            )
            if let prevChildren = loadedChildrenByID[id] {
                node.children = prevChildren
                node.childrenLoaded = true
            }
            return node
        }

        let homeDir = URL(fileURLWithPath: NSHomeDirectory())
        let known: [(String, String, String)] = [
            ("Desktop", "menubar.dock.rectangle", "Desktop"),
            ("Downloads", "arrow.down.circle", "Downloads"),
            ("Documents", "doc.text", "Documents"),
            ("Pictures", "photo", "Pictures"),
            ("Music", "music.note", "Music"),
            ("Movies", "film", "Movies"),
        ]

        let qaNode = TreeNode(id: "sec:qa", title: "Quick access", symbol: "star.fill", location: nil, depth: 0, expanded: expandedIDs.contains("sec:qa"))
        var seenPaths = Set<String>()
        for (title, sym, sub) in known {
            let u = homeDir.appendingPathComponent(sub, isDirectory: true)
            seenPaths.insert(u.standardizedFileURL.path)
            qaNode.children.append(makeExpandableNode(id: "qa:\(sub)", title: title, symbol: sym, location: .path(u), depth: 1))
        }
        for p in pinnedFolders {
            let sp = p.standardizedFileURL.path
            if seenPaths.insert(sp).inserted {
                qaNode.children.append(makeExpandableNode(id: "pin:\(sp)", title: p.lastPathComponent, symbol: "folder.fill", location: .path(p), depth: 1))
            }
        }

        let pcNode = TreeNode(id: "sec:pc", title: "This Mac", symbol: "desktopcomputer", location: .thisPc, depth: 0, expanded: expandedIDs.contains("sec:pc"))
        for v in volumes {
            pcNode.children.append(makeExpandableNode(id: "vol:\(v.url.path)", title: v.name, symbol: "internaldrive", location: .path(v.url), depth: 1, volume: v))
        }

        var list: [TreeNode] = [
            TreeNode(id: "root:home", title: "Home", symbol: "house.fill", location: .home, depth: 0),
            qaNode,
        ]
        let icloud = homeDir.appendingPathComponent("Library/Mobile Documents/com~apple~CloudDocs", isDirectory: true)
        if FileManager.default.fileExists(atPath: icloud.path) {
            list.append(makeExpandableNode(id: "root:icloud", title: "iCloud Drive", symbol: "icloud", location: .path(icloud), depth: 0))
        }
        let netNode = TreeNode(id: "root:network", title: "Network", symbol: "network", location: .network, depth: 0, expanded: true, childrenLoaded: true)
        for peer in lanPeers {
            let peerNode = TreeNode(
                id: "peer:\(peer.peerId)",
                title: peer.hostName,
                symbol: "desktopcomputer",
                location: .network,
                depth: 1,
                expanded: !peer.shares.isEmpty,
                childrenLoaded: true
            )
            for share in peer.shares {
                let badge = share.writable ? "RW" : "RO"
                let lock = share.pinRequired ? " [PIN]" : ""
                let label = "\(share.name) (\(badge)\(lock))"
                let loc = Location.lanShare(
                    addr: peer.addr,
                    hostName: peer.hostName,
                    shareId: share.shareId,
                    shareName: share.name,
                    relPath: ""
                )
                peerNode.children.append(TreeNode(
                    id: "share:\(peer.peerId):\(share.shareId)",
                    title: label,
                    symbol: "externaldrive.connected.to.line.below",
                    location: loc,
                    depth: 2,
                    expanded: false,
                    childrenLoaded: true
                ))
            }
            netNode.children.append(peerNode)
        }

        list.append(pcNode)
        list.append(netNode)
        list.append(TreeNode(id: "root:trash", title: "Trash", symbol: "trash", location: .recycleBin, depth: 0))

        self.roots = list
        rebuildRows()
    }

    private func rebuildRows() {
        visibleRows.removeAll()
        func walk(_ node: TreeNode) {
            visibleRows.append(node)
            if node.expanded {
                for c in node.children {
                    walk(c)
                }
            }
        }
        for r in roots { walk(r) }
        needsDisplay = true
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.surfaceSecondary.setFill()
        bounds.fill()

        let para = NSMutableParagraphStyle()
        para.lineBreakMode = .byTruncatingTail

        for (i, node) in visibleRows.enumerated() {
            let y = 6 + CGFloat(i) * Self.rowH - scrollY
            if y + Self.rowH < 0 || y > bounds.height { continue }
            let rowRect = CGRect(x: 6, y: y, width: max(0, bounds.width - 12), height: Self.rowH - 2)
            let isSelected = (node.location != nil && node.location == activeLocation)

            if isSelected {
                theme.rowSelectedInactive.setFill()
                NSBezierPath(roundedRect: rowRect, xRadius: 4, yRadius: 4).fill()
                theme.accent.setFill()
                NSBezierPath(roundedRect: CGRect(x: rowRect.minX + 2, y: rowRect.minY + 5, width: 3, height: 18), xRadius: 1.5, yRadius: 1.5).fill()
            } else if hoverRow == i {
                theme.rowHover.setFill()
                NSBezierPath(roundedRect: rowRect, xRadius: 4, yRadius: 4).fill()
            }

            let indent = CGFloat(node.depth) * 14.0
            let chevX = rowRect.minX + 6 + indent
            let canExpand = !node.children.isEmpty || !node.childrenLoaded
            if canExpand {
                let chev = node.expanded ? "▾" : "▸"
                (chev as NSString).draw(in: CGRect(x: chevX, y: y + 6, width: 14, height: 18), withAttributes: [
                    .font: NSFont.systemFont(ofSize: 11),
                    .foregroundColor: theme.textSecondary
                ])
            }

            let iconX = chevX + 16
            if let img = NSImage(systemSymbolName: node.symbol, accessibilityDescription: nil) {
                img.isTemplate = true
                let tint: NSColor = (node.symbol == "folder.fill") ? theme.folderAmber : (node.depth == 0 ? theme.accent : theme.textPrimary)
                tint.set()
                img.draw(in: CGRect(x: iconX, y: y + 6, width: 15, height: 15))
            }

            let textY = node.volume != nil ? y + 3 : y + 6
            (node.title as NSString).draw(in: CGRect(x: iconX + 22, y: textY, width: max(10, rowRect.maxX - iconX - 28), height: 18), withAttributes: [
                .font: NSFont.systemFont(ofSize: 12.5, weight: isSelected ? .semibold : .regular),
                .foregroundColor: theme.textPrimary,
                .paragraphStyle: para
            ])

            if let vol = node.volume, vol.totalBytes > 0 {
                let barW = max(20, rowRect.maxX - iconX - 32)
                let barRect = CGRect(x: iconX + 22, y: y + 21, width: barW, height: 3)
                theme.driveBarTrack.setFill()
                NSBezierPath(roundedRect: barRect, xRadius: 1.5, yRadius: 1.5).fill()
                let frac = min(1.0, max(0.0, vol.usedFraction))
                let fillColor = frac >= 0.9 ? theme.driveBarCritical : theme.driveBarFill
                fillColor.setFill()
                NSBezierPath(roundedRect: CGRect(x: barRect.minX, y: barRect.minY, width: barRect.width * CGFloat(frac), height: 3), xRadius: 1.5, yRadius: 1.5).fill()
            }
        }
    }

    override func mouseMoved(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let idx = Int(floor((pt.y - 6 + scrollY) / Self.rowH))
        let nh = (idx >= 0 && idx < visibleRows.count) ? idx : nil
        if nh != hoverRow {
            hoverRow = nh
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        hoverRow = nil
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let idx = Int(floor((pt.y - 6 + scrollY) / Self.rowH))
        guard idx >= 0 && idx < visibleRows.count else { return }
        let node = visibleRows[idx]
        let chevX = 6 + CGFloat(node.depth) * 14.0 + 6
        let canExpand = !node.children.isEmpty || !node.childrenLoaded
        if (canExpand && pt.x >= chevX - 4 && pt.x <= chevX + 16) || node.location == nil {
            toggleExpand(node)
            return
        }
        if let loc = node.location {
            delegate?.navPane(self, didNavigateTo: loc)
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let idx = Int(floor((pt.y - 6 + scrollY) / Self.rowH))
        guard idx >= 0 && idx < visibleRows.count else { return }
        if case .path(let url) = visibleRows[idx].location {
            delegate?.navPane(self, didRightClickPath: url, screenPoint: NSEvent.mouseLocation)
        }
    }

    private func toggleExpand(_ node: TreeNode) {
        node.expanded.toggle()
        if node.expanded && !node.childrenLoaded, case .path(let url) = node.location {
            node.childrenLoaded = true
            DispatchQueue.global(qos: .userInitiated).async { [weak self] in
                let subdirs = (try? DirectoryScanner.listSubdirs(at: url)) ?? []
                DispatchQueue.main.async {
                    node.children = subdirs.prefix(80).map {
                        TreeNode(id: "sub:\($0.url.path)", title: $0.name, symbol: "folder.fill", location: .path($0.url), depth: node.depth + 1, expanded: false, childrenLoaded: false)
                    }
                    self?.rebuildRows()
                }
            }
        } else {
            rebuildRows()
        }
    }

    override func scrollWheel(with event: NSEvent) {
        let maxScroll = max(0, CGFloat(visibleRows.count) * Self.rowH + 12 - bounds.height)
        scrollY = min(maxScroll, max(0, scrollY - event.scrollingDeltaY * 3))
        needsDisplay = true
    }
}
