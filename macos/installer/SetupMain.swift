import AppKit
import Foundation

enum SetupError: LocalizedError {
    case invalidPayload
    case commandFailed(String, Int32, String)
    case missingTargetDirectoryArgument
    case unknownArgument(String)

    var errorDescription: String? {
        switch self {
        case .invalidPayload:
            return "Embedded application payload could not be decoded."
        case .commandFailed(let cmd, let status, let detail):
            return "\(cmd) failed with exit code \(status)\(detail.isEmpty ? "" : ": \(detail)")"
        case .missingTargetDirectoryArgument:
            return "Missing directory path after --target-dir."
        case .unknownArgument(let arg):
            return "Unknown argument: \(arg)"
        }
    }
}

struct SetupOptions {
    enum Mode {
        case gui
        case install
        case uninstall
        case help
    }

    var mode: Mode = .gui
    var silent: Bool = false
    var launchAfterInstall: Bool = false
    var purgeUserData: Bool = false
    var targetDir: URL? = nil
}

@main
struct MacExplorerSetupApp {
    static let appBundleName = "Mac Explorer.app"

    static func main() {
        do {
            let options = try parseArguments(Array(CommandLine.arguments.dropFirst()))
            switch options.mode {
            case .help:
                printUsage()
                exit(0)
            case .install:
                let targetDir = options.targetDir ?? userApplicationsDir()
                let installedURL = try installApp(to: targetDir, launch: options.launchAfterInstall)
                if options.silent {
                    print("Installed \(appBundleName) to \(installedURL.path)")
                } else {
                    showInfoAlert(
                        title: "Mac Explorer Installed",
                        message: "Mac Explorer has been installed to:\n\(installedURL.path)"
                    )
                }
            case .uninstall:
                let removed = try uninstallApp(from: options.targetDir, purgeUserData: options.purgeUserData)
                let summary = removed.isEmpty
                    ? "Mac Explorer was not found in the target location."
                    : "Removed:\n" + removed.map(\.path).joined(separator: "\n")
                if options.silent {
                    print(summary)
                } else {
                    showInfoAlert(title: "Mac Explorer Uninstalled", message: summary)
                }
            case .gui:
                runInteractiveGUI()
            }
        } catch {
            fputs("Error: \(error.localizedDescription)\n", stderr)
            if CommandLine.arguments.dropFirst().isEmpty {
                showErrorAlert(error.localizedDescription)
            }
            exit(1)
        }
    }

    private static func parseArguments(_ args: [String]) throws -> SetupOptions {
        var opts = SetupOptions()
        var idx = 0
        while idx < args.count {
            let arg = args[idx]
            switch arg {
            case "--install":
                opts.mode = .install
            case "--uninstall":
                opts.mode = .uninstall
            case "--silent":
                opts.silent = true
            case "--launch":
                opts.launchAfterInstall = true
            case "--purge":
                opts.purgeUserData = true
            case "--target-dir":
                idx += 1
                guard idx < args.count else {
                    throw SetupError.missingTargetDirectoryArgument
                }
                let expanded = (args[idx] as NSString).expandingTildeInPath
                opts.targetDir = URL(fileURLWithPath: expanded, isDirectory: true).standardizedFileURL
            case "-h", "--help":
                opts.mode = .help
                return opts
            default:
                throw SetupError.unknownArgument(arg)
            }
            idx += 1
        }
        return opts
    }

    private static func printUsage() {
        let usage = """
        Mac Explorer Standalone Setup

        Usage:
          mac-explorer-setup                         Launch interactive GUI installer
          mac-explorer-setup --install [options]     Install Mac Explorer.app
          mac-explorer-setup --uninstall [options]   Uninstall Mac Explorer.app

        Options:
          --target-dir <dir>   Target Applications directory (defaults to ~/Applications)
          --silent             Suppress GUI dialogs and output status to stdout/stderr
          --launch             Launch Mac Explorer after installation
          --purge              With --uninstall, also remove ~/Library/Application Support/MacExplorer and ~/Library/Logs/MacExplorer
          -h, --help           Show this help message
        """
        print(usage)
    }

    private static func systemApplicationsDir() -> URL {
        URL(fileURLWithPath: "/Applications", isDirectory: true)
    }

    private static func userApplicationsDir() -> URL {
        FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent("Applications", isDirectory: true)
    }

