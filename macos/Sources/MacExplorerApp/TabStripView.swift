import AppKit
import MacExplorerCore

struct ExplorerTabModel {
    let id: UInt64
    var location: Location
    var history: [Location]
    var historyIndex: Int
    var viewMode: ViewMode
    var sortCol: SortColumn
    var sortOrder: SortOrder
    var searchQueryText: String
    var searchActive: Bool
    var snapshot: DirSnapshot
    var viewIndices: [Int]
    var selectedIndices: Set<Int>
    var focusedIndex: Int?
    var anchorIndex: Int?
    var scrollY: CGFloat
    var loading: Bool
    var statusError: String?
    var watcher: DirWatcher?
    var generation: UInt64
    var searchHandle: SearchHandle?
    var selectionVersion: UInt64
    var pendingSelectNames: Set<String>?
    var pendingRenameName: String?
    var lanWritable: Bool = false

    var title: String {
        if searchActive && !searchQueryText.isEmpty {
            return "Search: \(searchQueryText)"
        }
        return location.title
    }
}

protocol ExplorerTabStripDelegate: AnyObject {
    func tabStrip(_ strip: ExplorerTabStripView, didSelectTab index: Int)
    func tabStrip(_ strip: ExplorerTabStripView, didCloseTab index: Int)
    func tabStripDidClickAdd(_ strip: ExplorerTabStripView)
    func tabStrip(_ strip: ExplorerTabStripView, didMoveTabFrom fromIdx: Int, to toIdx: Int)
    func tabStrip(_ strip: ExplorerTabStripView, didTearOffTab index: Int, screenPoint: NSPoint)
}

final class ExplorerTabStripView: NSView {
    static let leftPad: CGFloat = 78.0
    static let tabMaxW: CGFloat = 210.0
    static let tabGap: CGFloat = 3.0

    weak var delegate: ExplorerTabStripDelegate?
    var tabs: [ExplorerTabModel] = [] { didSet { needsDisplay = true } }
    var activeIndex: Int = 0 { didSet { needsDisplay = true } }

    private var hoverTab: Int?
    private var hoverClose: Int?
    private var hoverAdd: Bool = false
    private var dragIdx: Int?
    private var dragStartPt: NSPoint = .zero
    private var trackingRef: NSTrackingArea?

    override var isFlipped: Bool { true }
    override var mouseDownCanMoveWindow: Bool { false }

    override func updateTrackingAreas() {
        super.updateTrackingAreas()
        if let t = trackingRef { removeTrackingArea(t) }
        let t = NSTrackingArea(rect: bounds, options: [.mouseMoved, .mouseEnteredAndExited, .activeAlways], owner: self, userInfo: nil)
        addTrackingArea(t)
        trackingRef = t
    }

    private func computedTabWidth() -> CGFloat {
        let avail = max(120, bounds.width - Self.leftPad - 44.0)
        let n = max(1, tabs.count)
        return min(Self.tabMaxW, max(90.0, (avail - CGFloat(n - 1) * Self.tabGap) / CGFloat(n)))
    }

    private func tabRect(at index: Int, tabW: CGFloat) -> CGRect {
        let x = Self.leftPad + CGFloat(index) * (tabW + Self.tabGap)
        return CGRect(x: x, y: 5, width: tabW, height: bounds.height - 5)
    }

    private func closeRect(for tabRect: CGRect) -> CGRect {
        CGRect(x: tabRect.maxX - 24, y: tabRect.minY + 7, width: 18, height: 18)
    }

