import AppKit
import MacExplorerCore

protocol StatusBarDelegate: AnyObject {
    func statusBar(_ bar: StatusBarView, didSelectViewMode mode: ViewMode)
}

final class StatusBarView: NSView {
    weak var delegate: StatusBarDelegate?

    var totalCount: Int = 0 { didSet { needsDisplay = true } }
    var selectionCount: Int = 0 { didSet { needsDisplay = true } }
    var selectedBytes: UInt64 = 0 { didSet { needsDisplay = true } }
    var hasSelectedFiles: Bool = false { didSet { needsDisplay = true } }
    var statusNote: String? = nil { didSet { needsDisplay = true } }
    var currentViewMode: ViewMode = .details { didSet { needsDisplay = true } }
    var showsViewButtons: Bool = true { didSet { needsDisplay = true } }

    private var hoverBtn: Int?
    private var trackingRef: NSTrackingArea?

    override var isFlipped: Bool { true }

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

    private func detailsBtnRect() -> CGRect {
        CGRect(x: bounds.width - 56, y: 3, width: 22, height: 20)
    }

    private func largeIconsBtnRect() -> CGRect {
        CGRect(x: bounds.width - 30, y: 3, width: 22, height: 20)
    }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.chromeBg.setFill()
        bounds.fill()

        theme.borderHairline.setFill()
        NSRect(x: 0, y: 0, width: bounds.width, height: 1).fill()

        var parts: [String] = []
        let countLabel = totalCount == 1 ? "1 item" : "\(totalCount) items"
        parts.append(countLabel)

        if selectionCount > 0 {
            let selLabel = selectionCount == 1 ? "1 item selected" : "\(selectionCount) items selected"
            if hasSelectedFiles {
                parts.append("\(selLabel)  \(DirSnapshot.formatByteSize(selectedBytes))")
            } else {
                parts.append(selLabel)
            }
        }
        if let note = statusNote, !note.isEmpty {
            parts.append(note)
        }

        let summary = parts.joined(separator: "   |   ")
        let para = NSMutableParagraphStyle()
        para.lineBreakMode = .byTruncatingTail
        let textW = max(20, bounds.width - (showsViewButtons ? 80 : 20))
        (summary as NSString).draw(
            in: CGRect(x: 12, y: 5, width: textW, height: 16),
            withAttributes: [
                .font: NSFont.systemFont(ofSize: 11.5),
                .foregroundColor: theme.textSecondary,
                .paragraphStyle: para
            ]
        )

        guard showsViewButtons else { return }

        let btns: [(Int, CGRect, String, Bool)] = [
            (0, detailsBtnRect(), "list.bullet", currentViewMode == .details),
            (1, largeIconsBtnRect(), "square.grid.2x2", currentViewMode == .largeIcons),
        ]
        for (idx, rect, sym, isActive) in btns {
            let path = NSBezierPath(roundedRect: rect, xRadius: 4, yRadius: 4)
            if isActive {
                theme.rowSelected.setFill()
                path.fill()
            } else if hoverBtn == idx {
                theme.controlHover.setFill()
                path.fill()
            }
            if let img = NSImage(systemSymbolName: sym, accessibilityDescription: nil) {
                img.isTemplate = true
                (isActive ? theme.accent : theme.textSecondary).set()
                img.draw(in: CGRect(x: rect.minX + 4, y: rect.minY + 3, width: 14, height: 14))
            }
        }
    }

    override func mouseMoved(with event: NSEvent) {
        guard showsViewButtons else { return }
        let pt = convert(event.locationInWindow, from: nil)
        var nh: Int? = nil
        if detailsBtnRect().contains(pt) { nh = 0 }
        else if largeIconsBtnRect().contains(pt) { nh = 1 }
        if nh != hoverBtn {
            hoverBtn = nh
            needsDisplay = true
        }
    }

    override func mouseExited(with event: NSEvent) {
        if hoverBtn != nil {
            hoverBtn = nil
            needsDisplay = true
        }
    }

    override func mouseDown(with event: NSEvent) {
        guard showsViewButtons else { return }
        let pt = convert(event.locationInWindow, from: nil)
        if detailsBtnRect().contains(pt) {
            delegate?.statusBar(self, didSelectViewMode: .details)
        } else if largeIconsBtnRect().contains(pt) {
            delegate?.statusBar(self, didSelectViewMode: .largeIcons)
        }
    }
}