    private static func userSupportDirectories() -> [URL] {
        let fm = FileManager.default
        let appSupport = fm.urls(for: .applicationSupportDirectory, in: .userDomainMask).first
            ?? fm.homeDirectoryForCurrentUser.appendingPathComponent("Library/Application Support", isDirectory: true)
        let library = fm.urls(for: .libraryDirectory, in: .userDomainMask).first
            ?? fm.homeDirectoryForCurrentUser.appendingPathComponent("Library", isDirectory: true)
        return [
            appSupport.appendingPathComponent("MacExplorer", isDirectory: true),
            library.appendingPathComponent("Logs/MacExplorer", isDirectory: true)
        ]
    }

    private static func existingInstallations() -> [URL] {
        let candidates = [
            userApplicationsDir().appendingPathComponent(appBundleName, isDirectory: true),
            systemApplicationsDir().appendingPathComponent(appBundleName, isDirectory: true)
        ]
        return candidates.filter { FileManager.default.fileExists(atPath: $0.path) }
    }

    @discardableResult
    private static func runProcess(_ executable: String, arguments: [String]) throws -> String {
        let proc = Process()
        proc.executableURL = URL(fileURLWithPath: executable)
        proc.arguments = arguments

        let pipe = Pipe()
        proc.standardOutput = pipe
        proc.standardError = pipe

        try proc.run()
        let data = pipe.fileHandleForReading.readDataToEndOfFile()
        proc.waitUntilExit()

        let output = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        if proc.terminationStatus != 0 {
            throw SetupError.commandFailed(executable, proc.terminationStatus, output)
        }
        return output
    }

    @discardableResult
    private static func installApp(to targetDir: URL, launch: Bool) throws -> URL {
        guard let tarGzData = Data(base64Encoded: embeddedAppTarGzBase64, options: .ignoreUnknownCharacters) else {
            throw SetupError.invalidPayload
        }

        let fm = FileManager.default
        let stagingDir = fm.temporaryDirectory.appendingPathComponent("MacExplorerSetup-\(UUID().uuidString)", isDirectory: true)
        try fm.createDirectory(at: stagingDir, withIntermediateDirectories: true)
        defer { try? fm.removeItem(at: stagingDir) }

        let archiveURL = stagingDir.appendingPathComponent("MacExplorer.app.tar.gz")
        try tarGzData.write(to: archiveURL, options: .atomic)

        _ = try runProcess("/usr/bin/tar", arguments: ["-xzf", archiveURL.path, "-C", stagingDir.path])

        let extractedApp = stagingDir.appendingPathComponent(appBundleName, isDirectory: true)
        guard fm.fileExists(atPath: extractedApp.path) else {
            throw SetupError.invalidPayload
        }

        try fm.createDirectory(at: targetDir, withIntermediateDirectories: true)
        let destApp = targetDir.appendingPathComponent(appBundleName, isDirectory: true)
        if fm.fileExists(atPath: destApp.path) {
            try fm.removeItem(at: destApp)
        }
        try fm.moveItem(at: extractedApp, to: destApp)

        _ = try? runProcess("/usr/bin/xattr", arguments: ["-dr", "com.apple.quarantine", destApp.path])
        _ = try runProcess("/usr/bin/codesign", arguments: ["--force", "--deep", "--sign", "-", destApp.path])
        _ = try runProcess("/usr/bin/codesign", arguments: ["--verify", "--deep", "--strict", destApp.path])

        if launch {
            _ = try runProcess("/usr/bin/open", arguments: [destApp.path])
        }

        return destApp
    }

    private static func uninstallApp(from targetDir: URL?, purgeUserData: Bool) throws -> [URL] {
        let fm = FileManager.default
        var candidates: [URL]
        if let dir = targetDir {
            candidates = [dir.appendingPathComponent(appBundleName, isDirectory: true)]
        } else {
            candidates = [
                userApplicationsDir().appendingPathComponent(appBundleName, isDirectory: true),
                systemApplicationsDir().appendingPathComponent(appBundleName, isDirectory: true)
            ]
        }

        if purgeUserData {
            candidates.append(contentsOf: userSupportDirectories())
        }

        var removed: [URL] = []
        for url in candidates where fm.fileExists(atPath: url.path) {
            try fm.removeItem(at: url)
            removed.append(url)
        }
        return removed
    }

    // MARK: - Interactive NSAlert GUI

    private static func prepareAppForGUI() {
        let app = NSApplication.shared
        app.setActivationPolicy(.accessory)
        app.activate(ignoringOtherApps: true)
    }

