# Windows 11 File Explorer Alternative in Rust — Design Specification

## 1. Intent & Why

Build a drop-in Windows 11 File Explorer alternative in pure Rust (`rust-explorer`) that matches the visual appearance, layout, typography, materials, and shell behavior of Windows 11 File Explorer (`24H2`/`25H2`), while eliminating Explorer's sluggishness on large directories, tab switches, and searches through aggressive systems-level optimization.

## 2. Goals, Non-Goals & Anti-Goals

### Goals
- **Visual Parity with Windows 11 File Explorer:**
  - Native Mica Alt (`DWMSBT_TABBEDWINDOW`) backdrop with rounded corners, custom client-area titlebar tab strip, native Snap Layouts support on the maximize caption button, and automatic Windows Light/Dark theme + system accent color synchronization.
  - Exact 4-tier chrome: Titlebar Tab Strip → Navigation & Breadcrumb/Search Bar → Command Bar → Split Workspace (Navigation Pane + Virtualized File View + Optional Details/Preview Pane) + Status Bar.
  - Authentic Windows typography (`Segoe UI Variable Text` / `Display`) and glyphs (`Segoe Fluent Icons`).
- **Maximum Performance ("Most Optimized"):**
  - Single-binary pure Rust + `windows` crate (`windows-rs`) with zero WebView, Electron, or cross-platform widget runtime overhead.
  - Fast NTFS/directory enumeration via Win32 `FindFirstFileExW` (`FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`).
  - Packed memory layout (`DirSnapshot` with contiguous string arena) to minimize heap allocations and cache misses when sorting/filtering 100k+ entries.
  - Strict O(visible) UI virtualization rendered with Direct2D + DirectWrite at monitor refresh rate.
  - Non-blocking background thread pools for directory scanning, recursive search, `IShellItemImageFactory` thumbnail/icon extraction, and `ReadDirectoryChangesW` live watching.
- **Native Windows Shell Interoperability:**
  - Real Windows file icons and media/document thumbnails.
  - Native right-click context menu (`IContextMenu` / `IContextMenu2` / `IContextMenu3`) so third-party shell extensions (e.g., 7-Zip, editors, Properties) work seamlessly.
  - Standard Windows clipboard (`CF_HDROP` + `Preferred DropEffect`) and `IFileOperation` for Copy/Cut/Paste/Move/Rename/Recycle Bin/Permanent Delete, plus `ShellExecuteExW` for launching files.
  - OLE Drag-and-Drop (`IDropTarget` / `IDropSource`) interoperability with Explorer and other Windows apps.

### Non-Goals
- Cross-platform support (Linux/macOS) — this is strictly Windows 11 (`x86_64-pc-windows-msvc`).
- Hosting arbitrary legacy Explorer namespace extensions (`IShellView` / Control Panel applets / virtual phone MTP views) or browsing archives inline: `Network` and archive files (`.zip`/`.7z`/`.tar`) hand off cleanly to Windows / default associations via `ShellExecuteExW`.
- Cloud Files (`cfapi`) sync-status badge overlays (detected `%OneDrive%` is surfaced as a standard local directory shortcut).
- Hosting third-party interactive COM `IPreviewHandler` child windows (`Alt+P`) — the right panel is a fast Direct2D Details Pane (`Alt+Shift+P`).
- Full-text file content indexing / Windows Search (`WSearch`) integration.
- Replacing `explorer.exe` as the Windows desktop/taskbar shell process (`Win+E` registry hijacking is out of scope; user launches `rust-explorer.exe` as a standalone app).

### Anti-Goals
- Rendering via WebView2/HTML/JS or sluggish non-virtualized DOM/widget trees.
- Blocking the Win32 message loop (`WndProc`) on filesystem I/O, icon extraction, or search.
- Re-implementing Windows file copy/recycle semantics with naive `std::fs` calls that bypass Recycle Bin, progress/conflict handling, or Explorer clipboard interoperability.

## 3. Constraints & Target Environment

- **OS:** Windows 11 (`10.0.26300.0` / Windows SDK `10.0.26100.0`), DPI-aware (`PMv2` Per-Monitor V2 DPI scaling).
- **Toolchain:** Rust `1.100.1+` (`stable-x86_64-pc-windows-msvc`), MSVC linker & Windows SDK already present.
- **Primary Dependencies:**
  - `windows` crate (Win32 UI, DWM, Direct2D, DirectWrite, WIC, Shell/COM, Storage/Filesystem, Threading)
  - `windows-core` / `windows-implement` / `windows-numerics` (COM implementation for `IDropTarget` / `IDropSource` / `IContextMenu` forwarding)
  - Minimal zero-bloat crates only where strictly needed (e.g., `crossbeam-channel` or `std::sync::mpsc`, `lru` or compact custom LRU, `parking_lot` optional). Avoid heavy async runtimes (`tokio`) — custom dedicated OS worker threads + Win32 `PostMessageW` wakeup are lighter and deterministic.

