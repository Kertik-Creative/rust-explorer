import AppKit
import MacExplorerCore

protocol NavBarDelegate: AnyObject {
    func navBarDidClickBack(_ bar: NavBarView)
    func navBarDidClickForward(_ bar: NavBarView)
    func navBarDidClickUp(_ bar: NavBarView)
    func navBarDidClickRefresh(_ bar: NavBarView)
    func navBar(_ bar: NavBarView, didNavigateTo location: Location)
    func navBar(_ bar: NavBarView, didSubmitAddressText text: String)
    func navBar(_ bar: NavBarView, didUpdateSearchText text: String, commit: Bool)
    func navBar(_ bar: NavBarView, didRequestHistoryMenu isForward: Bool, anchorPoint: NSPoint)
}

final class NavBarView: NSView, NSTextFieldDelegate {
    weak var delegate: NavBarDelegate?

    var location: Location = .home { didSet { rebuildBreadcrumbs(); needsDisplay = true } }
    var canBack: Bool = false { didSet { needsDisplay = true } }
    var canForward: Bool = false { didSet { needsDisplay = true } }
    var canUp: Bool = false { didSet { needsDisplay = true } }
    var isLoading: Bool = false { didSet { needsDisplay = true } }
    var searchText: String = "" {
        didSet {
            if searchField.stringValue != searchText && window?.firstResponder !== searchField.currentEditor() {
                searchField.stringValue = searchText
            }
            needsDisplay = true
        }
    }

    private struct BreadcrumbSeg {
        let title: String
        let target: Location
        let rect: CGRect
        let chevronRect: CGRect?
    }

    private var segments: [BreadcrumbSeg] = []
    private var hoverBtn: Int?
    private var hoverSeg: Int?
    private var hoverChevron: Int?
    private var trackingRef: NSTrackingArea?

    private let addressField = NSTextField()
    private let searchField = NSTextField()
    private var editingAddress = false
    private var autocompleteWork: DispatchWorkItem?
    private var autocompleteGen: UInt64 = 0

    override var isFlipped: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        addressField.isHidden = true
        addressField.font = NSFont.systemFont(ofSize: 13.0)
        addressField.isBordered = false
        addressField.drawsBackground = false
        addressField.focusRingType = .none
        addressField.delegate = self

        searchField.placeholderString = "Search (ext:, size:>1MB, kind:)"
        searchField.font = NSFont.systemFont(ofSize: 12.5)
        searchField.isBordered = false
        searchField.drawsBackground = false
        searchField.focusRingType = .none
        searchField.delegate = self

        addSubview(addressField)
        addSubview(searchField)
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

    private var navBtnRects: [CGRect] {
        (0..<4).map { i in CGRect(x: 8 + CGFloat(i) * 34, y: 8, width: 32, height: 32) }
    }

    private var addressRect: CGRect {
        let navW: CGFloat = 148
        let rightPad: CGFloat = 12
        let gap: CGFloat = 8
        let avail = max(120, bounds.width - navW - rightPad - gap)
        let searchW = min(avail * 0.45, max(180, min(280, bounds.width * 0.24)))
        let addrW = max(80, avail - searchW)
        return CGRect(x: navW, y: 8, width: addrW, height: 32)
    }

    private var searchRect: CGRect {
        let ar = addressRect
        let rightPad: CGFloat = 12
        let gap: CGFloat = 8
        let w = max(100, bounds.width - ar.maxX - gap - rightPad)
        return CGRect(x: ar.maxX + gap, y: 8, width: w, height: 32)
    }

    private var clearSearchRect: CGRect {
        let sr = searchRect
        return CGRect(x: sr.maxX - 26, y: sr.minY + 4, width: 22, height: 24)
    }

    override func layout() {
        super.layout()
        let ar = addressRect
        addressField.frame = CGRect(x: ar.minX + 30, y: ar.minY + 6, width: max(40, ar.width - 38), height: 20)
        let sr = searchRect
        searchField.frame = CGRect(x: sr.minX + 28, y: sr.minY + 6, width: max(40, sr.width - 54), height: 20)
        rebuildBreadcrumbs()
    }