    private static func runInteractiveGUI() {
        prepareAppForGUI()

        let existing = existingInstallations()
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = "Mac Explorer Setup"

        var infoLines = [
            "Native macOS file manager with multi-tab browsing, parallel search, and built-in Bug Reporter."
        ]
        if existing.isEmpty {
            infoLines.append("\nDestination: ~/Applications/Mac Explorer.app\nStatus: Not currently installed.")
        } else {
            infoLines.append("\nCurrently installed at:\n" + existing.map(\.path).joined(separator: "\n"))
        }
        alert.informativeText = infoLines.joined(separator: "\n")

        let locationPopup = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 340, height: 26), pullsDown: false)
        let userApps = userApplicationsDir()
        let sysApps = systemApplicationsDir()
        let sysWritable = FileManager.default.isWritableFile(atPath: sysApps.path)

        locationPopup.addItem(withTitle: "~/Applications/Mac Explorer.app (Current User)")
        if sysWritable {
            locationPopup.addItem(withTitle: "/Applications/Mac Explorer.app (All Users)")
        }
        locationPopup.selectItem(at: 0)

        let purgeCheck = NSButton(checkboxWithTitle: "Remove config & logs when uninstalling", target: nil, action: nil)
        purgeCheck.state = .off

        let accessory = NSView(frame: NSRect(x: 0, y: 0, width: 340, height: 74))
        let locLabel = NSTextField(labelWithString: "Install Destination:")
        locLabel.font = .systemFont(ofSize: 12, weight: .medium)
        locLabel.frame = NSRect(x: 0, y: 54, width: 340, height: 16)
        locationPopup.frame = NSRect(x: 0, y: 26, width: 340, height: 24)
        purgeCheck.frame = NSRect(x: 0, y: 0, width: 340, height: 20)
        accessory.addSubview(locLabel)
        accessory.addSubview(locationPopup)
        accessory.addSubview(purgeCheck)
        alert.accessoryView = accessory

        alert.addButton(withTitle: existing.isEmpty ? "Install" : "Reinstall / Update")
        alert.addButton(withTitle: "Launch")
        alert.addButton(withTitle: "Uninstall")
        alert.addButton(withTitle: "Cancel")
        if existing.isEmpty, alert.buttons.count > 1 {
            alert.buttons[1].isEnabled = false
        }

        let response = alert.runModal()
        switch response {
        case .alertFirstButtonReturn:
            let selectedDir = (locationPopup.indexOfSelectedItem == 1 && sysWritable) ? sysApps : userApps
            do {
                let installedURL = try installApp(to: selectedDir, launch: false)
                let doneAlert = NSAlert()
                doneAlert.alertStyle = .informational
                doneAlert.messageText = "Installation Complete"
                doneAlert.informativeText = "Mac Explorer was installed to:\n\(installedURL.path)"
                doneAlert.addButton(withTitle: "Launch Mac Explorer")
                doneAlert.addButton(withTitle: "Done")
                if doneAlert.runModal() == .alertFirstButtonReturn {
                    _ = try? runProcess("/usr/bin/open", arguments: [installedURL.path])
                }
            } catch {
                showErrorAlert("Installation failed: \(error.localizedDescription)")
                exit(1)
            }
        case .alertSecondButtonReturn:
            if let appURL = existing.first {
                do {
                    _ = try runProcess("/usr/bin/open", arguments: [appURL.path])
                } catch {
                    showErrorAlert("Failed to launch Mac Explorer: \(error.localizedDescription)")
                    exit(1)
                }
            }
        case .alertThirdButtonReturn:
            do {
                let purge = (purgeCheck.state == .on)
                let removed = try uninstallApp(from: nil, purgeUserData: purge)
                let msg = removed.isEmpty
                    ? "Mac Explorer was not found in ~/Applications or /Applications."
                    : "Removed:\n" + removed.map(\.path).joined(separator: "\n")
                showInfoAlert(title: "Uninstall Complete", message: msg)
            } catch {
                showErrorAlert("Uninstall failed: \(error.localizedDescription)")
                exit(1)
            }
        default:
            break
        }
    }

    private static func showInfoAlert(title: String, message: String) {
        prepareAppForGUI()
        let alert = NSAlert()
        alert.alertStyle = .informational
        alert.messageText = title
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }

    private static func showErrorAlert(_ message: String) {
        prepareAppForGUI()
        let alert = NSAlert()
        alert.alertStyle = .critical
        alert.messageText = "Mac Explorer Setup Error"
        alert.informativeText = message
        alert.addButton(withTitle: "OK")
        alert.runModal()
    }
}