## 4. Approach Considered & Chosen

1. **Chosen — Pure Native Win32 + Direct2D/DirectWrite + Windows Shell (`windows-rs`):**
   - Full control over DWM Mica Alt, Snap Layouts, DPI scaling, GPU-accelerated Direct2D rendering, ClearType text via DirectWrite, and direct zero-copy Win32/COM shell integration. Smallest binary, lowest RAM (~10–25 MB idle), fastest cold start.
2. **Rejected — Rust Core + WebView2 Fluent UI (`wry`):**
   - Easier HTML/CSS styling, but adds WebView2 multi-process memory overhead (~60–100+ MB) and IPC friction for native `IContextMenu` / drag-drop / 100k-row virtualization.
3. **Rejected — Cross-Platform Rust GPU GUI (`iced` / `egui`):**
   - Harder to match Windows 11 ClearType text, DWM Mica Alt, native scrollbars, and shell integration without fighting the framework.

## 5. System Architecture & UI Design

### 5.1 Window Frame & Theme Engine (`src/ui/window.rs`, `src/ui/theme.rs`)
- **Custom Titlebar with Native Behavior:**
  - `WM_NCCALCSIZE` removes standard titlebar while preserving `WS_THICKFRAME` resize margins and window shadow.
  - `DwmExtendFrameIntoClientArea` (`-1` margins) + `DWMWA_SYSTEMBACKDROP_TYPE = DWMSBT_TABBEDWINDOW` (Mica Alt) + `DWMWA_USE_IMMERSIVE_DARK_MODE` + `DWMWA_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND`.
  - `WM_NCHITTEST` accurately maps 8px resize borders, `HTCAPTION` for empty tab-strip space, `HTMAXBUTTON` over the maximize button (enabling Windows 11 Snap Layouts flyout), and `HTCLIENT` over interactive tabs/buttons.
- **Dynamic Theme Tokens:**
  - Reads `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize\AppsUseLightTheme` and DWM accent color on startup and `WM_SETTINGCHANGE` / `WM_DWMCOLORIZATIONCOLORCHANGED`.
  - Exact Windows 11 palette tokens for Light & Dark modes: Mica Alt titlebar layer, layered content surfaces (`#FFFFFF` / `#202020` viewport, `#F7F7F7` / `#2C2C2C` command bar, `#E5E5E5` / `#383838` 1px hairlines), pill hover/selection tints, and accent focus rings.

### 5.2 Chrome & Workspace Layout (`src/ui/layout.rs`, `src/ui/renderer.rs`)
1. **Tab Strip (40 DIP):**
   - App icon, horizontal tab pills (folder icon, title, close button `×`, active tab connected seamlessly to the Command Bar surface), `+` new tab button, draggable window area, and Windows 11 caption buttons (`─`, `☐`/`❐`, `✕` with red hover).
   - **Single-process, multi-window orchestration:** All open windows share one process, one Direct2D/WIC factory, and one shared icon/thumbnail cache. A named-pipe single-instance IPC listener routes `rust-explorer.exe [path]` invocations into a new tab in the active window (or opens a new window if none exists).
   - Shortcuts: `Ctrl+T` new tab, `Ctrl+W` close tab, `Ctrl+Tab` / `Ctrl+Shift+Tab` cycle tabs, middle-click close, drag tab reordering and tear-off/merge between windows.
2. **Navigation & Address/Search Bar (48 DIP):**
   - Back (`←`), Forward (`→`), History dropdown (`⌄`), Up (`↑`), Refresh (`↻`).
   - Breadcrumb Address Bar: Drive/folder icon + clickable path segments + `>` chevron buttons (clicking a chevron opens a popup menu of sibling subfolders). Clicking blank bar area or pressing `Ctrl+L` / `Alt+D` switches to an inline text input with path autocomplete and `Enter` navigation.
   - Search Box (`Ctrl+F` / `Ctrl+E`): Live filter + incremental recursive background search across the current directory tree; supports case-insensitive substring, `*`/`?` glob wildcards, and fast in-memory metadata prefixes (`ext:`, `size:>10MB`, `kind:folder`); shows a subtle progress bar inside the address/search bar while searching.
