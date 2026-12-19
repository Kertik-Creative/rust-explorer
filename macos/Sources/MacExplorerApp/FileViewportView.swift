import AppKit
import MacExplorerCore

protocol FileViewportDelegate: AnyObject {
    func fileViewportDidUpdateSelection(_ view: FileViewportView)
    func fileViewport(_ view: FileViewportView, didActivateEntry entry: FileEntry)
    func fileViewport(_ view: FileViewportView, didClickSortColumn col: SortColumn)
    func fileViewport(_ view: FileViewportView, didChangeViewMode mode: ViewMode)
    func fileViewport(_ view: FileViewportView, didRequestRename entry: FileEntry, to newName: String)
    func fileViewport(_ view: FileViewportView, didTrigger action: ExplorerCommandAction)
    func fileViewport(_ view: FileViewportView, didTogglePin url: URL)
    func fileViewport(_ view: FileViewportView, didQuickLook entries: [FileEntry])
    func fileViewport(_ view: FileViewportView, didShowGetInfo url: URL)
    func fileViewport(_ view: FileViewportView, didReceiveDrop urls: [URL], to destDir: URL, isCopy: Bool)
    func fileViewportCanPaste(_ view: FileViewportView) -> Bool
    func fileViewportIsPinned(_ view: FileViewportView, url: URL) -> Bool
}

final class FileViewportView: NSView, NSTextFieldDelegate, NSDraggingSource {
    weak var delegate: FileViewportDelegate?

    var location: Location = .home {
        didSet {
            if oldValue != location {
                cancelInlineRename()
                hoverPos = nil
                dropTargetPos = nil
                dropTargetViewport = false
                needsDisplay = true
            }
        }
    }
    var snapshot: DirSnapshot = DirSnapshot() { didSet { needsDisplay = true } }
    var viewIndices: [Int] = [] {
        didSet {
            clampScroll()
            needsDisplay = true
        }
    }
    var selectedIndices: Set<Int> = [] { didSet { needsDisplay = true } }
    var focusedIndex: Int? = nil { didSet { needsDisplay = true } }
    var anchorIndex: Int? = nil
    var viewMode: ViewMode = .details {
        didSet {
            if oldValue != viewMode {
                cancelInlineRename()
                scrollX = 0
                clampScroll()
                needsDisplay = true
            }
        }
    }
    var sortCol: SortColumn = .name { didSet { needsDisplay = true } }
    var sortOrder: SortOrder = .ascending { didSet { needsDisplay = true } }
    var showExtensions: Bool = true { didSet { needsDisplay = true } }
    var searchActive: Bool = false { didSet { needsDisplay = true } }

    private(set) var scrollX: CGFloat = 0
    private(set) var scrollY: CGFloat = 0

    // Details columns
    private let headerH: CGFloat = 30.0
    private let detailsRowH: CGFloat = 26.0
    private var colWidths: [SortColumn: CGFloat] = [
        .name: 340,
        .dateModified: 170,
        .itemType: 130,
        .size: 100,
        .originalLocation: 220,
        .dateDeleted: 170,
    ]
    private var resizingCol: SortColumn?
    private var resizeStartX: CGFloat = 0
    private var resizeStartW: CGFloat = 0
    private var hoverHeaderCol: SortColumn?

    // Interaction state
    private var hoverPos: Int?
    private var trackingRef: NSTrackingArea?
    private var mouseDownViewPt: NSPoint = .zero
    private var dragCandidatePos: Int?
    private var didStartDragSession: Bool = false
    private var marqueeStartDocPt: NSPoint?
    private var marqueeCurrentDocPt: NSPoint?
    private var marqueeBaseSelection: Set<Int> = []

    // Drag & Drop destination highlight
    private var dropTargetPos: Int?
    private var dropTargetViewport: Bool = false

    // Typeahead
    private var typeaheadBuffer: String = ""
    private var typeaheadLastTime: TimeInterval = 0

    // Inline rename
    private let renameField = NSTextField()
    private var renamingPos: Int?

    private static let dateFormatter: DateFormatter = {
        let df = DateFormatter()
        df.dateStyle = .short
        df.timeStyle = .short
        return df
    }()

    override var isFlipped: Bool { true }
    override var acceptsFirstResponder: Bool { true }

    override init(frame frameRect: NSRect) {
        super.init(frame: frameRect)
        renameField.isHidden = true
        renameField.font = NSFont.systemFont(ofSize: 12.5)
        renameField.isBordered = true
        renameField.isBezeled = true
        renameField.focusRingType = .default
        renameField.delegate = self
        addSubview(renameField)

        registerForDraggedTypes([.fileURL])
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
        clampScroll()
    }

    func setScrollY(_ y: CGFloat) {
        scrollY = y
        clampScroll()
        needsDisplay = true
    }

    func scrollToEntry(atPos pos: Int) {
        guard pos >= 0 && pos < viewIndices.count else { return }
        let r = docRect(forPos: pos)
        let topOffset: CGFloat = (viewMode == .details) ? headerH : 0
        let visH = max(1, bounds.height - topOffset)
        let visW = max(1, bounds.width)
        if r.minY < scrollY {
            scrollY = r.minY
        } else if r.maxY > scrollY + visH {
            scrollY = r.maxY - visH
        }
        if r.minX < scrollX {
            scrollX = r.minX
        } else if r.maxX > scrollX + visW {
            scrollX = r.maxX - visW
        }
        clampScroll()
        repositionRenameFieldIfActive()
        needsDisplay = true
    }

    func beginInlineRenameForSelection() {
        guard location != .recycleBin, location != .network else { return }
        guard selectedIndices.count == 1, let pos = selectedIndices.first else { return }
        beginInlineRename(atPos: pos)
    }

    func beginInlineRename(atPos pos: Int) {
        guard location != .recycleBin, location != .network, pos >= 0, pos < viewIndices.count else { return }
        let entry = snapshot.entries[viewIndices[pos]]
        renamingPos = pos
        scrollToEntry(atPos: pos)

        let labelViewRect = renameFieldRect(forPos: pos)
        renameField.frame = labelViewRect
        renameField.stringValue = entry.name
        renameField.isHidden = false
        window?.makeFirstResponder(renameField)

        let (stem, _) = DirSnapshot.splitStemExt(entry.name, isDir: entry.isDir)
        let stemLen = (stem as NSString).length
        DispatchQueue.main.async { [weak self] in
            guard let self = self, self.renamingPos == pos else { return }
            if let editor = self.renameField.currentEditor() {
                editor.selectedRange = NSRange(location: 0, length: stemLen)
            }
        }
        needsDisplay = true
    }

    func cancelInlineRename() {
        guard renamingPos != nil else { return }
        renamingPos = nil
        renameField.isHidden = true
        if window?.firstResponder === renameField || window?.firstResponder === renameField.currentEditor() {
            window?.makeFirstResponder(self)
        }
        needsDisplay = true
    }

    // MARK: - Geometry & Virtualization

    private struct ColumnDef {
        let col: SortColumn
        let title: String
        let width: CGFloat
        let rightAlign: Bool
    }