    private func rebuildBreadcrumbs() {
        segments.removeAll()
        let ar = addressRect
        var rawItems: [(String, Location)] = []
        switch location {
        case .home:
            rawItems = [("Home", .home)]
        case .thisPc:
            rawItems = [("This Mac", .thisPc)]
        case .recycleBin:
            rawItems = [("Trash", .recycleBin)]
        case .network:
            rawItems = [("Network", .network)]
        case .lanShare(let addr, let hostName, let shareId, let shareName, let relPath):
            rawItems.append(("Network", .network))
            rawItems.append((
                "\(shareName) (\(hostName))",
                .lanShare(addr: addr, hostName: hostName, shareId: shareId, shareName: shareName, relPath: "")
            ))
            var acc = ""
            for part in relPath.split(whereSeparator: { $0 == "/" || $0 == "\\" }).filter({ !$0.isEmpty }) {
                if !acc.isEmpty { acc.append("/") }
                acc.append(contentsOf: part)
                rawItems.append((
                    String(part),
                    .lanShare(addr: addr, hostName: hostName, shareId: shareId, shareName: shareName, relPath: acc)
                ))
            }
        case .path(let url):
            rawItems.append(("This Mac", .thisPc))
            rawItems.append(("Macintosh HD", .path(URL(fileURLWithPath: "/"))))
            let comps = url.standardizedFileURL.pathComponents.filter { $0 != "/" }
            var cur = URL(fileURLWithPath: "/")
            for c in comps {
                cur.appendPathComponent(c)
                rawItems.append((c, .path(cur)))
            }
        }

        var x = ar.minX + 30
        let maxR = ar.maxX - 8
        // Drop leftmost intermediate segments if overflowing
        var startIdx = 0
        let estTotal: CGFloat = rawItems.reduce(0) { acc, item in
            acc + min(180, max(36, CGFloat(item.0.count) * 7.2 + 16)) + 16
        }
        if estTotal > (maxR - x) && rawItems.count > 2 {
            var used = estTotal
            while startIdx < rawItems.count - 2 && used > (maxR - x) {
                let dropW = min(180, max(36, CGFloat(rawItems[startIdx].0.count) * 7.2 + 16)) + 16
                used -= dropW
                startIdx += 1
            }
        }

        for i in startIdx..<rawItems.count {
            let (title, target) = rawItems[i]
            let w = min(180, max(32, CGFloat(title.count) * 7.4 + 14))
            if x + w > maxR { break }
            let segRect = CGRect(x: x, y: ar.minY + 3, width: w, height: 26)
            x += w
            var chev: CGRect? = nil
            if i < rawItems.count - 1 && x + 16 <= maxR {
                chev = CGRect(x: x, y: ar.minY + 3, width: 16, height: 26)
                x += 16
            }
            segments.append(BreadcrumbSeg(title: title, target: target, rect: segRect, chevronRect: chev))
        }
    }

    func focusAddressBar() {
        editingAddress = true
        addressField.stringValue = location.editText
        addressField.isHidden = false
        window?.makeFirstResponder(addressField)
        addressField.selectText(nil)
        needsDisplay = true
    }

    func focusSearchBox() {
        window?.makeFirstResponder(searchField)
        searchField.selectText(nil)
    }