    private func addRect(tabW: CGFloat) -> CGRect {
        let x = Self.leftPad + CGFloat(tabs.count) * (tabW + Self.tabGap) + 4
        return CGRect(x: min(x, bounds.width - 34), y: 6, width: 28, height: 28)
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        let tabW = computedTabWidth()

        for (i, tab) in tabs.enumerated() {
            let r = tabRect(at: i, tabW: tabW)
            let isActive = (i == activeIndex)
            let isHover = (hoverTab == i)

            if isActive {
                theme.tabActive.setFill()
                NSBezierPath(roundedRect: CGRect(x: r.minX, y: r.minY, width: r.width, height: r.height + 8), xRadius: 8, yRadius: 8).fill()
            } else if isHover {
                theme.tabHover.setFill()
                NSBezierPath(roundedRect: CGRect(x: r.minX, y: r.minY + 1, width: r.width, height: r.height - 4), xRadius: 6, yRadius: 6).fill()
            }

            let symName: String
            switch tab.location {
            case .home: symName = "house.fill"
            case .thisPc: symName = "desktopcomputer"
            case .recycleBin: symName = "trash"
            case .network: symName = "network"
            case .lanShare: symName = "externaldrive.connected.to.line.below"
            case .path: symName = "folder.fill"
            }
            if let img = NSImage(systemSymbolName: symName, accessibilityDescription: nil) {
                img.isTemplate = true
                let tint: NSColor = (tab.location == .home || tab.location == .thisPc || tab.location == .recycleBin) ? theme.accent : theme.folderAmber
                tint.set()
                img.draw(in: CGRect(x: r.minX + 10, y: r.minY + 9, width: 15, height: 15))
            }

            let para = NSMutableParagraphStyle()
            para.lineBreakMode = .byTruncatingTail
            let attrs: [NSAttributedString.Key: Any] = [
                .font: NSFont.systemFont(ofSize: 12.5, weight: isActive ? .semibold : .regular),
                .foregroundColor: theme.textPrimary,
                .paragraphStyle: para
            ]
            (tab.title as NSString).draw(in: CGRect(x: r.minX + 30, y: r.minY + 9, width: max(12, r.width - 58), height: 18), withAttributes: attrs)

            if isActive || tabW >= 100 || isHover {
                let cr = closeRect(for: r)
                if hoverClose == i {
                    theme.controlHover.setFill()
                    NSBezierPath(roundedRect: cr, xRadius: 4, yRadius: 4).fill()
                }
                let cPara = NSMutableParagraphStyle()
                cPara.alignment = .center
                ("×" as NSString).draw(in: CGRect(x: cr.minX, y: cr.minY + 1, width: cr.width, height: cr.height), withAttributes: [
                    .font: NSFont.systemFont(ofSize: 13),
                    .foregroundColor: theme.textSecondary,
                    .paragraphStyle: cPara
                ])
            }
        }

        let ar = addRect(tabW: tabW)
        if hoverAdd {
            theme.controlHover.setFill()
            NSBezierPath(roundedRect: ar, xRadius: 6, yRadius: 6).fill()
        }
        let aPara = NSMutableParagraphStyle()
        aPara.alignment = .center
        ("+" as NSString).draw(in: CGRect(x: ar.minX, y: ar.minY + 5, width: ar.width, height: 20), withAttributes: [
            .font: NSFont.systemFont(ofSize: 15),
            .foregroundColor: theme.textPrimary,
            .paragraphStyle: aPara
        ])
    }

    override func mouseMoved(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let tabW = computedTabWidth()
        var nhTab: Int?
        var nhClose: Int?
        for i in 0..<tabs.count {
            let r = tabRect(at: i, tabW: tabW)
            if r.contains(pt) {
                nhTab = i
                if closeRect(for: r).contains(pt) { nhClose = i }
                break
            }
        }
        let nhAdd = addRect(tabW: tabW).contains(pt)
        if nhTab != hoverTab || nhClose != hoverClose || nhAdd != hoverAdd {
            hoverTab = nhTab
            hoverClose = nhClose
            hoverAdd = nhAdd
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        hoverTab = nil
        hoverClose = nil
        hoverAdd = false
        needsDisplay = true
    }

    override func mouseDown(with event: NSEvent) {
        let pt = convert(event.locationInWindow, from: nil)
        let tabW = computedTabWidth()
        if addRect(tabW: tabW).contains(pt) {
            delegate?.tabStripDidClickAdd(self)
            return
        }
        for i in 0..<tabs.count {
            let r = tabRect(at: i, tabW: tabW)
            if r.contains(pt) {
                if closeRect(for: r).contains(pt) {
                    delegate?.tabStrip(self, didCloseTab: i)
                    return
                }
                delegate?.tabStrip(self, didSelectTab: i)
                dragIdx = i
                dragStartPt = pt
                return
            }
        }
        window?.performDrag(with: event)
    }

    override func mouseDragged(with event: NSEvent) {
        guard let idx = dragIdx else { return }
        let pt = convert(event.locationInWindow, from: nil)
        if abs(pt.y - dragStartPt.y) > 36.0 && tabs.count > 1 {
            dragIdx = nil
            delegate?.tabStrip(self, didTearOffTab: idx, screenPoint: NSEvent.mouseLocation)
            return
        }
        let tabW = computedTabWidth()
        let target = max(0, min(tabs.count - 1, Int(floor((pt.x - Self.leftPad) / (tabW + Self.tabGap)))))
        if target != idx {
            dragIdx = target
            delegate?.tabStrip(self, didMoveTabFrom: idx, to: target)
        }
    }

    override func mouseUp(with event: NSEvent) {
        dragIdx = nil
    }
}