3. **Command Bar (48 DIP):**
   - `+ New` (dropdown: New Folder, New Text Document), Cut (`Ctrl+X`), Copy (`Ctrl+C`), Paste (`Ctrl+V`), Rename (`F2`), Copy Path (`Ctrl+Shift+C`), Delete (`Del` / `Shift+Del`).
   - `Sort` dropdown (`Name`, `Date modified`, `Type`, `Size`, `Ascending`/`Descending`).
   - `View` dropdown (`Extra large icons`, `Large icons`, `Medium icons`, `Small icons`, `List`, `Details`, `Tiles`, plus `Details pane` toggle).
   - `...` More menu (`Select all`, `Invert selection`, `Show hidden files`, `Show file extensions`, `Open in Terminal`).
4. **Main Split View:**
   - **Navigation Pane (resizable, default 220 DIP):**
     - Collapsible sections: `Home`, `Quick access` (Desktop, Downloads, Documents, Pictures, Music, Videos + app-pinned items), `OneDrive` (detected `%OneDrive%` as a plain local directory shortcut), `This PC` (fixed/removable/network drives with drive letter, label, and Win11 blue/red usage bar), `Recycle Bin` (focused in-app view via `FOLDERID_RecycleBinFolder` supporting `Name`, `Original Location`, `Date Deleted`, `Size`, `Restore`, and `Empty Recycle Bin`), and `Network` (hands off to Windows `shell:NetworkPlacesFolder` via `ShellExecuteExW`).
     - Lazy child folder tree expansion with chevrons.
   - **Content Viewport (flexible width):**
     - **Home Page:** Quick Access folder cards, Favorites, and Drives overview with capacity bars (when navigated to `Home`).
     - **Details View:** Sticky resizable/sortable column headers (`Name`, `Date modified`, `Type`, `Size` — plus `Original Location` and `Date Deleted` in Recycle Bin), virtualized rows (28 DIP height, 4px rounded hover/selection pills), keyboard navigation (`Up`/`Down`/`Home`/`End`/`PgUp`/`PgDn`), type-ahead selection, rubberband marquee selection, `Shift`/`Ctrl` multi-select, inline `F2` rename edit box.
     - **Icon / Tile / List Views:** Virtualized grid layouts (`Extra Large 256px`, `Large 96px`, `Medium 48px`, `Small 16px`, `List`, `Tiles`) with asynchronous Shell thumbnails and icons.
   - **Optional Right Details Pane (resizable, default 280 DIP, toggled via `Alt+Shift+P` or Command Bar):**
     - Pure Direct2D metadata panel showing large icon/thumbnail preview + filename, type, size, created/modified timestamps, and file attributes (no `IPreviewHandler` COM hosting).
5. **Status Bar (26 DIP):**
   - Left: Total items count, selected items count, and combined selected byte size.
   - Right: Quick toggle buttons for `Details` and `Large icons` views.

### 5.3 High-Performance Core & Shell Engine (`src/core/`, `src/shell/`)
- **Packed `DirSnapshot` Arena (`src/core/snapshot.rs`):**
  - All entry names and extensions stored in a single contiguous `Vec<u16>` (or UTF-8/UTF-16 dual slab) indexed by `(offset, len)`, reducing per-file heap allocations from ~4 per file to 0 during enumeration.
  - `FileEntry` compact struct (~48–64 bytes): name slice, extension slice, size (`u64`), `modified_ft` (`u64`), `created_ft` (`u64`), `attributes` (`u32`), `icon_index` (`i32`), flags (is_dir, is_hidden, is_system).
  - Natural sorting (`StrCmpLogicalW` semantics implemented cleanly in pure Rust for zero COM/FFI overhead inside `sort_unstable_by`), folders-first toggle, cached sort order permutation `Vec<u32>` so re-sorting or filtering never clones `FileEntry` structs.
- **Fast Enumeration & Search (`src/core/scanner.rs`, `src/core/search.rs`):**
  - `FindFirstFileExW` with `FindExInfoBasic` + `FIND_FIRST_EX_LARGE_FETCH`.
  - Monotonic `u64` generation IDs per tab; workers abort immediately when superseded.
  - Recursive search uses a bounded multi-threaded work-stealing queue streaming batches back to the UI via `PostMessageW` every ~30ms so results appear instantaneously.
