# Rust Explorer

A fast, pure-Rust File Explorer alternative for Windows 11 built directly on Win32, Direct2D/DirectWrite, DWM Mica Alt, and Windows Shell APIs—with no WebView2, HTML/JS, or `tokio`.

## Features

- **Native Windows 11 UI:** Custom Win32 frameless window with DWM Mica Alt backdrop, light/dark theme tokens, Per-Monitor V2 DPI scaling, and hardware-accelerated Direct2D/DirectWrite rendering.
- **Multi-Tab & Multi-Window:** Tab strip with tear-off into new windows and drag-merge back into existing windows, plus navigation history (`Back`, `Forward`, `Up`), breadcrumb dropdowns, and inline address/search/rename editing.
- **Fast Directory Engine:** Packed UTF-8 `DirSnapshot` arena, Windows `CompareStringEx` natural sorting, virtualized viewport (`Details`, `List`, `Tiles`, and `Small`/`Medium`/`Large`/`Extra Large Icons`), background directory scanning, `ReadDirectoryChangesW` live watching, and cancellable recursive search.
- **Full Windows Shell Integration:** `IFileOperation` copy/move/delete/recycle/rename/new folder, OLE clipboard (`CF_HDROP` + cut/copy), OLE drag-and-drop, native Shell context menus, Recycle Bin view/restore/delete/empty, `KnownFolders` navigation pane, and Windows Properties (`Alt+Enter`).
- **Local Network Folder Sharing:** Share any local folder between two `rust-explorer` instances on your LAN via the **Share** command-bar button with per-share **Read-only** / **Read-Write** permissions, optional **6-digit PIN** protection, automatic UDP multicast discovery (`239.255.77.88:45777`) under **Network**, or direct IP connection (`lan://<ip>:45778/<share_id>`).
- **Check for Updates:** Check GitHub Releases directly from the `...` (**More**) menu (`Check for updates...`) or automatically on startup (configurable via `Auto-check for updates`), using native Windows WinHTTP over HTTPS for one-click download, install, and restart.
- **Single-Instance IPC:** Ensures concurrent launches forward paths to the active window over a user-scoped named pipe.

## Installation

Download from [Releases](https://github.com/Kertik-Creative/rust-explorer/releases):

- **Installer (`rust-explorer-setup.exe`):** Installs per-user to `%LOCALAPPDATA%\Programs\Rust Explorer`, adds Start Menu and Desktop shortcuts, registers **Rust Explorer** in Windows Installed Apps (`Add or Remove Programs`) and `App Paths` (`Win+R` -> `rust-explorer`), and includes an uninstaller.
  - Optional flags: `--silent`, `--no-desktop`, `--launch`, `--uninstall`, `--wait-pid <pid>`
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

## macOS Port (`Mac Explorer` v0.3.0)

A native Swift 6 / AppKit port lives in [`macos/`](macos/) (macOS 14.0+), featuring:

- **Native macOS UI:** Multi-tab window with detachable tabs, navigation tree, breadcrumbs, Quick Look, details pane, natural sorting, 7 view modes, and parallel recursive search.
- **LAN Folder Sharing (v0.2.0 parity):** Wire-compatible with Windows `rust-explorer` over UDP multicast discovery (`239.255.77.88:45777`) and TCP framed JSON + binary streams (`45778`), with Read-only / Read-Write permissions, optional 6-digit PIN protection, jailed path security, and manual connect by IP (`lan://<ip>:45778/<share_id>`).
- **In-App Updater (v0.3.0 parity):** HTTPS-only GitHub Releases checker (`...` menu -> `Check for Updates...` and optional startup auto-check) that prefers `Mac Explorer Installer.pkg` (`xar!` verified) or falls back to `mac-explorer-setup` (Mach-O verified).
- **Installers:** Build both `Mac Explorer Installer.pkg` and the standalone `mac-explorer-setup` binary via `macos/installer/build_installer.sh`.

```bash
cd macos
swift run MacExplorerSelfTest
swift build -c release
./package_app.sh
./installer/build_installer.sh
```

## Disclaimer

Built with Google Antigravity (Gemini 4 Hydrogen).