    private func activeColumns() -> [ColumnDef] {
        if location == .recycleBin {
            return [
                ColumnDef(col: .name, title: "Name", width: colWidths[.name] ?? 240, rightAlign: false),
                ColumnDef(col: .originalLocation, title: "Original location", width: colWidths[.originalLocation] ?? 220, rightAlign: false),
                ColumnDef(col: .dateDeleted, title: "Date deleted", width: colWidths[.dateDeleted] ?? 170, rightAlign: false),
                ColumnDef(col: .size, title: "Size", width: colWidths[.size] ?? 100, rightAlign: true),
            ]
        }
        return [
            ColumnDef(col: .name, title: "Name", width: colWidths[.name] ?? 340, rightAlign: false),
            ColumnDef(col: .dateModified, title: "Date modified", width: colWidths[.dateModified] ?? 170, rightAlign: false),
            ColumnDef(col: .itemType, title: "Type", width: colWidths[.itemType] ?? 130, rightAlign: false),
            ColumnDef(col: .size, title: "Size", width: colWidths[.size] ?? 100, rightAlign: true),
        ]
    }

    private func gridMetrics() -> (cellW: CGFloat, cellH: CGFloat, gapX: CGFloat, gapY: CGFloat, padX: CGFloat, padY: CGFloat, iconSize: CGFloat) {
        switch viewMode {
        case .extraLargeIcons: return (196, 204, 14, 14, 14, 14, 128)
        case .largeIcons:      return (136, 138, 12, 12, 14, 14, 80)
        case .mediumIcons:     return (104, 104, 10, 10, 12, 12, 48)
        case .smallIcons:      return (168, 26, 8, 4, 10, 10, 16)
        case .tiles:           return (248, 56, 10, 8, 12, 12, 40)
        case .list:            return (240, 24, 8, 2, 8, 8, 16)
        case .details:         return (max(bounds.width - 16, 400), detailsRowH, 0, 0, 8, 0, 16)
        }
    }

    private func gridColumnsCount() -> Int {
        let m = gridMetrics()
        let avail = max(m.cellW, bounds.width - m.padX * 2)
        return max(1, Int(floor((avail + m.gapX) / (m.cellW + m.gapX))))
    }

    private func listRowsPerColumn() -> Int {
        let m = gridMetrics()
        let avail = max(m.cellH, bounds.height - m.padY * 2)
        return max(1, Int(floor((avail + m.gapY) / (m.cellH + m.gapY))))
    }

    private func contentSize() -> CGSize {
        let count = viewIndices.count
        switch viewMode {
        case .details:
            let cols = activeColumns()
            let totalColW = cols.reduce(CGFloat(0)) { $0 + $1.width } + 16
            return CGSize(width: max(bounds.width, totalColW), height: CGFloat(count) * detailsRowH + 8)
        case .list:
            let m = gridMetrics()
            let rowsPerCol = listRowsPerColumn()
            let numCols = count == 0 ? 0 : (count + rowsPerCol - 1) / rowsPerCol
            let w = m.padX * 2 + CGFloat(numCols) * (m.cellW + m.gapX)
            return CGSize(width: max(bounds.width, w), height: bounds.height)
        default:
            let m = gridMetrics()
            let cols = gridColumnsCount()
            let rows = count == 0 ? 0 : (count + cols - 1) / cols
            let h = m.padY * 2 + CGFloat(rows) * (m.cellH + m.gapY)
            return CGSize(width: bounds.width, height: max(bounds.height, h))
        }
    }

    private func clampScroll() {
        let cs = contentSize()
        let topOffset: CGFloat = (viewMode == .details) ? headerH : 0
        let maxY = max(0, cs.height - max(0, bounds.height - topOffset))
        let maxX = max(0, cs.width - bounds.width)
        scrollY = min(maxY, max(0, scrollY))
        scrollX = min(maxX, max(0, scrollX))
    }

    private func docRect(forPos pos: Int) -> CGRect {
        let m = gridMetrics()
        switch viewMode {
        case .details:
            let cols = activeColumns()
            let rowW = max(bounds.width - 16, cols.reduce(CGFloat(0)) { $0 + $1.width })
            return CGRect(x: 8, y: CGFloat(pos) * detailsRowH, width: rowW, height: detailsRowH)
        case .list:
            let rowsPerCol = listRowsPerColumn()
            let col = pos / rowsPerCol
            let row = pos % rowsPerCol
            let x = m.padX + CGFloat(col) * (m.cellW + m.gapX)
            let y = m.padY + CGFloat(row) * (m.cellH + m.gapY)
            return CGRect(x: x, y: y, width: m.cellW, height: m.cellH)
        default:
            let cols = gridColumnsCount()
            let row = pos / cols
            let col = pos % cols
            let x = m.padX + CGFloat(col) * (m.cellW + m.gapX)
            let y = m.padY + CGFloat(row) * (m.cellH + m.gapY)
            return CGRect(x: x, y: y, width: m.cellW, height: m.cellH)
        }
    }

    private func docToView(_ rect: CGRect) -> CGRect {
        let topOffset: CGFloat = (viewMode == .details) ? headerH : 0
        return rect.offsetBy(dx: -scrollX, dy: topOffset - scrollY)
    }

    private func viewToDoc(_ pt: NSPoint) -> NSPoint {
        let topOffset: CGFloat = (viewMode == .details) ? headerH : 0
        return NSPoint(x: pt.x + scrollX, y: pt.y - topOffset + scrollY)
    }

    private func visiblePosRange() -> Range<Int> {
        let count = viewIndices.count
        guard count > 0 else { return 0..<0 }
        let m = gridMetrics()
        switch viewMode {
        case .details:
            let visH = max(0, bounds.height - headerH)
            let r0 = max(0, Int(floor(scrollY / detailsRowH)))
            let r1 = min(count - 1, Int(floor((scrollY + visH) / detailsRowH)))
            return r0 <= r1 ? r0..<(r1 + 1) : 0..<0
        case .list:
            let rowsPerCol = listRowsPerColumn()
            let stepX = m.cellW + m.gapX
            let c0 = max(0, Int(floor((scrollX - m.padX) / stepX)))
            let c1 = max(c0, Int(floor((scrollX + bounds.width - m.padX) / stepX)))
            let start = min(count, c0 * rowsPerCol)
            let end = min(count, (c1 + 1) * rowsPerCol)
            return start..<end
        default:
            let cols = gridColumnsCount()
            let stepY = m.cellH + m.gapY
            let r0 = max(0, Int(floor((scrollY - m.padY) / stepY)))
            let r1 = max(r0, Int(floor((scrollY + bounds.height - m.padY) / stepY)))
            let start = min(count, r0 * cols)
            let end = min(count, (r1 + 1) * cols)
            return start..<end
        }
    }

    private func hitTestPos(atViewPoint pt: NSPoint) -> Int? {
        if viewMode == .details && pt.y < headerH { return nil }
        let docPt = viewToDoc(pt)
        if docPt.x < 0 || docPt.y < 0 { return nil }
        let count = viewIndices.count
        guard count > 0 else { return nil }
        let m = gridMetrics()

        switch viewMode {
        case .details:
            let pos = Int(floor(docPt.y / detailsRowH))
            guard pos >= 0 && pos < count else { return nil }
            return docRect(forPos: pos).contains(docPt) ? pos : nil
        case .list:
            let rowsPerCol = listRowsPerColumn()
            let col = Int(floor((docPt.x - m.padX) / (m.cellW + m.gapX)))
            let row = Int(floor((docPt.y - m.padY) / (m.cellH + m.gapY)))
            guard col >= 0 && row >= 0 && row < rowsPerCol else { return nil }
            let pos = col * rowsPerCol + row
            guard pos >= 0 && pos < count else { return nil }
            return docRect(forPos: pos).contains(docPt) ? pos : nil
        default:
            let cols = gridColumnsCount()
            let col = Int(floor((docPt.x - m.padX) / (m.cellW + m.gapX)))
            let row = Int(floor((docPt.y - m.padY) / (m.cellH + m.gapY)))
            guard col >= 0 && col < cols && row >= 0 else { return nil }
            let pos = row * cols + col
            guard pos >= 0 && pos < count else { return nil }
            return docRect(forPos: pos).contains(docPt) ? pos : nil
        }
    }

