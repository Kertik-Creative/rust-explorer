import AppKit
import MacExplorerCore

enum LanDialogs {
    struct ShareDialogResult {
        var name: String
        var writable: Bool
        var pin: String?
    }

    @MainActor
    static func promptShareFolder(
        folderURL: URL,
        existing: SharedFolderConfig?,
        localAddr: String
    ) -> ShareDialogResult? {
        let alert = NSAlert()
        alert.messageText = existing == nil ? "Share Folder on Local Network" : "Edit Shared Folder"
        alert.informativeText = existing.map {
            "Address: \(LanShare.shareLanURI(addr: localAddr, shareId: $0.shareId))"
        } ?? "Folder: \(folderURL.path)\nPeers on your LAN will discover this share automatically."
        alert.addButton(withTitle: existing == nil ? "Share" : "Save")
        alert.addButton(withTitle: "Cancel")

        let container = NSView(frame: NSRect(x: 0, y: 0, width: 340, height: 112))

        let nameLabel = NSTextField(labelWithString: "Share Name:")
        nameLabel.frame = NSRect(x: 0, y: 84, width: 90, height: 20)
        container.addSubview(nameLabel)

        let nameField = NSTextField(frame: NSRect(x: 92, y: 82, width: 244, height: 24))
        let defaultName = existing?.name ?? (folderURL.lastPathComponent.isEmpty ? folderURL.path : folderURL.lastPathComponent)
        nameField.stringValue = defaultName
        container.addSubview(nameField)

        let writableCheckbox = NSButton(checkboxWithTitle: "Allow editing (Read-Write)", target: nil, action: nil)
        writableCheckbox.frame = NSRect(x: 92, y: 50, width: 244, height: 22)
        writableCheckbox.state = (existing?.writable ?? false) ? .on : .off
        container.addSubview(writableCheckbox)

        let pinLabel = NSTextField(labelWithString: "Optional PIN:")
        pinLabel.frame = NSRect(x: 0, y: 18, width: 90, height: 20)
        container.addSubview(pinLabel)

        let pinField = NSTextField(frame: NSRect(x: 92, y: 16, width: 150, height: 24))
        pinField.placeholderString = "None"
        pinField.stringValue = existing?.pin ?? ""
        container.addSubview(pinField)

        let genButton = PinGenerateHelper(title: "Generate", field: pinField)
        genButton.frame = NSRect(x: 248, y: 15, width: 88, height: 26)
        container.addSubview(genButton)

        alert.accessoryView = container
        alert.window.initialFirstResponder = nameField

        guard alert.runModal() == .alertFirstButtonReturn else { return nil }
        let cleanName = nameField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let cleanPin = pinField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        return ShareDialogResult(
            name: cleanName.isEmpty ? defaultName : cleanName,
            writable: writableCheckbox.state == .on,
            pin: cleanPin.isEmpty ? nil : cleanPin
        )
    }

    @MainActor
    static func promptConnectByIP() -> String? {
        let alert = NSAlert()
        alert.messageText = "Connect to PC/Mac by IP"
        alert.informativeText = "Enter an IP address, IP:port, or lan:// address (default port: \(LanShare.defaultTcpPort))."
        alert.addButton(withTitle: "Connect")
        alert.addButton(withTitle: "Cancel")

        let field = NSTextField(frame: NSRect(x: 0, y: 0, width: 300, height: 24))
        field.placeholderString = "192.168.1.50:\(LanShare.defaultTcpPort)"
        alert.accessoryView = field
        alert.window.initialFirstResponder = field

        guard alert.runModal() == .alertFirstButtonReturn else { return nil }
        let trimmed = field.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        return trimmed.isEmpty ? nil : trimmed
    }

    @MainActor
    static func promptPin(shareName: String, hostName: String, message: String? = nil) -> String? {
        let alert = NSAlert()
        alert.messageText = "PIN Required"
        alert.informativeText = message ?? "Enter the PIN for '\(shareName)' on \(hostName):"
        alert.addButton(withTitle: "OK")
        alert.addButton(withTitle: "Cancel")

        let field = NSSecureTextField(frame: NSRect(x: 0, y: 0, width: 220, height: 24))
        field.placeholderString = "6-digit PIN"
        alert.accessoryView = field
        alert.window.initialFirstResponder = field

        guard alert.runModal() == .alertFirstButtonReturn else { return nil }
        return field.stringValue
    }

