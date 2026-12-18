import AppKit
import MacExplorerCore
import UniformTypeIdentifiers

final class BugReporterWindowController: NSWindowController, NSWindowDelegate {
    private let categoryPopup = NSPopUpButton(frame: .zero, pullsDown: false)
    private let summaryField = NSTextField()
    private let descriptionScrollView = NSScrollView()
    private let descriptionTextView = NSTextView()
    private let includeDiagnosticsCheckbox: NSButton
    private let includeLogsCheckbox: NSButton
    private let previewScrollView = NSScrollView()
    private let previewTextView = NSTextView()
    private let statusLabel = NSTextField(labelWithString: "")
    private let copyButton = NSButton()
    private let saveButton = NSButton()
    private let githubButton = NSButton()

    private var stateSummary: BugReportStateSummary
    private var capturedLogs: [String]
    private var statusClearWorkItem: DispatchWorkItem?

    init(stateSummary: BugReportStateSummary, logs: [String]) {
        self.stateSummary = stateSummary
        self.capturedLogs = logs
        self.includeDiagnosticsCheckbox = NSButton(
            checkboxWithTitle: "Include system & app diagnostics",
            target: nil,
            action: nil
        )
        self.includeLogsCheckbox = NSButton(
            checkboxWithTitle: "Include recent logs",
            target: nil,
            action: nil
        )

        let window = NSWindow(
            contentRect: NSRect(x: 0, y: 0, width: 560, height: 540),
            styleMask: [.titled, .closable, .miniaturizable, .resizable],
            backing: .buffered,
            defer: false
        )
        window.title = "Report a Bug — Mac Explorer"
        window.minSize = NSSize(width: 480, height: 440)
        window.isReleasedWhenClosed = false
        window.center()

        super.init(window: window)
        window.delegate = self

        setupUI()
        refreshPreview()
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        fatalError("init(coder:) has not been implemented")
    }

    func updateContext(stateSummary: BugReportStateSummary, logs: [String]) {
        self.stateSummary = stateSummary
        self.capturedLogs = logs
        refreshPreview()
    }

    // MARK: - UI Construction

