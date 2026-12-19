import AppKit
import MacExplorerCore

final class DetailsPaneView: NSView {
    var location: Location = .home { didSet { needsDisplay = true } }
    var totalItemCount: Int = 0 { didSet { needsDisplay = true } }
    var selectedEntries: [FileEntry] = [] { didSet { scrollY = 0; needsDisplay = true } }

    private var scrollY: CGFloat = 0
    private var contentHeight: CGFloat = 0

    private static let dateFormatter: DateFormatter = {
        let df = DateFormatter()
        df.dateStyle = .medium
        df.timeStyle = .short
        return df
    }()

    override var isFlipped: Bool { true }

    override func draw(_ dirtyRect: NSRect) {
        let theme = ExplorerTheme.current(for: effectiveAppearance)
        theme.surfaceSecondary.setFill()
        bounds.fill()

        let w = bounds.width
        guard w >= 40 else { return }

        let padX: CGFloat = 16
        let innerW = max(20, w - padX * 2)
        var y: CGFloat = 18 - scrollY

        let centerPara = NSMutableParagraphStyle()
        centerPara.alignment = .center
        centerPara.lineBreakMode = .byWordWrapping

        let leftPara = NSMutableParagraphStyle()
        leftPara.lineBreakMode = .byTruncatingMiddle

        if selectedEntries.isEmpty {
            let symName: String
            let isAccent: Bool
            switch location {
            case .home:
                symName = "house.fill"
                isAccent = true
            case .thisPc:
                symName = "desktopcomputer"
                isAccent = true
            case .recycleBin:
                symName = "trash"
                isAccent = true
            case .network:
                symName = "network"
                isAccent = true
            case .lanShare:
                symName = "externaldrive.connected.to.line.below"
                isAccent = true
            case .path:
                symName = "folder.fill"
                isAccent = false
            }
            if let img = NSImage(systemSymbolName: symName, accessibilityDescription: nil) {
                img.isTemplate = true
                let tint: NSColor = isAccent ? theme.accent : theme.folderAmber
                tint.set()
                img.draw(in: CGRect(x: (w - 64) * 0.5, y: y + 8, width: 64, height: 64))
            }
            y += 88
            (location.title as NSString).draw(
                in: CGRect(x: padX, y: y, width: innerW, height: 24),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 14, weight: .semibold),
                    .foregroundColor: theme.textPrimary,
                    .paragraphStyle: centerPara
                ]
            )
            y += 26
            let countStr = totalItemCount == 1 ? "1 item" : "\(totalItemCount) items"
            (countStr as NSString).draw(
                in: CGRect(x: padX, y: y, width: innerW, height: 18),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 12),
                    .foregroundColor: theme.textSecondary,
                    .paragraphStyle: centerPara
                ]
            )
            if case .lanShare(let addr, let hostName, let shareId, _, let relPath) = location {
                y += 28
                theme.borderHairline.setFill()
                NSRect(x: padX, y: y, width: innerW, height: 1).fill()
                y += 14
                let uri = LanShare.shareLanURI(addr: addr, shareId: shareId, relPath: relPath)
                let lanRows: [(String, String)] = [
                    ("Host", "\(hostName) (\(addr))"),
                    ("Address", uri),
                    ("Items", "\(totalItemCount)")
                ]
                for (k, v) in lanRows {
                    y = drawMetaRow(key: k, value: v, y: y, padX: padX, innerW: innerW, theme: theme, para: leftPara)
                }
            } else {
                y += 30
                ("Select an item to view details." as NSString).draw(
                    in: CGRect(x: padX, y: y, width: innerW, height: 34),
                    withAttributes: [
                        .font: NSFont.systemFont(ofSize: 11.5),
                        .foregroundColor: theme.textDisabled,
                        .paragraphStyle: centerPara
                    ]
                )
            }
            contentHeight = y + scrollY + 40
            return
        }

        if selectedEntries.count > 1 {
            if let img = NSImage(systemSymbolName: "square.stack.3d.up.fill", accessibilityDescription: nil) {
                img.isTemplate = true
                theme.accent.set()
                img.draw(in: CGRect(x: (w - 64) * 0.5, y: y + 8, width: 64, height: 64))
            }
            y += 88

            let title = "\(selectedEntries.count) items selected"
            (title as NSString).draw(
                in: CGRect(x: padX, y: y, width: innerW, height: 22),
                withAttributes: [
                    .font: NSFont.systemFont(ofSize: 14, weight: .semibold),
                    .foregroundColor: theme.textPrimary,
                    .paragraphStyle: centerPara
                ]
            )
            y += 30

            theme.borderHairline.setFill()
            NSRect(x: padX, y: y, width: innerW, height: 1).fill()
            y += 14

            let dirCount = selectedEntries.filter { $0.isDir }.count
            let fileCount = selectedEntries.count - dirCount
            let totalBytes = selectedEntries.reduce(UInt64(0)) { $0 + ($1.isDir ? 0 : $1.size) }

            var rows: [(String, String)] = [
                ("Selected", "\(selectedEntries.count) items"),
                ("Folders", "\(dirCount)"),
                ("Files", "\(fileCount)"),
            ]
            if fileCount > 0 {
                rows.append(("Combined size", DirSnapshot.formatByteSize(totalBytes)))
            }
            for (k, v) in rows {
                y = drawMetaRow(key: k, value: v, y: y, padX: padX, innerW: innerW, theme: theme, para: leftPara)
            }
            contentHeight = y + scrollY + 20
            return
        }

        let entry = selectedEntries[0]
        let thumbRect = CGRect(x: (w - 80) * 0.5, y: y, width: 80, height: 80)
        let img = IconThumbCache.shared.thumbnail(for: entry.fullURL, isDir: entry.isDir, size: 80) { [weak self] in
            self?.needsDisplay = true
        }
        drawAspectFit(image: img, in: thumbRect, alpha: entry.isHidden ? 0.55 : 1.0)
        y += 92

        let nameAttrs: [NSAttributedString.Key: Any] = [
            .font: NSFont.systemFont(ofSize: 13.5, weight: .semibold),
            .foregroundColor: theme.textPrimary,
            .paragraphStyle: centerPara
        ]
        let nameBox = (entry.name as NSString).boundingRect(
            with: NSSize(width: innerW, height: 80),
            options: [.usesLineFragmentOrigin, .usesFontLeading],
            attributes: nameAttrs
        )
        let nameH = min(72, max(20, ceil(nameBox.height)))
        (entry.name as NSString).draw(in: CGRect(x: padX, y: y, width: innerW, height: nameH), withAttributes: nameAttrs)
        y += nameH + 4

        let kindLabel = kindDescription(for: entry)
        (kindLabel as NSString).draw(
            in: CGRect(x: padX, y: y, width: innerW, height: 18),
            withAttributes: [
                .font: NSFont.systemFont(ofSize: 11.5),
                .foregroundColor: theme.textSecondary,
                .paragraphStyle: centerPara
            ]
        )
        y += 26

        theme.borderHairline.setFill()
        NSRect(x: padX, y: y, width: innerW, height: 1).fill()
        y += 14

        let sizeStr = entry.isDir ? "Folder" : "\(DirSnapshot.formatByteSize(entry.size)) (\(entry.size) bytes)"
        let modStr = entry.modifiedAt > 0 ? Self.dateFormatter.string(from: Date(timeIntervalSince1970: entry.modifiedAt)) : "—"
        let crtStr = entry.createdAt > 0 ? Self.dateFormatter.string(from: Date(timeIntervalSince1970: entry.createdAt)) : "—"
        let permStr = permissionsString(for: entry)

        let rows: [(String, String)] = [
            ("Type", kindLabel),
            ("Size", sizeStr),
            ("Modified", modStr),
            ("Created", crtStr),
            ("Permissions", permStr),
            ("Location", entry.fullURL.deletingLastPathComponent().path),
        ]
        for (k, v) in rows {
            y = drawMetaRow(key: k, value: v, y: y, padX: padX, innerW: innerW, theme: theme, para: leftPara)
        }
        contentHeight = y + scrollY + 20
    }

    private func drawMetaRow(
        key: String,
        value: String,
        y: CGFloat,
        padX: CGFloat,
        innerW: CGFloat,
        theme: ExplorerTheme,
        para: NSParagraphStyle
    ) -> CGFloat {
        (key as NSString).draw(
            in: CGRect(x: padX, y: y, width: innerW, height: 15),
            withAttributes: [
                .font: NSFont.systemFont(ofSize: 11, weight: .medium),
                .foregroundColor: theme.textSecondary,
                .paragraphStyle: para
            ]
        )
        (value as NSString).draw(
            in: CGRect(x: padX, y: y + 16, width: innerW, height: 18),
            withAttributes: [
                .font: NSFont.systemFont(ofSize: 12),
                .foregroundColor: theme.textPrimary,
                .paragraphStyle: para
            ]
        )
        return y + 40
    }

    private func drawAspectFit(image: NSImage, in rect: CGRect, alpha: CGFloat) {
        let srcSize = image.size
        guard srcSize.width > 0, srcSize.height > 0 else {
            image.draw(in: rect, from: .zero, operation: .sourceOver, fraction: alpha, respectFlipped: true, hints: nil)
            return
        }
        let scale = min(rect.width / srcSize.width, rect.height / srcSize.height)
        let dw = srcSize.width * scale
        let dh = srcSize.height * scale
        let dst = CGRect(
            x: rect.minX + (rect.width - dw) * 0.5,
            y: rect.minY + (rect.height - dh) * 0.5,
            width: dw,
            height: dh
        )
        image.draw(in: dst, from: .zero, operation: .sourceOver, fraction: alpha, respectFlipped: true, hints: nil)
    }

    private func kindDescription(for entry: FileEntry) -> String {
        if entry.flags.contains(.symlink) && entry.isDir { return "Folder Alias" }
        if entry.flags.contains(.symlink) { return "Alias" }
        if entry.isDir { return "Folder" }
        if entry.ext.isEmpty { return "Document" }
        return "\(entry.ext.uppercased()) File"
    }

    private func permissionsString(for entry: FileEntry) -> String {
        var flagsDesc: [String] = []
        if let attrs = try? FileManager.default.attributesOfItem(atPath: entry.fullURL.path),
           let posix = attrs[.posixPermissions] as? NSNumber {
            let mode = posix.intValue & 0o777
            let r = { (bit: Int, ch: String) in (mode & bit) != 0 ? ch : "-" }
            let s = r(0o400, "r") + r(0o200, "w") + r(0o100, "x")
                + r(0o040, "r") + r(0o020, "w") + r(0o010, "x")
                + r(0o004, "r") + r(0o002, "w") + r(0o001, "x")
            flagsDesc.append(String(format: "%@ (%03o)", s, mode))
        }
        if entry.flags.contains(.readonly) { flagsDesc.append("Read-only") }
        if entry.flags.contains(.hidden) { flagsDesc.append("Hidden") }
        if entry.flags.contains(.symlink) { flagsDesc.append("Symlink") }
        return flagsDesc.isEmpty ? "Standard" : flagsDesc.joined(separator: " • ")
    }

    override func scrollWheel(with event: NSEvent) {
        let maxScroll = max(0, contentHeight - bounds.height)
        scrollY = min(maxScroll, max(0, scrollY - event.scrollingDeltaY * 3))
        needsDisplay = true
    }
}