    @MainActor
    static func promptManageShares(
        shares: [SharedFolderConfig],
        localAddr: String,
        onCopyAddress: @escaping (SharedFolderConfig) -> Void,
        onToggleWritable: @escaping (SharedFolderConfig) -> Void,
        onRotatePin: @escaping (SharedFolderConfig) -> Void,
        onClearPin: @escaping (SharedFolderConfig) -> Void,
        onRemove: @escaping (SharedFolderConfig) -> Void
    ) {
        let alert = NSAlert()
        alert.messageText = "Manage Shared Folders"
        if shares.isEmpty {
            alert.informativeText = "No folders are currently shared.\n\nOpen a folder and click Share ▾ in the command bar to share it on your LAN.\n\nThis Mac listens at: \(localAddr)"
            alert.addButton(withTitle: "Close")
            alert.runModal()
            return
        }

        alert.informativeText = "Listening at: \(localAddr)\nSelect a shared folder to manage:"
        alert.addButton(withTitle: "Close")

        let width: CGFloat = 460
        let rowH: CGFloat = 54
        let height = min(320, max(rowH, CGFloat(shares.count) * rowH))
        let scroll = NSScrollView(frame: NSRect(x: 0, y: 0, width: width, height: height))
        scroll.hasVerticalScroller = true
        scroll.borderType = .bezelBorder

        let docH = CGFloat(shares.count) * rowH
        let doc = NSView(frame: NSRect(x: 0, y: 0, width: width - 2, height: docH))

        for (i, cfg) in shares.enumerated() {
            let y = docH - CGFloat(i + 1) * rowH
            let row = NSView(frame: NSRect(x: 0, y: y, width: width - 2, height: rowH))

            let badge = cfg.writable ? "RW" : "RO"
            let pinDesc = cfg.hasPin ? " • PIN: \(cfg.pin!)" : ""
            let title = NSTextField(labelWithString: "\(cfg.name) (\(badge)\(pinDesc))")
            title.font = NSFont.systemFont(ofSize: 12.5, weight: .semibold)
            title.frame = NSRect(x: 10, y: 28, width: 250, height: 18)
            row.addSubview(title)

            let sub = NSTextField(labelWithString: cfg.path)
            sub.font = NSFont.systemFont(ofSize: 11)
            sub.textColor = .secondaryLabelColor
            sub.lineBreakMode = .byTruncatingMiddle
            sub.frame = NSRect(x: 10, y: 8, width: 250, height: 16)
            row.addSubview(sub)

            let copyBtn = ActionButton(title: "Copy") { onCopyAddress(cfg) }
            copyBtn.frame = NSRect(x: 264, y: 14, width: 52, height: 26)
            row.addSubview(copyBtn)

            let modeBtn = ActionButton(title: cfg.writable ? "RW" : "RO") {
                onToggleWritable(cfg)
                NSApp.stopModal()
            }
            modeBtn.frame = NSRect(x: 318, y: 14, width: 42, height: 26)
            row.addSubview(modeBtn)

            let pinBtn = ActionButton(title: cfg.hasPin ? "No PIN" : "PIN") {
                if cfg.hasPin {
                    onClearPin(cfg)
                } else {
                    onRotatePin(cfg)
                }
                NSApp.stopModal()
            }
            pinBtn.frame = NSRect(x: 362, y: 14, width: 52, height: 26)
            row.addSubview(pinBtn)

            let rmBtn = ActionButton(title: "×") {
                onRemove(cfg)
                NSApp.stopModal()
            }
            rmBtn.frame = NSRect(x: 416, y: 14, width: 32, height: 26)
            row.addSubview(rmBtn)

            if i < shares.count - 1 {
                let sep = NSBox(frame: NSRect(x: 8, y: 0, width: width - 18, height: 1))
                sep.boxType = .separator
                row.addSubview(sep)
            }
            doc.addSubview(row)
        }

        scroll.documentView = doc
        alert.accessoryView = scroll
        alert.runModal()
    }

    @MainActor
    static func showInfo(title: String, message: String, isError: Bool = false) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        alert.alertStyle = isError ? .warning : .informational
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    @MainActor
    static func promptUpdateAvailable(current: String, release: ReleaseInfo) -> UpdatePromptChoice {
        let alert = NSAlert()
        alert.messageText = "Update Available: \(release.name)"
        var details = "Current version: v\(current)\nLatest version: \(release.tagName)"
        if let assetName = release.assetName {
            details += "\nInstaller: \(assetName)"
        }
        let body = release.body.trimmingCharacters(in: .whitespacesAndNewlines)
        if !body.isEmpty {
            let snippet = body.count > 400 ? String(body.prefix(400)) + "..." : body
            details += "\n\n\(snippet)"
        }
        alert.informativeText = details
        if release.downloadURL != nil {
            alert.addButton(withTitle: "Download & Install")
            alert.addButton(withTitle: "Open Releases Page")
            alert.addButton(withTitle: "Later")
            let resp = alert.runModal()
            switch resp {
            case .alertFirstButtonReturn: return .downloadAndInstall
            case .alertSecondButtonReturn: return .openReleasesPage
            default: return .later
            }
        } else {
            alert.addButton(withTitle: "Open Releases Page")
            alert.addButton(withTitle: "Later")
            let resp = alert.runModal()
            return resp == .alertFirstButtonReturn ? .openReleasesPage : .later
        }
    }

    enum UpdatePromptChoice {
        case downloadAndInstall
        case openReleasesPage
        case later
    }
}

private final class PinGenerateHelper: NSButton {
    private weak var field: NSTextField?

    init(title: String, field: NSTextField) {
        self.field = field
        super.init(frame: .zero)
        self.title = title
        self.bezelStyle = .rounded
        self.target = self
        self.action = #selector(onClick)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) not supported")
    }

    @objc private func onClick() {
        field?.stringValue = LanShare.generateSixDigitPin()
    }
}

private final class ActionButton: NSButton {
    private let handler: () -> Void

    init(title: String, handler: @escaping () -> Void) {
        self.handler = handler
        super.init(frame: .zero)
        self.title = title
        self.bezelStyle = .rounded
        self.font = NSFont.systemFont(ofSize: 11)
        self.target = self
        self.action = #selector(onClick)
    }

    required init?(coder: NSCoder) {
        fatalError("init(coder:) not supported")
    }

    @objc private func onClick() {
        handler()
    }
}