    private func setupUI() {
        guard let contentView = window?.contentView else { return }

        let categoryLabel = makeFieldLabel("Category:")
        categoryPopup.translatesAutoresizingMaskIntoConstraints = false
        for cat in BugReportCategory.allCases {
            categoryPopup.addItem(withTitle: cat.rawValue)
        }
        categoryPopup.selectItem(withTitle: BugReportCategory.bug.rawValue)

        let summaryLabel = makeFieldLabel("Summary:")
        summaryField.translatesAutoresizingMaskIntoConstraints = false
        summaryField.placeholderString = "Brief one-line summary of the issue"
        summaryField.font = .systemFont(ofSize: 13)

        let descLabel = makeFieldLabel("Description / Steps to Reproduce:")
        configureTextView(
            descriptionTextView,
            in: descriptionScrollView,
            editable: true,
            font: .systemFont(ofSize: 13),
            backgroundColor: .textBackgroundColor
        )

        includeDiagnosticsCheckbox.translatesAutoresizingMaskIntoConstraints = false
        includeDiagnosticsCheckbox.state = .on
        includeDiagnosticsCheckbox.target = self
        includeDiagnosticsCheckbox.action = #selector(onOptionToggled)

        includeLogsCheckbox.translatesAutoresizingMaskIntoConstraints = false
        includeLogsCheckbox.state = .on
        includeLogsCheckbox.target = self
        includeLogsCheckbox.action = #selector(onOptionToggled)

        let previewLabel = makeFieldLabel("Diagnostics Preview:")
        configureTextView(
            previewTextView,
            in: previewScrollView,
            editable: false,
            font: .monospacedSystemFont(ofSize: 11, weight: .regular),
            backgroundColor: .controlBackgroundColor
        )

        statusLabel.translatesAutoresizingMaskIntoConstraints = false
        statusLabel.font = .systemFont(ofSize: 11)
        statusLabel.textColor = .secondaryLabelColor
        statusLabel.lineBreakMode = .byTruncatingMiddle

        copyButton.translatesAutoresizingMaskIntoConstraints = false
        copyButton.title = "Copy Report"
        copyButton.bezelStyle = .rounded
        copyButton.target = self
        copyButton.action = #selector(onCopyReport)

        saveButton.translatesAutoresizingMaskIntoConstraints = false
        saveButton.title = "Save Report..."
        saveButton.bezelStyle = .rounded
        saveButton.target = self
        saveButton.action = #selector(onSaveReport)

        githubButton.translatesAutoresizingMaskIntoConstraints = false
        githubButton.title = "Open GitHub Issue"
        githubButton.bezelStyle = .rounded
        githubButton.keyEquivalent = "\r"
        githubButton.target = self
        githubButton.action = #selector(onOpenGitHubIssue)

        let checksRow = NSStackView(views: [includeDiagnosticsCheckbox, includeLogsCheckbox])
        checksRow.translatesAutoresizingMaskIntoConstraints = false
        checksRow.orientation = .horizontal
        checksRow.spacing = 18
        checksRow.alignment = .centerY

        let buttonsRow = NSStackView(views: [statusLabel, NSView(), copyButton, saveButton, githubButton])
        buttonsRow.translatesAutoresizingMaskIntoConstraints = false
        buttonsRow.orientation = .horizontal
        buttonsRow.spacing = 8
        buttonsRow.alignment = .centerY

        for v in [
            categoryLabel, categoryPopup,
            summaryLabel, summaryField,
            descLabel, descriptionScrollView,
            checksRow,
            previewLabel, previewScrollView,
            buttonsRow
        ] {
            contentView.addSubview(v)
        }

        let equalHeight = descriptionScrollView.heightAnchor.constraint(equalTo: previewScrollView.heightAnchor)
        equalHeight.priority = .defaultLow

        NSLayoutConstraint.activate([
            categoryLabel.topAnchor.constraint(equalTo: contentView.topAnchor, constant: 18),
            categoryLabel.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            categoryLabel.widthAnchor.constraint(equalToConstant: 70),

            categoryPopup.centerYAnchor.constraint(equalTo: categoryLabel.centerYAnchor),
            categoryPopup.leadingAnchor.constraint(equalTo: categoryLabel.trailingAnchor, constant: 8),
            categoryPopup.widthAnchor.constraint(greaterThanOrEqualToConstant: 180),

            summaryLabel.topAnchor.constraint(equalTo: categoryLabel.bottomAnchor, constant: 14),
            summaryLabel.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            summaryLabel.widthAnchor.constraint(equalToConstant: 70),

            summaryField.centerYAnchor.constraint(equalTo: summaryLabel.centerYAnchor),
            summaryField.leadingAnchor.constraint(equalTo: summaryLabel.trailingAnchor, constant: 8),
            summaryField.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),

            descLabel.topAnchor.constraint(equalTo: summaryField.bottomAnchor, constant: 14),
            descLabel.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            descLabel.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),

            descriptionScrollView.topAnchor.constraint(equalTo: descLabel.bottomAnchor, constant: 6),
            descriptionScrollView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            descriptionScrollView.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            descriptionScrollView.heightAnchor.constraint(greaterThanOrEqualToConstant: 100),

            checksRow.topAnchor.constraint(equalTo: descriptionScrollView.bottomAnchor, constant: 10),
            checksRow.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            checksRow.trailingAnchor.constraint(lessThanOrEqualTo: contentView.trailingAnchor, constant: -20),

            previewLabel.topAnchor.constraint(equalTo: checksRow.bottomAnchor, constant: 12),
            previewLabel.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            previewLabel.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),

            previewScrollView.topAnchor.constraint(equalTo: previewLabel.bottomAnchor, constant: 6),
            previewScrollView.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            previewScrollView.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            previewScrollView.heightAnchor.constraint(greaterThanOrEqualToConstant: 120),
            equalHeight,