    func endAddressEdit() {
        if editingAddress {
            editingAddress = false
            addressField.isHidden = true
            needsDisplay = true
        }
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.chromeBg.setFill()
        bounds.fill()

        let glyphs = ["←", "→", "↑", "↻"]
        let enabled = [canBack, canForward, canUp, true]
        let btnPara = NSMutableParagraphStyle()
        btnPara.alignment = .center

        for (i, r) in navBtnRects.enumerated() {
            if enabled[i] && hoverBtn == i {
                theme.controlHover.setFill()
                NSBezierPath(roundedRect: r, xRadius: 5, yRadius: 5).fill()
            }
            (glyphs[i] as NSString).draw(in: CGRect(x: r.minX, y: r.minY + 6, width: r.width, height: 20), withAttributes: [
                .font: NSFont.systemFont(ofSize: 15),
                .foregroundColor: enabled[i] ? theme.textPrimary : theme.textDisabled,
                .paragraphStyle: btnPara
            ])
        }

        // Address pill
        let ar = addressRect
        theme.addressPill.setFill()
        let addrPath = NSBezierPath(roundedRect: ar, xRadius: 6, yRadius: 6)
        addrPath.fill()
        (editingAddress ? theme.accent : theme.borderHairline).setStroke()
        addrPath.lineWidth = 1.0
        addrPath.stroke()

        if let folderIcon = NSImage(systemSymbolName: "folder.fill", accessibilityDescription: nil) {
            folderIcon.isTemplate = true
            theme.accent.set()
            folderIcon.draw(in: CGRect(x: ar.minX + 8, y: ar.minY + 8, width: 15, height: 15))
        }

        if !editingAddress {
            let segPara = NSMutableParagraphStyle()
            segPara.lineBreakMode = .byTruncatingTail
            for (i, seg) in segments.enumerated() {
                if hoverSeg == i {
                    theme.controlHover.setFill()
                    NSBezierPath(roundedRect: seg.rect, xRadius: 4, yRadius: 4).fill()
                }
                (seg.title as NSString).draw(in: CGRect(x: seg.rect.minX + 6, y: seg.rect.minY + 4, width: seg.rect.width - 10, height: 18), withAttributes: [
                    .font: NSFont.systemFont(ofSize: 12.5, weight: i == segments.count - 1 ? .semibold : .regular),
                    .foregroundColor: theme.textPrimary,
                    .paragraphStyle: segPara
                ])
                if let cr = seg.chevronRect {
                    if hoverChevron == i {
                        theme.controlHover.setFill()
                        NSBezierPath(roundedRect: cr, xRadius: 4, yRadius: 4).fill()
                    }
                    ("›" as NSString).draw(in: CGRect(x: cr.minX, y: cr.minY + 3, width: cr.width, height: 20), withAttributes: [
                        .font: NSFont.systemFont(ofSize: 13),
                        .foregroundColor: theme.textSecondary,
                        .paragraphStyle: btnPara
                    ])
                }
            }
        }

        if isLoading {
            theme.accent.setFill()
            NSRect(x: ar.minX + 6, y: ar.maxY - 2, width: (ar.width - 12) * 0.45, height: 2).fill()
        }

        // Search pill
        let sr = searchRect
        theme.addressPill.setFill()
        let srPath = NSBezierPath(roundedRect: sr, xRadius: 6, yRadius: 6)
        srPath.fill()
        theme.borderHairline.setStroke()
        srPath.lineWidth = 1.0
        srPath.stroke()

        if let mag = NSImage(systemSymbolName: "magnifyingglass", accessibilityDescription: nil) {
            mag.isTemplate = true
            theme.textSecondary.set()
            mag.draw(in: CGRect(x: sr.minX + 8, y: sr.minY + 9, width: 13, height: 13))
        }
        if !searchField.stringValue.isEmpty {
            let cr = clearSearchRect
            ("✕" as NSString).draw(in: CGRect(x: cr.minX, y: cr.minY + 3, width: cr.width, height: 18), withAttributes: [
                .font: NSFont.systemFont(ofSize: 11),
                .foregroundColor: theme.textSecondary,
                .paragraphStyle: btnPara
            ])
        }
    }