- **Icon & Thumbnail Pipeline (`src/shell/icons.rs`):**
  - Two-tier cache:
    1. **System Icon Cache:** Keyed by `(sys_icon_index, size_bucket)` via `SHGetFileInfoW(..., SHGFI_SYSICONINDEX)` + `SHGetImageList` (`SHIL_EXTRALARGE` / `SHIL_JUMBO`) -> D2D `ID2D1Bitmap` atlas/cache. One bitmap shared by all files of the same type.
    2. **Thumbnail LRU Cache:** Background `STA` COM worker pool calling `IShellItemImageFactory::GetImage` (`SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK`) only for currently visible + 1-viewport-buffer items; bounded at 512 entries / ~128 MB, evicted cleanly.
- **Live Folder Watcher (`src/core/watcher.rs`):**
  - `ReadDirectoryChangesW` on a dedicated watcher thread per active tab directory (restarted on navigation), coalescing bursts over ~80ms before triggering incremental refresh while preserving selection & scroll position.
- **Shell Operations (`src/shell/ops.rs`, `src/shell/context_menu.rs`, `src/shell/dnd.rs`):**
  - `IContextMenu` / `IContextMenu3` hosted cleanly on right-click (`TrackPopupMenuEx`), forwarding `WM_INITMENUPOPUP`, `WM_DRAWITEM`, `WM_MEASUREITEM`, `WM_MENUCHAR`.
  - `IFileOperation` for Copy, Move, Rename, Delete (Recycle Bin by default, `Shift+Del` permanent), New Folder.
  - Standard Win32 Clipboard (`OleSetClipboard` / `OleGetClipboard` with `CF_HDROP` + `CFSTR_PREFERREDDROPEFFECT`) for full Copy/Cut/Paste compatibility with Windows Explorer.
  - OLE `IDropTarget` & `IDropSource` for dragging files in/out of the window.

### 5.4 Configuration, Persistence & UI Controls (Calls Settled)
- **App-Local Persistence (`src/core/config.rs`):** On first launch, reads Windows' known folders and initial `Explorer\Advanced` hidden/extension defaults; thereafter persists `rust-explorer`'s own Quick Access pins, Favorites, global hidden/extension toggles, and per-folder View/Sort overrides locally in `%APPDATA%\rust-explorer\config.json` without mutating Windows' global registry state.
- **Text Input:** Inline address bar edit and inline rename (`F2`) use a styled borderless DPI-scaled Win32 `EDIT` child HWND positioned over the Direct2D rect for native IME, selection, undo, clipboard, and cursor blink.
- **Popups & Menus:** Command-bar dropdowns (`Sort`, `View`, `+ New`, Breadcrumb chevrons, History, `...`) use lightweight Direct2D popup HWNDs (`WS_POPUP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE` with DWM rounded corners + shadow) for exact Win11 Fluent styling, while right-click file/folder context menus use native `IContextMenu` (`TrackPopupMenuEx`).

## 6. Project Structure

Located at `C:\Users\kerti\.gemini\antigravity\scratch\rust-explorer`:
- `Cargo.toml` + `build.rs` (embedding DPI-aware PerMonitorV2 application manifest + app icon)
- `src/main.rs` — COM/OLE init, message loop, single/multi-window orchestration
- `src/core/` — `snapshot.rs`, `scanner.rs`, `search.rs`, `watcher.rs`, `sort.rs`, `config.rs`
- `src/shell/` — `icons.rs`, `ops.rs`, `clipboard.rs`, `context_menu.rs`, `dnd.rs`, `known_folders.rs`
- `src/ui/` — `window.rs`, `theme.rs`, `layout.rs`, `renderer.rs`, `controls/` (tab bar, nav/breadcrumb bar, command bar, nav tree, file viewport, details pane, status bar, popup menu, inline edit)

## 7. Verification Criteria

- `cargo build --release` compiles cleanly with zero errors/warnings on `x86_64-pc-windows-msvc`.
- Launches cleanly on Windows 11 with Mica Alt backdrop, Light/Dark theme switching, Snap Layouts on maximize hover, and sharp Per-Monitor V2 DPI rendering.
- Handles a directory with 50,000+ files with smooth 60+ fps scrolling, instant sorting, and low memory footprint (<50 MB baseline).
- Real file icons & thumbnails load asynchronously without stalling UI interaction.
- Navigation (tabs, breadcrumbs, back/forward/up, Quick Access, This PC drives), live search, file operations (Copy/Cut/Paste/Rename/New Folder/Delete to Recycle Bin), and native right-click shell context menu all work end-to-end.