            buttonsRow.topAnchor.constraint(equalTo: previewScrollView.bottomAnchor, constant: 14),
            buttonsRow.leadingAnchor.constraint(equalTo: contentView.leadingAnchor, constant: 20),
            buttonsRow.trailingAnchor.constraint(equalTo: contentView.trailingAnchor, constant: -20),
            buttonsRow.bottomAnchor.constraint(equalTo: contentView.bottomAnchor, constant: -16)
        ])

        summaryField.nextKeyView = descriptionTextView
        window?.initialFirstResponder = summaryField
    }

    private func makeFieldLabel(_ text: String) -> NSTextField {
        let label = NSTextField(labelWithString: text)
        label.translatesAutoresizingMaskIntoConstraints = false
        label.font = .systemFont(ofSize: 12.5, weight: .medium)
        label.textColor = .labelColor
        return label
    }

    private func configureTextView(
        _ textView: NSTextView,
        in scrollView: NSScrollView,
        editable: Bool,
        font: NSFont,
        backgroundColor: NSColor
    ) {
        scrollView.translatesAutoresizingMaskIntoConstraints = false
        scrollView.hasVerticalScroller = true
        scrollView.hasHorizontalScroller = false
        scrollView.autohidesScrollers = true
        scrollView.borderType = .bezelBorder

        textView.isEditable = editable
        textView.isSelectable = true
        textView.isRichText = false
        textView.allowsUndo = editable
        textView.isAutomaticQuoteSubstitutionEnabled = false
        textView.isAutomaticDashSubstitutionEnabled = false
        textView.drawsBackground = true
        textView.backgroundColor = backgroundColor
        textView.textColor = .textColor
        textView.font = font
        textView.textContainerInset = NSSize(width: 6, height: 6)
        textView.isVerticallyResizable = true
        textView.isHorizontallyResizable = false
        textView.autoresizingMask = [.width]
        textView.minSize = NSSize(width: 0, height: 0)
        textView.maxSize = NSSize(width: CGFloat.greatestFiniteMagnitude, height: CGFloat.greatestFiniteMagnitude)
        textView.textContainer?.containerSize = NSSize(width: 0, height: CGFloat.greatestFiniteMagnitude)
        textView.textContainer?.widthTracksTextView = true

        scrollView.documentView = textView
    }

    // MARK: - Report Generation & Actions

    private var selectedCategory: BugReportCategory {
        guard let title = categoryPopup.selectedItem?.title,
              let cat = BugReportCategory(rawValue: title) else {
            return .bug
        }
        return cat
    }

    private var includeDiagnostics: Bool {
        includeDiagnosticsCheckbox.state == .on
    }

    private var includeLogs: Bool {
        includeLogsCheckbox.state == .on
    }

    private func refreshPreview() {
        previewTextView.string = BugReportBuilder.formatDiagnosticsPreview(
            includeDiagnostics: includeDiagnostics,
            includeLogs: includeLogs,
            stateSummary: stateSummary,
            logs: capturedLogs
        )
    }

    private func buildMarkdownReport() -> String {
        BugReportBuilder.formatMarkdownReport(
            title: summaryField.stringValue,
            category: selectedCategory,
            description: descriptionTextView.string,
            includeDiagnostics: includeDiagnostics,
            includeLogs: includeLogs,
            stateSummary: stateSummary,
            logs: capturedLogs
        )
    }

    private func showTransientStatus(_ message: String) {
        statusClearWorkItem?.cancel()
        statusLabel.stringValue = message
        let work = DispatchWorkItem { [weak self] in
            self?.statusLabel.stringValue = ""
        }
        statusClearWorkItem = work
        DispatchQueue.main.asyncAfter(deadline: .now() + 2.5, execute: work)
    }

    @objc private func onOptionToggled() {
        refreshPreview()
    }

    @objc private func onCopyReport() {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(buildMarkdownReport(), forType: .string)
        showTransientStatus("Copied report to clipboard")
    }

    @objc private func onSaveReport() {
        guard let win = window else { return }
        let panel = NSSavePanel()
        panel.title = "Save Bug Report"
        panel.nameFieldStringValue = BugReportBuilder.suggestedFilename()
        panel.allowedContentTypes = [UTType(filenameExtension: "md") ?? .plainText]
        panel.canCreateDirectories = true
        let logsDir = BugReportBuilder.logsDirectory()
        if FileManager.default.fileExists(atPath: logsDir.path) {
            panel.directoryURL = logsDir
        }

        panel.beginSheetModal(for: win) { [weak self] response in
            guard response == .OK, let url = panel.url, let self = self else { return }
            do {
                try self.buildMarkdownReport().write(to: url, atomically: true, encoding: .utf8)
                self.showTransientStatus("Saved to \(url.lastPathComponent)")
            } catch {
                DiagnosticLog.shared.record("Failed to save bug report to '\(url.path)': \(error.localizedDescription)")
                let alert = NSAlert()
                alert.messageText = "Could Not Save Report"
                alert.informativeText = error.localizedDescription
                alert.alertStyle = .warning
                alert.beginSheetModal(for: win, completionHandler: nil)
            }
        }
    }

    @objc private func onOpenGitHubIssue() {
        let cat = selectedCategory
        let summary = summaryField.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let issueTitle = summary.isEmpty ? "[\(cat.rawValue)] Bug report" : "[\(cat.rawValue)] \(summary)"
        let body = buildMarkdownReport()
        if let url = BugReportBuilder.githubIssueURL(title: issueTitle, body: body) {
            NSWorkspace.shared.open(url)
        }
    }
}