    override func mouseMoved(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let nhBtn = navBtnRects.firstIndex(where: { $0.contains(pt) })
        let nhSeg = !editingAddress ? segments.firstIndex(where: { $0.rect.contains(pt) }) : nil
        let nhChev = !editingAddress ? segments.firstIndex(where: { $0.chevronRect?.contains(pt) ?? false }) : nil
        if nhBtn != hoverBtn || nhSeg != hoverSeg || nhChev != hoverChevron {
            hoverBtn = nhBtn
            hoverSeg = nhSeg
            hoverChevron = nhChev
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        hoverBtn = nil
        hoverSeg = nil
        hoverChevron = nil
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let rects = navBtnRects
        if rects[0].contains(pt) {
            if canBack { delegate?.navBarDidClickBack(self) }
            return
        }
        if rects[1].contains(pt) {
            if canForward { delegate?.navBarDidClickForward(self) }
            return
        }
        if rects[2].contains(pt) {
            if canUp { delegate?.navBarDidClickUp(self) }
            return
        }
        if rects[3].contains(pt) {
            delegate?.navBarDidClickRefresh(self)
            return
        }

        if !searchField.stringValue.isEmpty && clearSearchRect.contains(pt) {
            searchField.stringValue = ""
            delegate?.navBar(self, didUpdateSearchText: "", commit: true)
            needsDisplay = true
            return
        }

        if addressRect.contains(pt) {
            if !editingAddress {
                for seg in segments {
                    if seg.rect.contains(pt) {
                        delegate?.navBar(self, didNavigateTo: seg.target)
                        return
                    }
                    if let cr = seg.chevronRect, cr.contains(pt) {
                        showSiblingMenu(for: seg.target, anchor: NSPoint(x: cr.minX, y: cr.maxY))
                        return
                    }
                }
                focusAddressBar()
            }
            return
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let rects = navBtnRects
        if rects[0].contains(pt) {
            delegate?.navBar(self, didRequestHistoryMenu: false, anchorPoint: NSPoint(x: rects[0].minX, y: rects[0].maxY))
        } else if rects[1].contains(pt) {
            delegate?.navBar(self, didRequestHistoryMenu: true, anchorPoint: NSPoint(x: rects[1].minX, y: rects[1].maxY))
        }
    }

    private func showSiblingMenu(for target: Location, anchor: NSPoint) {
        let menu = NSMenu()
        switch target {
        case .thisPc:
            for vol in DirectoryScanner.enumerateVolumes() {
                let item = menu.addItem(withTitle: vol.name, action: #selector(onSiblingPick(_:)), keyEquivalent: "")
                item.target = self
                item.representedObject = Location.path(vol.url)
            }
        case .path(let url):
            if let dirs = try? DirectoryScanner.listSubdirs(at: url) {
                for d in dirs.prefix(40) {
                    let item = menu.addItem(withTitle: d.name, action: #selector(onSiblingPick(_:)), keyEquivalent: "")
                    item.target = self
                    item.representedObject = Location.path(d.url)
                }
            }
        default:
            break
        }
        if !menu.items.isEmpty {
            menu.popUp(positioning: nil, at: anchor, in: self)
        }
    }

    @objc private func onSiblingPick(_ sender: NSMenuItem) {
        if let loc = sender.representedObject as? Location {
            delegate?.navBar(self, didNavigateTo: loc)
        }
    }

    // MARK: - NSTextFieldDelegate

    func controlTextDidChange(_ obj: Notification) {
        guard let field = obj.object as? NSTextField else { return }
        if field === searchField {
            delegate?.navBar(self, didUpdateSearchText: searchField.stringValue, commit: false)
            needsDisplay = true
        }
    }

    func controlTextDidEndEditing(_ obj: Notification) {
        guard let field = obj.object as? NSTextField else { return }
        if field === addressField {
            endAddressEdit()
        }
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        if control === addressField {
            if commandSelector == #selector(NSResponder.insertNewline(_:)) {
                let txt = addressField.stringValue
                endAddressEdit()
                delegate?.navBar(self, didSubmitAddressText: txt)
                return true
            }
            if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
                endAddressEdit()
                return true
            }
            if commandSelector == #selector(NSResponder.insertTab(_:)) {
                triggerPathAutocomplete()
                return true
            }
        } else if control === searchField {
            if commandSelector == #selector(NSResponder.insertNewline(_:)) {
                delegate?.navBar(self, didUpdateSearchText: searchField.stringValue, commit: true)
                return true
            }
            if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
                searchField.stringValue = ""
                delegate?.navBar(self, didUpdateSearchText: "", commit: true)
                window?.makeFirstResponder(nil)
                return true
            }
        }
        return false
    }

    private func triggerPathAutocomplete() {
        let raw = addressField.stringValue.trimmingCharacters(in: .whitespaces)
        guard !raw.isEmpty else { return }
        autocompleteWork?.cancel()
        autocompleteGen += 1
        let gen = autocompleteGen
        let work = DispatchWorkItem { [weak self] in
            let expanded = (raw as NSString).expandingTildeInPath
            let url = URL(fileURLWithPath: expanded)
            let parent: URL
            let prefix: String
            var isDir: ObjCBool = false
            if raw.hasSuffix("/"), FileManager.default.fileExists(atPath: url.path, isDirectory: &isDir), isDir.boolValue {
                parent = url
                prefix = ""
            } else {
                parent = url.deletingLastPathComponent()
                prefix = url.lastPathComponent.lowercased()
            }
            guard let dirs = try? DirectoryScanner.listSubdirs(at: parent) else { return }
            guard let match = dirs.first(where: { prefix.isEmpty || $0.name.lowercased().hasPrefix(prefix) }) else { return }
            DispatchQueue.main.async {
                guard let self = self, self.editingAddress, self.autocompleteGen == gen else { return }
                self.addressField.stringValue = match.url.path + "/"
                if let ed = self.addressField.currentEditor() {
                    ed.selectedRange = NSRange(location: (self.addressField.stringValue as NSString).length, length: 0)
                }
            }
        }
        autocompleteWork = work
        DispatchQueue.global(qos: .userInitiated).async(execute: work)
    }
}