    private func positionsIntersecting(docRect marquee: CGRect) -> Set<Int> {
        var result = Set<Int>()
        let count = viewIndices.count
        guard count > 0 else { return result }
        let m = gridMetrics()

        switch viewMode {
        case .details:
            let r0 = max(0, Int(floor(marquee.minY / detailsRowH)))
            let r1 = min(count - 1, Int(floor(marquee.maxY / detailsRowH)))
            if r0 <= r1 {
                for p in r0...r1 where docRect(forPos: p).intersects(marquee) {
                    result.insert(p)
                }
            }
        case .list:
            let rowsPerCol = listRowsPerColumn()
            let stepX = m.cellW + m.gapX
            let stepY = m.cellH + m.gapY
            let c0 = max(0, Int(floor((marquee.minX - m.padX) / stepX)))
            let c1 = max(c0, Int(floor((marquee.maxX - m.padX) / stepX)))
            let r0 = max(0, Int(floor((marquee.minY - m.padY) / stepY)))
            let r1 = min(rowsPerCol - 1, Int(floor((marquee.maxY - m.padY) / stepY)))
            if r0 <= r1 {
                for c in c0...c1 {
                    for r in r0...r1 {
                        let p = c * rowsPerCol + r
                        if p < count && docRect(forPos: p).intersects(marquee) {
                            result.insert(p)
                        }
                    }
                }
            }
        default:
            let cols = gridColumnsCount()
            let stepX = m.cellW + m.gapX
            let stepY = m.cellH + m.gapY
            let c0 = max(0, Int(floor((marquee.minX - m.padX) / stepX)))
            let c1 = min(cols - 1, Int(floor((marquee.maxX - m.padX) / stepX)))
            let r0 = max(0, Int(floor((marquee.minY - m.padY) / stepY)))
            let r1 = max(r0, Int(floor((marquee.maxY - m.padY) / stepY)))
            if c0 <= c1 {
                for r in r0...r1 {
                    for c in c0...c1 {
                        let p = r * cols + c
                        if p < count && docRect(forPos: p).intersects(marquee) {
                            result.insert(p)
                        }
                    }
                }
            }
        }
        return result
    }

    private func renameFieldRect(forPos pos: Int) -> CGRect {
        let vr = docToView(docRect(forPos: pos))
        switch viewMode {
        case .details:
            let nameW = activeColumns().first?.width ?? 340
            return CGRect(x: vr.minX + 28, y: vr.minY + 2, width: max(80, nameW - 34), height: 22)
        case .list, .smallIcons:
            return CGRect(x: vr.minX + 24, y: vr.minY + 1, width: max(80, vr.width - 28), height: 22)
        case .tiles:
            return CGRect(x: vr.minX + 54, y: vr.minY + 8, width: max(80, vr.width - 62), height: 22)
        case .mediumIcons, .largeIcons, .extraLargeIcons:
            let iconSize = gridMetrics().iconSize
            return CGRect(x: vr.minX + 4, y: vr.minY + iconSize + 10, width: max(80, vr.width - 8), height: 22)
        }
    }

    private func repositionRenameFieldIfActive() {
        guard let pos = renamingPos else { return }
        renameField.frame = renameFieldRect(forPos: pos)
    }

    private func displayName(for entry: FileEntry) -> String {
        if showExtensions || entry.isDir {
            return entry.name
        }
        let (stem, _) = DirSnapshot.splitStemExt(entry.name, isDir: false)
        return stem.isEmpty ? entry.name : stem
    }

    private func itemTypeLabel(for entry: FileEntry) -> String {
        if entry.isDir { return "Folder" }
        if entry.ext.isEmpty { return "File" }
        return "\(entry.ext.uppercased()) File"
    }

    // MARK: - Drawing

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.surfaceBase.setFill()
        bounds.fill()

        let isFocused = (window?.firstResponder === self) || (window?.isKeyWindow == true && renamingPos != nil)

