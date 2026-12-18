# Rust Explorer

A fast, native File Explorer alternative for **Windows 11** (pure Rust on Win32, Direct2D/DirectWrite, DWM Mica Alt, and Windows Shell APIs) and **macOS 14+** (native Swift/AppKit under `macos/`)—with no WebView2, HTML/JS, or Electron.

## Features

- **Native Windows 11 UI:** Custom Win32 frameless window with DWM Mica Alt backdrop, light/dark theme tokens, Per-Monitor V2 DPI scaling, and hardware-accelerated Direct2D/DirectWrite rendering.
- **Multi-Tab & Multi-Window:** Tab strip with tear-off into new windows and drag-merge back into existing windows, plus navigation history (`Back`, `Forward`, `Up`), breadcrumb dropdowns, and inline address/search/rename editing.
- **Fast Directory Engine:** Packed UTF-8 `DirSnapshot` arena, Windows `CompareStringEx` natural sorting, virtualized viewport (`Details`, `List`, `Tiles`, and `Small`/`Medium`/`Large`/`Extra Large Icons`), background directory scanning, `ReadDirectoryChangesW` live watching, and cancellable recursive search.
- **Full Windows Shell Integration:** `IFileOperation` copy/move/delete/recycle/rename/new folder, OLE clipboard (`CF_HDROP` + cut/copy), OLE drag-and-drop, native Shell context menus, Recycle Bin view/restore/delete/empty, `KnownFolders` navigation pane, and Windows Properties (`Alt+Enter`).
- **Single-Instance IPC:** Ensures concurrent launches forward paths to the active window over a user-scoped named pipe.

## Installation

Download from [Releases](https://github.com/Kertik-Creative/rust-explorer/releases):

- **Installer (`rust-explorer-setup.exe`):** Installs per-user to `%LOCALAPPDATA%\Programs\Rust Explorer`, adds Start Menu and Desktop shortcuts, registers **Rust Explorer** in Windows Installed Apps (`Add or Remove Programs`) and `App Paths` (`Win+R` -> `rust-explorer`), and includes an uninstaller.
  - Optional flags: `--silent`, `--no-desktop`, `--launch`, `--uninstall`
- **Portable (`rust-explorer.exe`):** Standalone executable.

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Ctrl+T` / `Ctrl+W` | New tab / Close tab |
| `Ctrl+N` / `Ctrl+Shift+N` | New window / New folder |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / Previous tab |
| `Ctrl+L` / `Alt+D` | Focus address bar |
| `Ctrl+F` / `Ctrl+E` | Focus search box |
| `Alt+Left` / `Alt+Right` / `Alt+Up` | Back / Forward / Up |
| `Alt+Shift+P` | Toggle details pane |
| `Alt+Enter` | Item or folder properties |
| `F2` / `F5` | Rename / Refresh |
| `Delete` / `Shift+Delete` | Recycle / Permanent delete |

## Building from Source

Requires Windows 11 with the MSVC C++ Build Tools and Rust (`x86_64-pc-windows-msvc`):

```powershell
# Run tests
cargo test --release

# Build the application binary
cargo build --release --bin rust-explorer

# Build the self-extracting Windows installer (requires rust-explorer.exe built above)
cargo build --release --features installer --bin rust-explorer-setup
```

## macOS Version (`macos/`)

A native Swift/AppKit port (**Mac Explorer**) targeting macOS 14+ lives under `macos/`:

- **Native macOS UI:** Transparent titlebar tab strip with drag reorder & tear-off into new windows, breadcrumb navigation bar with sibling dropdowns & `Tab` autocomplete, command bar, resizable sidebar (Quick Access, volumes with capacity bars, Trash), Home / This Mac overview, and toggleable Details pane (`⌥⇧P`).
- **Fast Core & Finder Integration:** Virtualized 7-mode viewport (`Details`, `List`, `Tiles`, `Small`/`Medium`/`Large`/`Extra Large Icons`), `QLThumbnailGenerator` async thumbnails, Quick Look (`QLPreviewPanel`), Finder drag-and-drop, natural sorting, multi-threaded recursive search (`ext:`, `kind:`, `size:`), `FSEvents` live directory watching, and single-instance Unix socket IPC.
- **Built-in Bug Reporter (`⌘⌥B` / Help → Report a Bug…):** Thread-safe diagnostic ring buffer, uncaught exception crash capture (`~/Library/Logs/MacExplorer/last-crash.txt`), automatic home-path redaction, Markdown export, and GitHub issue pre-fill.
- **Download:** Grab `Mac.Explorer.Installer.pkg` or `mac-explorer-setup` from [Releases](https://github.com/Kertik-Creative/rust-explorer/releases) (unsigned ad-hoc builds; if Gatekeeper warns on download, use **System Settings → Privacy & Security → Open Anyway** or `xattr -dr com.apple.quarantine <file>`).

### Building & Testing on macOS

```zsh
cd macos
swift run MacExplorerSelfTest
./package_app.sh
./installer/build_installer.sh
```

## Disclaimer

Built with Google Antigravity (Gemini 4 Hydrogen).