        if viewIndices.isEmpty {
            let msg = searchActive ? "No items match your search." : "This folder is empty."
            let para = NSMutableParagraphStyle()
            para.alignment = .center
            (msg as NSString).draw(
                in: CGRect(x: 20, y: max(48, bounds.height * 0.35), width: max(40, bounds.width - 40), height: 24),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 13),
                    .foregroundColor: theme.textSecondary,
                    .paragraphStyle: para
                ]
            )
            if viewMode == .details {
                drawDetailsHeader(theme: theme)
            }
            drawDropBorderIfNeeded(theme: theme)
            return
        }

        let range = visiblePosRange()
        let m = gridMetrics()

        for pos in range {
            let entry = snapshot.entries[viewIndices[pos]]
            let vr = docToView(docRect(forPos: pos))
            if viewMode == .details && vr.maxY < headerH { continue }
            if vr.maxY < 0 || vr.minY > bounds.height || vr.maxX < 0 || vr.minX > bounds.width { continue }

            let isSelected = selectedIndices.contains(pos)
            let isHover = (hoverPos == pos)
            let isDrop = (dropTargetPos == pos)

            let bgRect = vr.insetBy(dx: viewMode == .details ? 0 : 1, dy: 1)
            let cornerR: CGFloat = (viewMode == .details) ? 4 : 6
            let bgPath = NSBezierPath(roundedRect: bgRect, xRadius: cornerR, yRadius: cornerR)

            if isDrop {
                theme.rowSelected.setFill()
                bgPath.fill()
                theme.accent.setStroke()
                bgPath.lineWidth = 1.5
                bgPath.stroke()
            } else if isSelected {
                (isFocused ? theme.rowSelected : theme.rowSelectedInactive).setFill()
                bgPath.fill()
                if focusedIndex == pos && isFocused {
                    theme.accent.withAlphaComponent(0.65).setStroke()
                    bgPath.lineWidth = 1.0
                    bgPath.stroke()
                }
            } else if isHover {
                theme.rowHover.setFill()
                bgPath.fill()
            }

            let alpha: CGFloat = entry.isHidden ? 0.55 : 1.0
            let nameStr = displayName(for: entry)

            switch viewMode {
            case .details:
                drawDetailsRow(entry: entry, nameStr: nameStr, rect: vr, alpha: alpha, theme: theme, isRenaming: renamingPos == pos)
            case .list, .smallIcons:
                let img = IconThumbCache.shared.icon(for: entry.fullURL, isDir: entry.isDir, size: 16)
                img.draw(in: CGRect(x: vr.minX + 6, y: vr.minY + (vr.height - 16) * 0.5, width: 16, height: 16), from: .zero, operation: .sourceOver, fraction: alpha, respectFlipped: true, hints: nil)
                if renamingPos != pos {
                    let para = NSMutableParagraphStyle()
                    para.lineBreakMode = .byTruncatingMiddle
                    (nameStr as NSString).draw(
                        in: CGRect(x: vr.minX + 26, y: vr.minY + (vr.height - 16) * 0.5, width: max(10, vr.width - 32), height: 17),
                        withAttributes: [
                            .font: NSFont.systemFont(ofSize: 12.5),
                            .foregroundColor: theme.textPrimary.withAlphaComponent(alpha),
                            .paragraphStyle: para
                        ]
                    )
                }
            case .tiles:
                let img = IconThumbCache.shared.thumbnail(for: entry.fullURL, isDir: entry.isDir, size: m.iconSize) { [weak self] in
                    self?.needsDisplay = true
                }
                drawAspectFit(image: img, in: CGRect(x: vr.minX + 8, y: vr.minY + 8, width: 40, height: 40), alpha: alpha)
                if renamingPos != pos {
                    let para = NSMutableParagraphStyle()
                    para.lineBreakMode = .byTruncatingTail
                    (nameStr as NSString).draw(
                        in: CGRect(x: vr.minX + 56, y: vr.minY + 10, width: max(10, vr.width - 64), height: 17),
                        withAttributes: [
                            .font: NSFont.systemFont(ofSize: 12.5, weight: .medium),
                            .foregroundColor: theme.textPrimary.withAlphaComponent(alpha),
                            .paragraphStyle: para
                        ]
                    )
                    let sub = entry.isDir ? "Folder" : "\(itemTypeLabel(for: entry))  •  \(DirSnapshot.formatByteSize(entry.size))"
                    (sub as NSString).draw(
                        in: CGRect(x: vr.minX + 56, y: vr.minY + 29, width: max(10, vr.width - 64), height: 15),
                        withAttributes: [
                            .font: NSFont.systemFont(ofSize: 11),
                            .foregroundColor: theme.textSecondary.withAlphaComponent(alpha),
                            .paragraphStyle: para
                        ]
                    )
                }
            case .mediumIcons, .largeIcons, .extraLargeIcons:
                let iconSz = m.iconSize
                let img = IconThumbCache.shared.thumbnail(for: entry.fullURL, isDir: entry.isDir, size: iconSz) { [weak self] in
                    self?.needsDisplay = true
                }
                let iconRect = CGRect(x: vr.minX + (vr.width - iconSz) * 0.5, y: vr.minY + 6, width: iconSz, height: iconSz)
                drawAspectFit(image: img, in: iconRect, alpha: alpha)

                if renamingPos != pos {
                    let para = NSMutableParagraphStyle()
                    para.alignment = .center
                    para.lineBreakMode = .byTruncatingMiddle
                    let labelY = vr.minY + iconSz + 10
                    let labelH = max(16, vr.maxY - labelY - 4)
                    (nameStr as NSString).draw(
                        in: CGRect(x: vr.minX + 4, y: labelY, width: max(10, vr.width - 8), height: labelH),
                        withAttributes: [
                            .font: NSFont.systemFont(ofSize: 12),
                            .foregroundColor: theme.textPrimary.withAlphaComponent(alpha),
                            .paragraphStyle: para
                        ]
                    )
                }
            }
        }

        if viewMode == .details {
            drawDetailsHeader(theme: theme)
        }

        if let mStart = marqueeStartDocPt, let mCur = marqueeCurrentDocPt {
            let docM = CGRect(
                x: min(mStart.x, mCur.x),
                y: min(mStart.y, mCur.y),
                width: abs(mCur.x - mStart.x),
                height: abs(mCur.y - mStart.y)
            )
            let viewM = docToView(docM)
            theme.accent.withAlphaComponent(0.16).setFill()
            NSBezierPath(rect: viewM).fill()
            theme.accent.withAlphaComponent(0.85).setStroke()
            let strokePath = NSBezierPath(rect: viewM)
            strokePath.lineWidth = 1.0
            strokePath.stroke()
        }

        drawDropBorderIfNeeded(theme: theme)
    }

    private func drawDetailsHeader(theme: ExplorerTheme) {
        let headerRect = CGRect(x: 0, y: 0, width: bounds.width, height: headerH)
        theme.chromeBg.setFill()
        headerRect.fill()

        theme.borderHairline.setFill()
        NSRect(x: 0, y: headerH - 1, width: bounds.width, height: 1).fill()

        let cols = activeColumns()
        var x: CGFloat = 8 - scrollX
        for colDef in cols {
            let colRect = CGRect(x: x, y: 0, width: colDef.width, height: headerH - 1)
            if hoverHeaderCol == colDef.col {
                theme.controlHover.setFill()
                colRect.fill()
            }

            let arrow = (sortCol == colDef.col) ? (sortOrder == .ascending ? " ▲" : " ▼") : ""
            let title = colDef.title + arrow
            let para = NSMutableParagraphStyle()
            para.lineBreakMode = .byTruncatingTail
            para.alignment = colDef.rightAlign ? .right : .left
            (title as NSString).draw(
                in: CGRect(x: colRect.minX + 8, y: 7, width: max(8, colRect.width - 16), height: 16),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 11.5, weight: sortCol == colDef.col ? .semibold : .medium),
                    .foregroundColor: sortCol == colDef.col ? theme.textPrimary : theme.textSecondary,
                    .paragraphStyle: para
                ]
            )

            theme.borderHairline.setFill()
            NSRect(x: colRect.maxX - 1, y: 5, width: 1, height: headerH - 10).fill()
            x += colDef.width
        }
    }

    private func drawDetailsRow(entry: FileEntry, nameStr: String, rect: CGRect, alpha: CGFloat, theme: ExplorerTheme, isRenaming: Bool) {
        let cols = activeColumns()
        var x = rect.minX
        for (idx, colDef) in cols.enumerated() {
            let cellRect = CGRect(x: x, y: rect.minY, width: colDef.width, height: rect.height)
            let para = NSMutableParagraphStyle()
            para.lineBreakMode = .byTruncatingTail
            para.alignment = colDef.rightAlign ? .right : .left

            if idx == 0 {
                let img = IconThumbCache.shared.icon(for: entry.fullURL, isDir: entry.isDir, size: 16)
                img.draw(in: CGRect(x: cellRect.minX + 6, y: cellRect.minY + 5, width: 16, height: 16), from: .zero, operation: .sourceOver, fraction: alpha, respectFlipped: true, hints: nil)
                if !isRenaming {
                    (nameStr as NSString).draw(
                        in: CGRect(x: cellRect.minX + 28, y: cellRect.minY + 5, width: max(8, cellRect.width - 34), height: 16),
                        withAttributes: [
                            .font: NSFont.systemFont(ofSize: 12.5),
                            .foregroundColor: theme.textPrimary.withAlphaComponent(alpha),
                            .paragraphStyle: para
                        ]
                    )
                }
            } else {
                let text: String
                switch colDef.col {
                case .dateModified, .dateDeleted:
                    text = entry.modifiedAt > 0 ? Self.dateFormatter.string(from: Date(timeIntervalSince1970: entry.modifiedAt)) : ""
                case .itemType:
                    text = itemTypeLabel(for: entry)
                case .size:
                    text = entry.isDir ? "" : DirSnapshot.formatKbSize(entry.size)
                case .originalLocation:
                    text = entry.relPath
                case .name:
                    text = nameStr
                }
                (text as NSString).draw(
                    in: CGRect(x: cellRect.minX + 8, y: cellRect.minY + 5, width: max(8, cellRect.width - 16), height: 16),
                    withAttributes: [
                        .font: NSFont.systemFont(ofSize: 12),
                        .foregroundColor: theme.textSecondary.withAlphaComponent(alpha),
                        .paragraphStyle: para
                    ]
                )
            }
            x += colDef.width
        }
    }

    private func drawAspectFit(image: NSImage, in rect: CGRect, alpha: CGFloat) {
        let src = image.size
        guard src.width > 0, src.height > 0 else {
            image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: alpha, respectFlipped: true, hints: nil)
            return
        }
        let scale = min(rect.width / src.width, rect.height / src.height)
        let dw = src.width * scale
        let dh = src.height * scale
        let dst = CGRect(
            x: rect.minX + (rect.width - dw) * 0.5,
            y: rect.minY + (rect.height - dh) * 0.5,
            width: dw,
            height: dh
        )
        image.draw(in: dst, from: .zero, operation: .sourceOver, fraction: alpha, respectFlipped: true, hints: nil)
    }

    private func drawDropBorderIfNeeded(theme: ExplorerTheme) {
        guard dropTargetViewport else { return }
        theme.accent.setStroke()
        let path = NSBezierPath(rect: bounds.insetBy(dx: 1.5, dy: 1.5))
        path.lineWidth = 3.0
        path.stroke()
    }

    // MARK: - Column Header Hit Testing

    private func hitTestHeaderResize(at pt: NSPoint) -> SortColumn? {
        guard viewMode == .details && pt.y >= 0 && pt.y < headerH else { return nil }
        var x: CGFloat = 8 - scrollX
        for colDef in activeColumns() {
            x += colDef.width
            if abs(pt.x - x) <= 5 {
                return colDef.col
            }
        }
        return nil
    }

    private func hitTestHeaderColumn(at pt: NSPoint) -> SortColumn? {
        guard viewMode == .details && pt.y >= 0 && pt.y < headerH else { return nil }
        var x: CGFloat = 8 - scrollX
        for colDef in activeColumns() {
            if pt.x >= x && pt.x < x + colDef.width - 4 {
                return colDef.col
            }
            x += colDef.width
        }
        return nil
    }

    // MARK: - Mouse Events

    override func mouseMoved(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        if viewMode == .details && pt.y < headerH {
            if hitTestHeaderResize(at: pt) != nil {
                NSCursor.resizeLeftRight.set()
            } else {
                NSCursor.arrow.set()
            }
            let nhHeader = hitTestHeaderColumn(at: pt)
            if nhHeader != hoverHeaderCol || hoverPos != nil {
                hoverHeaderCol = nhHeader
                hoverPos = nil
                needsDisplay = true
            }
            return
        }

        NSCursor.arrow.set()
        let nhPos = hitTestPos(atViewPoint: pt)
        if nhPos != hoverPos || hoverHeaderCol != nil {
            hoverHeaderCol = nil
            hoverPos = nhPos
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        NSCursor.arrow.set()
        if hoverPos != nil || hoverHeaderCol != nil {
            hoverPos = nil
            hoverHeaderCol = nil
            needsDisplay = true
        }
    }

    override func mouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let pt = convert(event.locationInWindow, from: nil)
        mouseDownViewPt = pt
        didStartDragSession = false
        dragCandidatePos = nil
        marqueeStartDocPt = nil
        marqueeCurrentDocPt = nil

        if renamingPos != nil {
            commitInlineRename()
        }

        if viewMode == .details && pt.y < headerH {
            if let rCol = hitTestHeaderResize(at: pt) {
                resizingCol = rCol
                resizeStartX = pt.x
                resizeStartW = colWidths[rCol] ?? 140
                return
            }
            if let cCol = hitTestHeaderColumn(at: pt) {
                delegate?.fileViewport(self, didClickSortColumn: cCol)
                return
            }
            return
        }

        let mods = event.modifierFlags
        let isCmd = mods.contains(.command)
        let isShift = mods.contains(.shift)

        if let pos = hitTestPos(atViewPoint: pt) {
            if event.clickCount >= 2 && !isCmd && !isShift {
                selectedIndices = [pos]
                focusedIndex = pos
                anchorIndex = pos
                delegate?.fileViewportDidUpdateSelection(self)
                let entry = snapshot.entries[viewIndices[pos]]
                delegate?.fileViewport(self, didActivateEntry: entry)
                return
            }

            if isShift {
                let anchor = anchorIndex ?? pos
                let lo = min(anchor, pos)
                let hi = max(anchor, pos)
                if isCmd {
                    selectedIndices.formUnion(lo...hi)
                } else {
                    selectedIndices = Set(lo...hi)
                }
                focusedIndex = pos
                if anchorIndex == nil { anchorIndex = anchor }
            } else if isCmd {
                if selectedIndices.contains(pos) {
                    selectedIndices.remove(pos)
                } else {
                    selectedIndices.insert(pos)
                }
                focusedIndex = pos
                anchorIndex = pos
            } else {
                if !selectedIndices.contains(pos) {
                    selectedIndices = [pos]
                }
                focusedIndex = pos
                anchorIndex = pos
            }
            dragCandidatePos = pos
            delegate?.fileViewportDidUpdateSelection(self)
        } else {
            if !isCmd && !isShift {
                selectedIndices.removeAll()
                focusedIndex = nil
                anchorIndex = nil
                delegate?.fileViewportDidUpdateSelection(self)
            }
            marqueeBaseSelection = (isCmd || isShift) ? selectedIndices : []
            let docPt = viewToDoc(pt)
            marqueeStartDocPt = docPt
            marqueeCurrentDocPt = docPt
            needsDisplay = true
        }
    }

    override func mouseDragged(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)

        if let rCol = resizingCol {
            let delta = pt.x - resizeStartX
            colWidths[rCol] = max(60, resizeStartW + delta)
            clampScroll()
            repositionRenameFieldIfActive()
            needsDisplay = true
            return
        }

        if let dPos = dragCandidatePos, !didStartDragSession {
            let dist = hypot(pt.x - mouseDownViewPt.x, pt.y - mouseDownViewPt.y)
            if dist >= 5.0 {
                didStartDragSession = true
                startFileDragSession(event: event, fallbackPos: dPos)
            }
            return
        }

        if let start = marqueeStartDocPt {
            let cur = viewToDoc(pt)
            marqueeCurrentDocPt = cur
            let mRect = CGRect(
                x: min(start.x, cur.x),
                y: min(start.y, cur.y),
                width: abs(cur.x - start.x),
                height: abs(cur.y - start.y)
            )
            let hit = positionsIntersecting(docRect: mRect)
            if event.modifierFlags.contains(.command) {
                selectedIndices = marqueeBaseSelection.symmetricDifference(hit)
            } else if event.modifierFlags.contains(.shift) {
                selectedIndices = marqueeBaseSelection.union(hit)
            } else {
                selectedIndices = hit
            }
            if let first = hit.min() {
                focusedIndex = first
            }
            delegate?.fileViewportDidUpdateSelection(self)
            needsDisplay = true
        }
    }

    override func mouseUp(with event: NSEvent) {
        resizingCol = nil
        if let dPos = dragCandidatePos, !didStartDragSession {
            let mods = event.modifierFlags
            if !mods.contains(.command) && !mods.contains(.shift) && event.clickCount == 1 {
                if selectedIndices.count > 1 && selectedIndices.contains(dPos) {
                    selectedIndices = [dPos]
                    focusedIndex = dPos
                    anchorIndex = dPos
                    delegate?.fileViewportDidUpdateSelection(self)
                }
            }
        }
        dragCandidatePos = nil
        didStartDragSession = false
        if marqueeStartDocPt != nil {
            marqueeStartDocPt = nil
            marqueeCurrentDocPt = nil
            needsDisplay = true
        }
    }

    override func rightMouseDown(with event: NSEvent) {
        window?.makeFirstResponder(self)
        let pt = convert(event.locationInWindow, from: nil)
        if viewMode == .details && pt.y < headerH { return }

        if let pos = hitTestPos(atViewPoint: pt) {
            if !selectedIndices.contains(pos) {
                selectedIndices = [pos]
                focusedIndex = pos
                anchorIndex = pos
                delegate?.fileViewportDidUpdateSelection(self)
            }
            showItemContextMenu(at: pt)
        } else {
            selectedIndices.removeAll()
            focusedIndex = nil
            delegate?.fileViewportDidUpdateSelection(self)
            showBackgroundContextMenu(at: pt)
        }
    }

    // MARK: - Context Menus

    private func selectedEntries() -> [FileEntry] {
        selectedIndices.sorted().compactMap { pos in
            guard pos >= 0 && pos < viewIndices.count else { return nil }
            return snapshot.entries[viewIndices[pos]]
        }
    }

    private func showItemContextMenu(at pt: NSPoint) {
        let items = selectedEntries()
        guard !items.isEmpty else { return }
        let menu = NSMenu()

        if location == .recycleBin {
            menu.addItem(withTitle: "Restore", action: #selector(ctxRestore), keyEquivalent: "").target = self
            menu.addItem(withTitle: "Delete Immediately", action: #selector(ctxDeletePerm), keyEquivalent: "").target = self
            menu.addItem(.separator())
            menu.addItem(withTitle: "Empty Trash", action: #selector(ctxEmptyTrash), keyEquivalent: "").target = self
            menu.addItem(.separator())
            menu.addItem(withTitle: "Get Info", action: #selector(ctxGetInfo), keyEquivalent: "").target = self
            menu.popUp(positioning: nil, at: pt, in: self)
            return
        }

        menu.addItem(withTitle: "Open", action: #selector(ctxOpen), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Quick Look", action: #selector(ctxQuickLook), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Show in Finder", action: #selector(ctxShowInFinder), keyEquivalent: "").target = self
        menu.addItem(.separator())

        menu.addItem(withTitle: "Cut", action: #selector(ctxCut), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Copy", action: #selector(ctxCopy), keyEquivalent: "").target = self
        let pasteItem = menu.addItem(withTitle: "Paste", action: #selector(ctxPaste), keyEquivalent: "")
        pasteItem.target = self
        pasteItem.isEnabled = (delegate?.fileViewportCanPaste(self) ?? false)
        menu.addItem(.separator())

        if items.count == 1 {
            menu.addItem(withTitle: "Rename", action: #selector(ctxRename), keyEquivalent: "").target = self
        }
        menu.addItem(withTitle: "Move to Trash", action: #selector(ctxTrash), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Delete Immediately", action: #selector(ctxDeletePerm), keyEquivalent: "").target = self
        menu.addItem(.separator())

        if items.count == 1 && items[0].isDir {
            let pinned = delegate?.fileViewportIsPinned(self, url: items[0].fullURL) ?? false
            let title = pinned ? "Unpin from Quick Access" : "Pin to Quick Access"
            menu.addItem(withTitle: title, action: #selector(ctxTogglePin), keyEquivalent: "").target = self
        }
        menu.addItem(withTitle: "Open in Terminal", action: #selector(ctxOpenTerminal), keyEquivalent: "").target = self
        menu.addItem(withTitle: "Get Info", action: #selector(ctxGetInfo), keyEquivalent: "").target = self

        menu.popUp(positioning: nil, at: pt, in: self)
    }

    private func showBackgroundContextMenu(at pt: NSPoint) {
        let menu = NSMenu()
        if location == .recycleBin {
            let emptyItem = menu.addItem(withTitle: "Empty Trash", action: #selector(ctxEmptyTrash), keyEquivalent: "")
            emptyItem.target = self
            emptyItem.isEnabled = !viewIndices.isEmpty
            menu.addItem(.separator())
            menu.addItem(withTitle: "Refresh", action: #selector(ctxRefresh), keyEquivalent: "").target = self
            menu.popUp(positioning: nil, at: pt, in: self)
            return
        }

        if case .path = location {
            menu.addItem(withTitle: "New Folder", action: #selector(ctxNewFolder), keyEquivalent: "").target = self
            menu.addItem(withTitle: "New Text Document", action: #selector(ctxNewFile), keyEquivalent: "").target = self
            menu.addItem(.separator())

            let pasteItem = menu.addItem(withTitle: "Paste", action: #selector(ctxPaste), keyEquivalent: "")
            pasteItem.target = self
            pasteItem.isEnabled = (delegate?.fileViewportCanPaste(self) ?? false)
            menu.addItem(.separator())
        }

        let viewSub = NSMenu()
        for mode in ViewMode.allCases {
            let mi = viewSub.addItem(withTitle: mode.label, action: #selector(ctxViewMode(_:)), keyEquivalent: "")
            mi.target = self
            mi.representedObject = mode
            mi.state = (mode == viewMode) ? .on : .off
        }
        let viewRoot = menu.addItem(withTitle: "View", action: nil, keyEquivalent: "")
        menu.setSubmenu(viewSub, for: viewRoot)

        let sortSub = NSMenu()
        let cols: [(String, SortColumn)] = [("Name", .name), ("Date modified", .dateModified), ("Type", .itemType), ("Size", .size)]
        for (title, col) in cols {
            let mi = sortSub.addItem(withTitle: title, action: #selector(ctxSortCol(_:)), keyEquivalent: "")
            mi.target = self
            mi.representedObject = col
            mi.state = (col == sortCol) ? .on : .off
        }
        let sortRoot = menu.addItem(withTitle: "Sort by", action: nil, keyEquivalent: "")
        menu.setSubmenu(sortSub, for: sortRoot)

        menu.addItem(withTitle: "Refresh", action: #selector(ctxRefresh), keyEquivalent: "").target = self
        if case .path = location {
            menu.addItem(.separator())
            menu.addItem(withTitle: "Open in Terminal", action: #selector(ctxOpenTerminal), keyEquivalent: "").target = self
        }

        menu.popUp(positioning: nil, at: pt, in: self)
    }

    @objc private func ctxOpen() {
        if let first = selectedEntries().first {
            delegate?.fileViewport(self, didActivateEntry: first)
        }
    }
    @objc private func ctxQuickLook() {
        let sel = selectedEntries()
        if !sel.isEmpty { delegate?.fileViewport(self, didQuickLook: sel) }
    }
    @objc private func ctxShowInFinder() {
        let urls = selectedEntries().map { $0.fullURL }
        if !urls.isEmpty { NSWorkspace.shared.activateFileViewerSelecting(urls) }
    }
    @objc private func ctxCut() { delegate?.fileViewport(self, didTrigger: .cut) }
    @objc private func ctxCopy() { delegate?.fileViewport(self, didTrigger: .copy) }
    @objc private func ctxPaste() { delegate?.fileViewport(self, didTrigger: .paste) }
    @objc private func ctxRename() { beginInlineRenameForSelection() }
    @objc private func ctxTrash() { delegate?.fileViewport(self, didTrigger: .delete(permanent: false)) }
    @objc private func ctxDeletePerm() { delegate?.fileViewport(self, didTrigger: .delete(permanent: true)) }
    @objc private func ctxRestore() { delegate?.fileViewport(self, didTrigger: .restore) }
    @objc private func ctxEmptyTrash() { delegate?.fileViewport(self, didTrigger: .emptyTrash) }
    @objc private func ctxNewFolder() { delegate?.fileViewport(self, didTrigger: .newFolder) }
    @objc private func ctxNewFile() { delegate?.fileViewport(self, didTrigger: .newFile) }
    @objc private func ctxRefresh() { delegate?.fileViewport(self, didTrigger: .refresh) }
    @objc private func ctxOpenTerminal() { delegate?.fileViewport(self, didTrigger: .openTerminal) }
    @objc private func ctxTogglePin() {
        if let first = selectedEntries().first, first.isDir {
            delegate?.fileViewport(self, didTogglePin: first.fullURL)
        }
    }
    @objc private func ctxGetInfo() {
        if let first = selectedEntries().first {
            delegate?.fileViewport(self, didShowGetInfo: first.fullURL)
        }
    }
    @objc private func ctxViewMode(_ sender: NSMenuItem) {
        if let m = sender.representedObject as? ViewMode {
            delegate?.fileViewport(self, didChangeViewMode: m)
        }
    }
    @objc private func ctxSortCol(_ sender: NSMenuItem) {
        if let c = sender.representedObject as? SortColumn {
            delegate?.fileViewport(self, didClickSortColumn: c)
        }
    }

    // MARK: - Standard Responder Edit Actions

    @objc func cut(_ sender: Any?) {
        delegate?.fileViewport(self, didTrigger: .cut)
    }

    @objc func copy(_ sender: Any?) {
        delegate?.fileViewport(self, didTrigger: .copy)
    }

    @objc func paste(_ sender: Any?) {
        delegate?.fileViewport(self, didTrigger: .paste)
    }

    @objc override func selectAll(_ sender: Any?) {
        delegate?.fileViewport(self, didTrigger: .selectAll)
    }

    // MARK: - Scroll & Cmd+ScrollWheel ViewMode Cycling

    override func scrollWheel(with event: NSEvent) {
        if event.modifierFlags.contains(.command) {
            let delta = event.scrollingDeltaY
            guard abs(delta) > 0.1 else { return }
            let modes = ViewMode.allCases
            guard let idx = modes.firstIndex(of: viewMode) else { return }
            let nextIdx = delta > 0 ? max(0, idx - 1) : min(modes.count - 1, idx + 1)
            if nextIdx != idx {
                delegate?.fileViewport(self, didChangeViewMode: modes[nextIdx])
            }
            return
        }

        let cs = contentSize()
        let topOffset: CGFloat = (viewMode == .details) ? headerH : 0
        let maxY = max(0, cs.height - max(0, bounds.height - topOffset))
        let maxX = max(0, cs.width - bounds.width)

        if viewMode == .list && abs(event.scrollingDeltaX) < 0.01 && abs(event.scrollingDeltaY) > 0.01 {
            scrollX = min(maxX, max(0, scrollX - event.scrollingDeltaY * 4))
        } else {
            scrollY = min(maxY, max(0, scrollY - event.scrollingDeltaY * 3))
            scrollX = min(maxX, max(0, scrollX - event.scrollingDeltaX * 3))
        }
        repositionRenameFieldIfActive()
        needsDisplay = true
    }

    // MARK: - Keyboard Navigation & Typeahead

    override func keyDown(with event: NSEvent) {
        let mods = event.modifierFlags
        let keyCode = event.keyCode

        // F2 (120) or Return (36 / 76) -> Inline rename when 1 item selected
        if keyCode == 120 || ((keyCode == 36 || keyCode == 76) && !mods.contains(.command)) {
            if selectedIndices.count == 1 && location != .recycleBin {
                beginInlineRenameForSelection()
                return
            }
        }

        // Space (49) -> Quick Look (when not in active typeahead within 700ms)
        let now = ProcessInfo.processInfo.systemUptime
        if keyCode == 49 && (now - typeaheadLastTime > 0.7 || typeaheadBuffer.isEmpty) {
            let sel = selectedEntries()
            if !sel.isEmpty {
                delegate?.fileViewport(self, didQuickLook: sel)
                return
            }
        }

        // Cmd+O or Cmd+Down -> Open
        if mods.contains(.command) && (keyCode == 31 || keyCode == 125) {
            if let first = selectedEntries().first {
                delegate?.fileViewport(self, didActivateEntry: first)
                return
            }
        }

        // Arrow keys: Left 123, Right 124, Down 125, Up 126
        if !mods.contains(.command) && (keyCode == 123 || keyCode == 124 || keyCode == 125 || keyCode == 126) {
            handleArrowKey(keyCode: keyCode, extendSelection: mods.contains(.shift))
            return
        }

        // Home (115), End (119), PageUp (116), PageDown (121)
        if keyCode == 115 || keyCode == 119 || keyCode == 116 || keyCode == 121 {
            handlePageHomeEnd(keyCode: keyCode, extendSelection: mods.contains(.shift))
            return
        }

        // Typeahead (700ms window)
        if !mods.contains(.command) && !mods.contains(.control) && !mods.contains(.option),
           let chars = event.characters, !chars.isEmpty {
            let scalar = chars.unicodeScalars.first!
            if CharacterSet.alphanumerics.contains(scalar) || CharacterSet.punctuationCharacters.contains(scalar) || chars == " " {
                if now - typeaheadLastTime > 0.7 {
                    typeaheadBuffer = ""
                }
                typeaheadLastTime = now
                typeaheadBuffer.append(chars)
                let startAfter = focusedIndex ?? -1
                if let matchPos = NaturalSort.findTypeaheadIndex(
                    snapshot: snapshot,
                    indices: viewIndices,
                    query: typeaheadBuffer,
                    startAfter: startAfter
                ) {
                    selectedIndices = [matchPos]
                    focusedIndex = matchPos
                    anchorIndex = matchPos
                    scrollToEntry(atPos: matchPos)
                    delegate?.fileViewportDidUpdateSelection(self)
                }
                return
            }
        }

        super.keyDown(with: event)
    }

    private func handleArrowKey(keyCode: UInt16, extendSelection: Bool) {
        let count = viewIndices.count
        guard count > 0 else { return }
        let cur = focusedIndex ?? 0
        var next = cur

        switch viewMode {
        case .details:
            if keyCode == 125 { next = min(count - 1, cur + 1) }
            else if keyCode == 126 { next = max(0, cur - 1) }
        case .list:
            let rowsPerCol = listRowsPerColumn()
            switch keyCode {
            case 125: next = min(count - 1, cur + 1)
            case 126: next = max(0, cur - 1)
            case 124: next = min(count - 1, cur + rowsPerCol)
            case 123: next = max(0, cur - rowsPerCol)
            default: break
            }
        default:
            let cols = gridColumnsCount()
            switch keyCode {
            case 124: next = min(count - 1, cur + 1)
            case 123: next = max(0, cur - 1)
            case 125: next = min(count - 1, cur + cols)
            case 126: next = max(0, cur - cols)
            default: break
            }
        }

        if focusedIndex == nil { next = 0 }
        applyKeyboardSelection(targetPos: next, extendSelection: extendSelection)
    }

    private func handlePageHomeEnd(keyCode: UInt16, extendSelection: Bool) {
        let count = viewIndices.count
        guard count > 0 else { return }
        let cur = focusedIndex ?? 0
        let pageStep = max(1, Int(bounds.height / max(24, gridMetrics().cellH)))
        let next: Int
        switch keyCode {
        case 115: next = 0
        case 119: next = count - 1
        case 116: next = max(0, cur - pageStep)
        case 121: next = min(count - 1, cur + pageStep)
        default: return
        }
        applyKeyboardSelection(targetPos: next, extendSelection: extendSelection)
    }

    private func applyKeyboardSelection(targetPos: Int, extendSelection: Bool) {
        if extendSelection {
            let anchor = anchorIndex ?? targetPos
            let lo = min(anchor, targetPos)
            let hi = max(anchor, targetPos)
            selectedIndices = Set(lo...hi)
            if anchorIndex == nil { anchorIndex = anchor }
        } else {
            selectedIndices = [targetPos]
            anchorIndex = targetPos
        }
        focusedIndex = targetPos
        scrollToEntry(atPos: targetPos)
        delegate?.fileViewportDidUpdateSelection(self)
    }

    // MARK: - Inline Rename (NSTextFieldDelegate)

    private func commitInlineRename() {
        guard let pos = renamingPos, pos < viewIndices.count else {
            cancelInlineRename()
            return
        }
        let entry = snapshot.entries[viewIndices[pos]]
        let raw = renameField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        if raw == entry.name {
            cancelInlineRename()
            return
        }
        if let err = DirSnapshot.validateFilename(raw) {
            cancelInlineRename()
            NSSound.beep()
            let alert = NSAlert()
            alert.messageText = "Invalid file name"
            alert.informativeText = err
            alert.alertStyle = .warning
            alert.runModal()
            return
        }
        cancelInlineRename()
        delegate?.fileViewport(self, didRequestRename: entry, to: raw)
    }

    func controlTextDidEndEditing(_ obj: Notification) {
        guard let field = obj.object as? NSTextField, field === renameField else { return }
        if renamingPos != nil {
            commitInlineRename()
        }
    }

    func control(_ control: NSControl, textView: NSTextView, doCommandBy commandSelector: Selector) -> Bool {
        guard control === renameField else { return false }
        if commandSelector == #selector(NSResponder.insertNewline(_:)) {
            commitInlineRename()
            return true
        }
        if commandSelector == #selector(NSResponder.cancelOperation(_:)) {
            cancelInlineRename()
            return true
        }
        return false
    }

    // MARK: - NSDraggingSource

    private func startFileDragSession(event: NSEvent, fallbackPos: Int) {
        var entries = selectedEntries()
        if entries.isEmpty, fallbackPos < viewIndices.count {
            entries = [snapshot.entries[viewIndices[fallbackPos]]]
        }
        guard !entries.isEmpty else { return }

        var dragItems: [NSDraggingItem] = []
        dragItems.reserveCapacity(entries.count)
        let pt = convert(event.locationInWindow, from: nil)
        for entry in entries {
            let item = NSDraggingItem(pasteboardWriter: entry.fullURL as NSURL)
            let icon = IconThumbCache.shared.icon(for: entry.fullURL, isDir: entry.isDir, size: 32)
            item.setDraggingFrame(CGRect(x: pt.x - 16, y: pt.y - 16, width: 32, height: 32), contents: icon)
            dragItems.append(item)
        }
        beginDraggingSession(with: dragItems, event: event, source: self)
    }

    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        return [.copy, .move, .generic]
    }

    // MARK: - NSDraggingDestination

    private func currentPathLocationURL() -> URL? {
        if case .path(let url) = location { return url }
        return nil
    }

    private func extractDraggedURLs(from info: NSDraggingInfo) -> [URL] {
        let pb = info.draggingPasteboard
        let opts: [NSPasteboard.ReadingOptionKey: Any] = [.urlReadingFileURLsOnly: true]
        return (pb.readObjects(forClasses: [NSURL.self], options: opts) as? [URL]) ?? []
    }

    override func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation {
        return updateDropTarget(sender)
    }

    override func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
        return updateDropTarget(sender)
    }

    override func draggingExited(_ sender: NSDraggingInfo?) {
        if dropTargetPos != nil || dropTargetViewport {
            dropTargetPos = nil
            dropTargetViewport = false
            needsDisplay = true
        }
    }

    override func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
        defer {
            dropTargetPos = nil
            dropTargetViewport = false
            needsDisplay = true
        }
        let urls = extractDraggedURLs(from: sender)
        guard !urls.isEmpty else { return false }

        let destURL: URL?
        if let pos = dropTargetPos, pos < viewIndices.count {
            let entry = snapshot.entries[viewIndices[pos]]
            destURL = entry.isDir ? entry.fullURL : currentPathLocationURL()
        } else {
            destURL = currentPathLocationURL()
        }
        guard let dest = destURL else { return false }

        let isOption = NSEvent.modifierFlags.contains(.option)
        let sameVolume = urls.allSatisfy { isSameVolume($0, dest) }
        let isCopy = isOption || !sameVolume
        delegate?.fileViewport(self, didReceiveDrop: urls, to: dest, isCopy: isCopy)
        return true
    }

    private func updateDropTarget(_ sender: NSDraggingInfo) -> NSDragOperation {
        let urls = extractDraggedURLs(from: sender)
        guard !urls.isEmpty else {
            dropTargetPos = nil
            dropTargetViewport = false
            needsDisplay = true
            return []
        }

        let pt = convert(sender.draggingLocation, from: nil)
        var newDropPos: Int? = nil
        var newDropViewport = false
        var destDir: URL? = nil

        if let pos = hitTestPos(atViewPoint: pt), pos < viewIndices.count {
            let entry = snapshot.entries[viewIndices[pos]]
            if entry.isDir && !urls.contains(where: { $0.standardizedFileURL == entry.fullURL.standardizedFileURL }) {
                newDropPos = pos
                destDir = entry.fullURL
            }
        }
        if destDir == nil, let curDir = currentPathLocationURL() {
            newDropViewport = true
            destDir = curDir
        }

        if newDropPos != dropTargetPos || newDropViewport != dropTargetViewport {
            dropTargetPos = newDropPos
            dropTargetViewport = newDropViewport
            needsDisplay = true
        }

        guard let dest = destDir else { return [] }
        let isOption = NSEvent.modifierFlags.contains(.option)
        let sameVolume = urls.allSatisfy { isSameVolume($0, dest) }
        return (isOption || !sameVolume) ? .copy : .move
    }

    private func isSameVolume(_ a: URL, _ b: URL) -> Bool {
        let va = try? a.resourceValues(forKeys: [.volumeIdentifierKey]).volumeIdentifier as? NSObject
        let vb = try? b.resourceValues(forKeys: [.volumeIdentifierKey]).volumeIdentifier as? NSObject
        if let va = va, let vb = vb {
            return va.isEqual(vb)
        }
        return true
    }
}
