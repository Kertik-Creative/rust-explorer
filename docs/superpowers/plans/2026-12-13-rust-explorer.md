# Rust Explorer (Windows 11 File Explorer Alternative) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build `rust-explorer`, a single-process, multi-window Windows 11 File Explorer alternative in pure Rust using Win32, Direct2D/DirectWrite, DWM Mica Alt, and Windows Shell APIs (`windows` crate).

**Architecture:** A packed-arena core engine (`DirSnapshot` + `FindFirstFileExW` + `ReadDirectoryChangesW`) runs all scanning, natural sorting, and recursive search on cancelable worker threads, while a Win32 + Direct2D/DirectWrite UI renders only visible rows/tiles over a DWM Mica Alt (`DWMSBT_TABBEDWINDOW`) frame with native Windows Shell icons, thumbnails, `IContextMenu`, `IFileOperation`, and OLE clipboard/drag-and-drop. All open windows share one process, one Direct2D/WIC factory, and one icon/thumbnail cache coordinated via a named-pipe single-instance IPC channel.

**Tech Stack:** Rust `1.100.1+` (`stable-x86_64-pc-windows-msvc`), `windows` `0.62` (`windows-core`, `windows-implement`, `windows-numerics`), `serde` + `serde_json`, `crossbeam-channel`, Win32/DWM/Direct2D/DirectWrite/WIC/Shell COM.

**Spec:** [2026-12-13-rust-explorer-design.md](file:///C:/Users/kerti/.gemini/antigravity/scratch/rust-explorer/docs/superpowers/specs/2026-12-13-rust-explorer-design.md)

## Global Constraints

- **Platform:** Strictly Windows 11 (`x86_64-pc-windows-msvc`, Per-Monitor V2 DPI aware). No cross-platform code, no WebView2/HTML/JS, no `tokio`.
- **Non-blocking UI:** Never perform filesystem enumeration, recursive search, or `IShellItemImageFactory` extraction on the Win32 `WndProc` thread; use worker threads + monotonic `u64` generation tokens + `PostMessageW`.
- **Visual Parity:** Native Mica Alt (`DWMSBT_TABBEDWINDOW`), rounded corners (`DWMWCP_ROUND`), Snap Layouts (`HTMAXBUTTON`), Light/Dark + DWM accent sync, `Segoe UI Variable Text` / `Display` + `Segoe Fluent Icons`, 4-tier chrome (`40 / 48 / 48 / 26` DIP bars).
- **Shell Interoperability:** Use `IFileOperation`, `OleSetClipboard`/`OleGetClipboard` (`CF_HDROP` + `Preferred DropEffect`), `IContextMenu`/`IContextMenu3`, `IDropTarget`/`IDropSource`, `ShellExecuteExW`, and `FOLDERID_RecycleBinFolder`.
- **App-Local Config:** Read initial defaults without mutating Windows Explorer's registry keys; persist app state in `%APPDATA%\rust-explorer\config.json`.
- **Clean Build:** `cargo build --release` and `cargo test` must pass with zero warnings on `x86_64-pc-windows-msvc`.

## Review Focus

1. **Long/UNC/Permission-Denied Paths & Non-UTF8 Names:** Paths exceeding 260 chars need transparent `\\?\` normalization, `ERROR_ACCESS_DENIED` must yield a structured `ScanError::AccessDenied` state instead of panicking or stalling, and invalid UTF-16 surrogates must convert losslessly without panicking. *(Tested in Task 3)*
2. **Stale Generation / Deleted Active Directory Mid-Flight:** Navigating or closing a tab mid-scan/search/thumbnail must drop stale results via `u64` generation checks, and deleting the currently viewed folder must fall back cleanly to its nearest existing ancestor or `This PC`. *(Tested in Task 2, Task 3, Task 8)*
3. **Per-Monitor V2 DPI Changes & `D2DERR_RECREATE_TARGET`:** Crossing monitors with different DPI scales or hitting GPU device loss must rebuild device-dependent resources, rescale coordinates/hit-tests, and reposition active child `EDIT` controls cleanly. *(Tested in Task 6, Task 7)*
4. **Dotfiles, Trailing Dots & Illegal Filenames on Rename (`F2`):** Selecting stem on `F2` must keep full selection for `.gitignore`-style dotfiles (no extension split on leading dot) and reject `\/:*?"<>|` and reserved empty names before invoking `IFileOperation`. *(Tested in Task 1, Task 7)*
5. **Virtual Locations (`Home`, `This PC`, `Recycle Bin`) Command Gating:** Operations like `Paste`, `+ New`, `Rename`, and `Delete` must disable or adapt cleanly when viewing `Home`, `This PC`, or `Recycle Bin` without passing invalid paths to `IFileOperation` or `IContextMenu`. *(Tested in Task 5, Task 7, Task 8)*

---

### Task 1: Project Scaffolding, DPI Manifest & Core Snapshot Model

**Files:**
- Create: `Cargo.toml`
- Create: `build.rs`
- Create: `resources/app.manifest`
- Create: `src/lib.rs`
- Create: `src/core/mod.rs`
- Create: `src/core/snapshot.rs`

**Interfaces:**
- Consumes: None (root crate module).
- Produces:
  - `pub enum Location { Home, ThisPc, RecycleBin, Path(PathBuf) }`
  - `pub enum ViewMode { ExtraLargeIcons, LargeIcons, MediumIcons, SmallIcons, List, Details, Tiles }`
  - `pub enum SortColumn { Name, DateModified, ItemType, Size, OriginalLocation, DateDeleted }`
  - `pub enum SortOrder { Ascending, Descending }`
  - `pub struct EntryFlags(u8)` (`DIR`, `HIDDEN`, `SYSTEM`, `READONLY`, `ARCHIVE`, `REPARSE`)
  - `pub struct FileEntry` (`name_off: u32, name_len: u16, ext_off: u32, ext_len: u16, size: u64, modified_ft: u64, created_ft: u64, attributes: u32, icon_index: i32, flags: EntryFlags, rel_path_off: u32, rel_path_len: u16`)
  - `pub struct DirSnapshot` with `push_entry(...)`, `name_str(idx) -> &str`, `name_utf16(idx) -> &[u16]`, `ext_str(idx) -> &str`, `rel_path_str(idx) -> &str`, `len() -> usize`
  - `pub fn split_stem_ext(name: &str, is_dir: bool) -> (usize, usize)` (byte range of stem for `F2` selection)
  - `pub fn validate_filename(name: &str) -> Result<(), FilenameError>`

- [ ] **Step 1: Initialize git repo and scaffold `Cargo.toml`, `build.rs`, `resources/app.manifest`, and `src/lib.rs`**
  Initialize git in `C:\Users\kerti\.gemini\antigravity\scratch\rust-explorer`, create `Cargo.toml` with `windows` `0.62` (Win32 UI, Dwm, Direct2D, DirectWrite, Imaging, Shell, Storage/FileSystem, Threading, System/Com/Ole/Pipes/Registry), `windows-core`, `windows-implement`, `windows-numerics`, `serde`, `serde_json`, `crossbeam-channel`, plus `[dev-dependencies]` (`tempfile`). Configure `build.rs` to embed `resources/app.manifest` (PerMonitorV2 DPI + Common Controls v6 + Win11 `supportedOS`) via MSVC linker `/MANIFEST:EMBED` / `embed-resource` or direct `println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:...")`.

- [ ] **Step 2: Write failing unit tests in `src/core/snapshot.rs`**
  Add tests `test_snapshot_arena_packing_and_lookup`, `test_split_stem_ext_dotfiles_and_dirs`, and `test_validate_filename_illegal_and_reserved` asserting:
  - Pushing 100 entries stores UTF-8 & UTF-16 slabs contiguously and returns exact names/extensions (`"report.pdf"` -> ext `"pdf"`, `".gitignore"` -> ext `""`).
  - `split_stem_ext(".gitignore", false)` returns `(0, 10)`; `split_stem_ext("archive.tar.gz", false)` returns `(0, 11)`; `split_stem_ext("my.folder", true)` returns `(0, 9)`.
  - `validate_filename("foo:bar")` and `validate_filename("CON")` and `validate_filename("")` return `Err(...)`.

- [ ] **Step 3: Run tests to verify they fail**
  Run: `$env:PATH = "$env:USERPROFILE\.cargo\bin;$env:PATH"; cargo test --lib core::snapshot`
  Expected: FAIL (`unimplemented!()` or missing functions).

- [ ] **Step 4: Implement `src/core/snapshot.rs`**
  Implement `Location`, `ViewMode`, `SortColumn`, `SortOrder`, `EntryFlags`, `FileEntry`, `DirSnapshot` arena packing (both UTF-8 `Vec<u8>` and UTF-16 `Vec<u16>` slabs with `u32` offsets so rendering, sorting, and Win32 FFI avoid allocations), `split_stem_ext`, and `validate_filename`.

- [ ] **Step 5: Run tests to verify they pass and commit**
  Run: `cargo test --lib core::snapshot`
  Expected: PASS (`3 passed; 0 failed`).
  Commit: `git add Cargo.toml build.rs resources/app.manifest src/lib.rs src/core/mod.rs src/core/snapshot.rs; git commit -m "feat: scaffold crate, PerMonitorV2 manifest, and DirSnapshot arena"`

---

### Task 2: Natural Sorting, Type-Ahead & Parallel Search Query Engine

**Files:**
- Create: `src/core/sort.rs`
- Create: `src/core/search.rs`
- Modify: `src/core/mod.rs`

**Interfaces:**
- Consumes: `DirSnapshot`, `FileEntry`, `SortColumn`, `SortOrder` from `src/core/snapshot.rs`.
- Produces:
  - `pub fn cmp_natural(a: &str, b: &str) -> std::cmp::Ordering`
  - `pub fn build_view_indices(snap: &DirSnapshot, show_hidden: bool, filter: Option<&SearchQuery>, col: SortColumn, order: SortOrder, folders_first: bool) -> Vec<u32>`
  - `pub fn find_typeahead_index(snap: &DirSnapshot, indices: &[u32], query: &str, start_after: usize) -> Option<usize>`
  - `pub struct SearchQuery { pub text_terms: Vec<SearchTerm>, pub ext: Option<String>, pub min_size: Option<u64>, pub max_size: Option<u64>, pub kind: Option<KindFilter> }`
  - `pub fn parse_search_query(raw: &str) -> SearchQuery`
  - `pub fn matches_entry(query: &SearchQuery, name: &str, ext: &str, size: u64, is_dir: bool) -> bool`
  - `pub struct SearchHandle` + `pub fn start_recursive_search(root: PathBuf, query: SearchQuery, generation: u64, cancel: Arc<AtomicBool>, on_batch: Box<dyn Fn(u64, DirSnapshot, bool) + Send>) -> SearchHandle`

- [ ] **Step 1: Write failing unit tests in `src/core/sort.rs` and `src/core/search.rs`**
  Add tests:
  - `test_cmp_natural_numeric_and_case`: `"file2.txt" < "file10.txt"`, `"Img001" < "img2"`, `"alpha" == "ALPHA"` tie-breaker deterministic.
  - `test_build_view_indices_folders_first_and_hidden`: hides `HIDDEN` entries when `show_hidden == false`, places directories before files in both `Ascending` and `Descending`.
  - `test_typeahead_wraparound`: typing `"re"` jumps to `"readme.md"` after cursor and wraps around.
  - `test_search_query_parse_and_match`: parses `"ext:rs size:>1KB kind:file *test*"`, matches `"my_test.rs"` with size 2048, rejects directory or 512-byte file.
  - `test_recursive_search_cancellation_and_batches`: spawns search over a `tempfile::tempdir()` tree, verifies matching files arrive, and toggling `cancel` stops stale generation cleanly.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib core::sort core::search`
  Expected: FAIL.

- [ ] **Step 3: Implement `src/core/sort.rs` and `src/core/search.rs`**
  - `cmp_natural`: pure-Rust `StrCmpLogicalW`-style comparison (ASCII fast path comparing numeric runs by value then digit-count tie-breaker, case-insensitive char folding).
  - `build_view_indices`: single-pass filter into `Vec<u32>`, then `sort_unstable_by` without cloning `FileEntry`.
  - `start_recursive_search`: bounded thread-pool directory traversal using Win32 `FindFirstFileExW`, pushing batches of matched entries into a `DirSnapshot` every ~30ms / 256 items until queue empties or `cancel` flips.

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib core::sort core::search`
  Expected: PASS (`5 passed; 0 failed`).
  Commit: `git add src/core/; git commit -m "feat: add natural sorting, type-ahead, and parallel recursive search"`

---

### Task 3: Fast Win32 Directory Scanner, Drive Discovery & Folder Watcher

**Files:**
- Create: `src/core/scanner.rs`
- Create: `src/core/watcher.rs`
- Modify: `src/core/mod.rs`

**Interfaces:**
- Consumes: `DirSnapshot`, `EntryFlags` from `src/core/snapshot.rs`.
- Produces:
  - `pub enum ScanError { NotFound, AccessDenied, InvalidPath, Io(u32) }`
  - `pub struct DriveInfo { pub root: String, pub label: String, pub drive_type: u32, pub total_bytes: u64, pub free_bytes: u64 }`
  - `pub fn to_win32_long_path(path: &Path) -> Vec<u16>` (adds `\\?\` / `\\?\UNC\` for paths > 240 chars)
  - `pub fn scan_directory(path: &Path, cancel: Option<&AtomicBool>) -> Result<DirSnapshot, ScanError>`
  - `pub fn list_subdirs(path: &Path) -> Result<Vec<(String, PathBuf, bool)>, ScanError>` (name, full path, has_children hint for nav tree)
  - `pub fn enumerate_drives() -> Vec<DriveInfo>`
  - `pub struct DirWatcher` with `DirWatcher::start(path: PathBuf, debounce_ms: u64, on_change: Box<dyn Fn() + Send>) -> Result<DirWatcher, ScanError>` and `Drop` cleanly canceling `CancelIoEx` / overlapped handle and joining thread.

- [ ] **Step 1: Write failing unit/integration tests in `src/core/scanner.rs` and `src/core/watcher.rs`**
  Add tests:
  - `test_scan_directory_populates_files_and_dirs`: creates files/dirs/hidden file in `tempdir()`, checks exact counts, sizes, timestamps, and attributes.
  - `test_long_path_prefix_and_missing_dir_errors`: verifies `to_win32_long_path` prepends `\\?\` when >240 chars, lossless UTF-16 surrogate fallback (`0xD800` lone surrogate does not panic), `scan_directory` returns `Err(ScanError::NotFound)` on missing path, and `map_win32_error(ERROR_ACCESS_DENIED) -> ScanError::AccessDenied`.
  - `test_enumerate_drives_returns_c_drive`: verifies at least one fixed drive (e.g. `C:\`) with `total_bytes > 0`.
  - `test_watcher_coalesces_burst_and_stops_cleanly`: creates 5 files in rapid succession in `tempdir()`, verifies callback fires (coalesced to 1–2 notifications instead of 5+), and dropping `DirWatcher` joins cleanly within 500ms.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib core::scanner core::watcher`
  Expected: FAIL.

- [ ] **Step 3: Implement `src/core/scanner.rs` and `src/core/watcher.rs`**
  - `scan_directory`: uses `FindFirstFileExW` with `FindExInfoBasic` and `FIND_FIRST_EX_LARGE_FETCH`, skipping `.` and `..`, packing directly into `DirSnapshot`.
  - `DirWatcher`: opens directory handle with `FILE_LIST_DIRECTORY` + `FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED`, loops `ReadDirectoryChangesW` with `WAIT_OBJECT_0` on overlapped event + abort event, coalesces rapid changes over `debounce_ms` (80ms) before invoking `on_change`.

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib core::scanner core::watcher`
  Expected: PASS (`4 passed; 0 failed`).
  Commit: `git add src/core/; git commit -m "feat: add FindFirstFileExW scanner, drive info, and ReadDirectoryChangesW watcher"`

---

### Task 4: Configuration, Known Folders & Windows 11 Theme Engine

**Files:**
- Create: `src/core/config.rs`
- Create: `src/shell/mod.rs`
- Create: `src/shell/known_folders.rs`
- Create: `src/ui/mod.rs`
- Create: `src/ui/theme.rs`
- Modify: `src/core/mod.rs`, `src/lib.rs`

**Interfaces:**
- Consumes: `ViewMode`, `SortColumn`, `SortOrder` from `src/core/snapshot.rs`.
- Produces:
  - `pub struct KnownFolders { pub desktop: Option<PathBuf>, pub downloads: Option<PathBuf>, pub documents: Option<PathBuf>, pub pictures: Option<PathBuf>, pub music: Option<PathBuf>, pub videos: Option<PathBuf>, pub onedrive: Option<PathBuf> }`
  - `pub fn discover_known_folders() -> KnownFolders`
  - `pub fn read_windows_explorer_defaults() -> (bool, bool)` (`(show_hidden, show_extensions)` read-only from `Explorer\Advanced`)
  - `pub struct FolderViewPrefs { pub view_mode: ViewMode, pub sort_col: SortColumn, pub sort_order: SortOrder }`
  - `pub struct AppConfig` (`show_hidden`, `show_extensions`, `show_details_pane`, `nav_pane_width_dip`, `details_pane_width_dip`, `pinned_folders: Vec<PathBuf>`, `folder_prefs: HashMap<String, FolderViewPrefs>`) with `load_from_path`, `save_to_path`, `load_default_or_init`, `view_for(&self, loc_key: &str) -> FolderViewPrefs`.
  - `pub struct ThemeTokens` (exact Win11 Light & Dark ARGB `D2D1_COLOR_F` colors: surface base, mica tab active/inactive/hover, command bar, address pill, row hover/selected/selected-inactive, text primary/secondary/disabled, 1px hairline border, accent, close-button red hover) + `ThemeTokens::from_system(is_dark: bool, accent_argb: u32)` + `query_system_theme() -> (bool, u32)`.

- [ ] **Step 1: Write failing unit tests in `src/core/config.rs`, `src/shell/known_folders.rs`, and `src/ui/theme.rs`**
  Add tests:
  - `test_config_roundtrip_and_per_folder_override`: serializes/deserializes `AppConfig` to `tempdir()/config.json`, confirms unknown keys don't crash and per-folder `FolderViewPrefs` falls back to global default.
  - `test_known_folders_discovery`: verifies `discover_known_folders()` returns valid existing paths for at least `desktop` / `documents`.
  - `test_theme_tokens_light_dark_contrast`: verifies `ThemeTokens::from_system(true, 0xFF0078D4)` vs `false` produce distinct dark/light viewport surfaces (`#202020` vs `#FFFFFF`) and preserve the exact accent color.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib core::config shell::known_folders ui::theme`
  Expected: FAIL.

- [ ] **Step 3: Implement `src/core/config.rs`, `src/shell/known_folders.rs`, and `src/ui/theme.rs`**
  Implement `SHGetKnownFolderPath` lookups, registry read (`RegGetValueW` read-only on `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced` and `Themes\Personalize`), `AppConfig` JSON persistence in `%APPDATA%\rust-explorer\config.json`, and `ThemeTokens`.

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib core::config shell::known_folders ui::theme`
  Expected: PASS (`3 passed; 0 failed`).
  Commit: `git add src/; git commit -m "feat: add app config persistence, known folders, and Win11 theme tokens"`

---

### Task 5: Windows Shell Integration (Icons/Thumbnails, Ops, Clipboard, Context Menu, DnD, Recycle Bin)

**Files:**
- Create: `src/shell/icons.rs`
- Create: `src/shell/ops.rs`
- Create: `src/shell/clipboard.rs`
- Create: `src/shell/context_menu.rs`
- Create: `src/shell/dnd.rs`
- Create: `src/shell/recycle_bin.rs`
- Modify: `src/shell/mod.rs`

**Interfaces:**
- Consumes: `HWND`, `POINT`, `Location` from `src/core/snapshot.rs`.
- Produces:
  - `pub struct RecycleItem { pub name: String, pub original_location: String, pub date_deleted_ft: u64, pub size: u64, pub is_dir: bool, pub pidl_bytes: Vec<u8> }`
  - `pub fn enumerate_recycle_bin() -> Vec<RecycleItem>`
  - `pub fn restore_recycle_items(hwnd: HWND, items: &[&RecycleItem]) -> Result<(), String>`
  - `pub fn empty_recycle_bin(hwnd: HWND) -> Result<(), String>`
  - `pub fn shell_open_path(hwnd: HWND, path: &Path, verb: Option<&str>) -> Result<(), String>`
  - `pub fn shell_open_network(hwnd: HWND) -> Result<(), String>`
  - `pub fn shell_open_terminal(hwnd: HWND, dir: &Path) -> Result<(), String>`
  - `pub fn op_copy_move_delete_rename(...) -> Result<(), String>` (`IFileOperation` wrappers for Copy, Move, Rename, Recycle/Permanent Delete, New Folder, New File)
  - `pub enum ClipboardEffect { Copy, Move }`
  - `pub fn copy_paths_to_clipboard(paths: &[PathBuf], effect: ClipboardEffect) -> Result<(), String>`
  - `pub fn read_paths_from_clipboard() -> Option<(Vec<PathBuf>, ClipboardEffect)>`
  - `pub struct ContextMenuHost` (`popup_for_paths(hwnd: HWND, paths: &[PathBuf], screen_pt: POINT) -> Result<(), String>`, `handle_menu_message(hwnd, msg, wparam, lparam) -> Option<LRESULT>`)
  - `pub fn register_drop_target(hwnd: HWND, callback: Box<dyn Fn(Vec<PathBuf>, POINT, u32) + Send + Sync>) -> Result<(), String>` + `start_drag_drop(paths: &[PathBuf]) -> Result<(), String>`
  - `pub struct IconAndThumbCache` (thread-safe shared system icon cache `(sys_icon_index, size_bucket)` + bounded 512-entry LRU BGRA thumbnail cache driven by background `STA` COM worker pool executing `IShellItemImageFactory::GetImage` with generation/cancellation support, notifying UI via `PostMessageW`).

- [ ] **Step 1: Write failing unit/integration tests across `src/shell/`**
  Add tests:
  - `test_clipboard_cf_hdrop_roundtrip`: writes two temp paths with `ClipboardEffect::Move` via `copy_paths_to_clipboard` (on an STA-initialized thread) and verifies `read_paths_from_clipboard()` returns the exact paths + `ClipboardEffect::Move`.
  - `test_shell_new_folder_rename_and_recycle_op`: creates a temp directory, uses `IFileOperation` helpers to create `"TestDir"`, rename to `"RenamedDir"`, and delete permanently (to keep test clean without polluting user Recycle Bin) — verifying filesystem state at each step.
  - `test_icon_index_and_thumbnail_extraction`: extracts system icon index + BGRA pixel buffer via `IconAndThumbCache` worker for a real temp `.txt` file and verifies non-empty BGRA pixels.
  - `test_recycle_bin_enumerate_does_not_panic`: verifies `enumerate_recycle_bin()` returns safely without crashing.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib shell::`
  Expected: FAIL.

- [ ] **Step 3: Implement `icons.rs`, `ops.rs`, `clipboard.rs`, `context_menu.rs`, `dnd.rs`, and `recycle_bin.rs`**
  - Ensure every COM interface wrapper (`IDropTarget`, `IDropSource`, `IDataObject` for drag/clipboard) uses `#[implement(...)]` from `windows-implement` cleanly.
  - Guard all path operations so virtual locations (`Home`, `ThisPc`) never invoke `IFileOperation` or file `IContextMenu` with invalid paths.
  - `IconAndThumbCache`: maintain a dedicated `STA` worker pool (`CoInitializeEx(None, COINIT_APARTMENTTHREADED)`) so `IShellItemImageFactory` never blocks UI or corrupts MTA state.

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib shell::`
  Expected: PASS (`4 passed; 0 failed`).
  Commit: `git add src/shell/; git commit -m "feat: add Win32 Shell integration (icons, thumbnails, ops, clipboard, context menu, DnD, Recycle Bin)"`

---

### Task 6: Multi-Window Frame, DWM Mica Alt, Named-Pipe IPC & Direct2D Renderer

**Files:**
- Create: `src/ui/ipc.rs`
- Create: `src/ui/layout.rs`
- Create: `src/ui/renderer.rs`
- Create: `src/ui/window.rs`
- Modify: `src/ui/mod.rs`

**Interfaces:**
- Consumes: `ThemeTokens` (`src/ui/theme.rs`), `IconAndThumbCache` (`src/shell/icons.rs`).
- Produces:
  - `pub fn try_send_ipc_open(path: Option<&Path>) -> bool` and `pub fn start_ipc_server(on_open: Box<dyn Fn(Option<PathBuf>) + Send>)`
  - `pub struct LayoutMetrics` (pure DIP geometry calculator given `width_dip`, `height_dip`, `nav_width_dip`, `details_width_dip`, `show_details_pane`: computes `Rect`s for `tab_strip`, `caption_buttons`, `nav_bar`, `address_bar`, `search_box`, `command_bar`, `nav_pane`, `nav_splitter`, `viewport`, `details_splitter`, `details_pane`, `status_bar`)
  - `pub struct SharedGraphics` (`ID2D1Factory1`, `IDWriteFactory`, `IWICImagingFactory`, shared text formats for `Segoe UI Variable Text`, `Segoe UI Variable Display`, `Segoe Fluent Icons`)
  - `pub struct WindowRenderTarget` (wraps `ID2D1HwndRenderTarget` with `D2DERR_RECREATE_TARGET` auto-recovery, per-window `ID2D1Bitmap` cache keyed by `(icon_or_thumb_id, size_bucket)`, rounded-rect / line / text / bitmap drawing helpers)
  - `pub struct ExplorerWindowHost` (Win32 `HWND` creation, `DwmExtendFrameIntoClientArea(-1)` + `DWMSBT_TABBEDWINDOW` + `DWMWCP_ROUND` + `DWMWA_USE_IMMERSIVE_DARK_MODE`, `WM_NCCALCSIZE`, `WM_NCHITTEST` with `HTMAXBUTTON` Snap Layouts & `HTCAPTION` & resize edges, `WM_DPICHANGED` handling, `WM_SETTINGCHANGE` theme sync).

- [ ] **Step 1: Write failing unit tests in `src/ui/layout.rs` and `src/ui/ipc.rs`**
  Add tests:
  - `test_layout_metrics_chrome_heights_and_non_overlapping`: verifies `tab_strip.height == 40.0`, `nav_bar.height == 48.0`, `command_bar.height == 48.0`, `status_bar.height == 26.0`, and `viewport` fills remaining center space without negative dimensions even at tiny window sizes (`400x300`).
  - `test_nchittest_regions_snap_layout_and_resize`: tests pure `classify_hit_test(x, y, width, height, dpi, maximized, caption_rects, interactive_tab_rects)` at both 96 DPI (100%) and 144 DPI (150%), returning `HTMAXBUTTON` on maximize rect, `HTCAPTION` on empty tab bar, `HTCLIENT` on tabs/add button, and `HTTOPLEFT`/`HTBOTTOMRIGHT` on scaled resize border when not maximized.
  - `test_ipc_named_pipe_roundtrip`: starts an isolated test pipe name, sends a path via client, confirms server callback receives `Some(PathBuf)`.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib ui::layout ui::ipc`
  Expected: FAIL.

- [ ] **Step 3: Implement `src/ui/ipc.rs`, `src/ui/layout.rs`, `src/ui/renderer.rs`, and `src/ui/window.rs`**
  - Keep `classify_hit_test` as a pure testable function used directly by `WM_NCHITTEST`.
  - Ensure `WindowRenderTarget` renders with `D2D1_ALPHA_MODE_PREMULTIPLIED` so Mica Alt shines cleanly through the titlebar tab strip (`alpha = 0` background in the tab strip except active/hover pills!).

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib ui::layout ui::ipc`
  Expected: PASS (`3 passed; 0 failed`).
  Commit: `git add src/ui/; git commit -m "feat: add DWM Mica Alt window frame, Snap Layout hit-testing, layout metrics, IPC, and D2D renderer"`

---

### Task 7: Chrome Controls (Tab Strip + Tear-Off, Nav/Breadcrumb/Search Bar, Command Bar, Popups, Inline Edit)

**Files:**
- Create: `src/ui/controls/mod.rs`
- Create: `src/ui/controls/tab_bar.rs`
- Create: `src/ui/controls/nav_bar.rs`
- Create: `src/ui/controls/command_bar.rs`
- Create: `src/ui/controls/popup_menu.rs`
- Create: `src/ui/controls/inline_edit.rs`
- Modify: `src/ui/mod.rs`

**Interfaces:**
- Consumes: `Location`, `ViewMode`, `SortColumn`, `SortOrder`, `split_stem_ext`, `validate_filename` (`src/core/snapshot.rs`), `LayoutMetrics`, `WindowRenderTarget`, `ThemeTokens`.
- Produces:
  - `pub struct TabState` (history stack `back`/`forward`, active `Location`, `DirSnapshot`, `view_indices`, selection set, scroll offset, search state, watcher handle, active `u64` generation)
  - `pub struct TabBarState` (tabs `Vec<TabState>`, `active_idx`, drag reorder / tear-off threshold state, hit rects, render + mouse/keyboard actions)
  - `pub struct BreadcrumbSegment { pub label: String, pub target: Location, pub rect: Rect, pub chevron_rect: Rect }`
  - `pub struct NavBarState` (`back`/`forward`/`up`/`refresh` enabled state, breadcrumb segments, search query text, active progress bar state, hit testing + rendering)
  - `pub struct CommandBarState` (enabled/disabled flags computed from `Location` + selection count + clipboard state, button rects, rendering + click dispatch)
  - `pub struct FluentPopupMenu` (`WS_POPUP | WS_EX_TOOLWINDOW` rounded D2D menu HWND for `+ New`, `Sort`, `View`, `...`, `History`, and breadcrumb sibling-folder dropdowns)
  - `pub struct InlineEditOverlay` (borderless DPI-scaled Win32 `EDIT` child HWND with custom background/text brush, dotfile-aware stem selection on `F2`, `Enter` commit / `Esc` cancel, and illegal filename validation tooltip/rejection).

- [ ] **Step 1: Write failing unit tests in `tab_bar.rs`, `nav_bar.rs`, and `command_bar.rs`**
  Add tests:
  - `test_tab_navigation_history_back_forward_up`: navigates `C:\` -> `C:\Users` -> `C:\Users\kerti`, goes Back, navigates elsewhere (truncating forward stack), tests `Up` to `C:\` then `ThisPc`.
  - `test_breadcrumb_segments_truncation_and_targets`: builds breadcrumbs for `C:\Program Files\Rust\Explorer` and `Location::RecycleBin` and verifies segment paths/labels.
  - `test_command_bar_gating_virtual_vs_filesystem`: asserts `New`, `Paste`, `Rename`, `Delete` are disabled on `Location::Home` and `Location::ThisPc`; `Restore` / `Empty` adapt on `Location::RecycleBin`; `Cut`/`Copy`/`Rename`/`Delete` enable when items are selected in `Location::Path`.
  - `test_tab_tear_off_threshold`: verifies dragging a tab vertically past 36 DIP emits `TabDragAction::TearOff(idx, screen_pt)` while horizontal drag reorders tabs.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib ui::controls::`
  Expected: FAIL.

- [ ] **Step 3: Implement `tab_bar.rs`, `nav_bar.rs`, `command_bar.rs`, `popup_menu.rs`, and `inline_edit.rs`**
  - Match Windows 11 Explorer's exact visual proportions: active tab seamlessly connects with the command-bar surface color (`#F7F7F7` / `#2C2C2C`) with rounded top corners (`8px`), subtle `4px` hover pills on buttons, `Segoe Fluent Icons` glyphs, and crisp 1px separators.
  - Inline edit subclasses or handles `WM_KEYDOWN` (`VK_RETURN` commit, `VK_ESCAPE` cancel, `VK_TAB` autocomplete in address mode) and `WM_KILLFOCUS`.

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib ui::controls::`
  Expected: PASS (`4 passed; 0 failed`).
  Commit: `git add src/ui/controls/ src/ui/mod.rs; git commit -m "feat: add Win11 tab bar, breadcrumb/search bar, command bar, Fluent popups, and inline edit"`

---

### Task 8: Workspace Panes (Nav Tree, Home, Virtualized Viewport, Details Pane, Status Bar) & App Entry Point

**Files:**
- Create: `src/ui/controls/nav_pane.rs`
- Create: `src/ui/controls/home_view.rs`
- Create: `src/ui/controls/viewport.rs`
- Create: `src/ui/controls/details_pane.rs`
- Create: `src/ui/controls/status_bar.rs`
- Create: `src/main.rs`
- Modify: `src/ui/controls/mod.rs`, `src/lib.rs`

**Interfaces:**
- Consumes: All modules from `src/core/`, `src/shell/`, and `src/ui/`.
- Produces:
  - `pub struct NavPaneState` (sections: `Home`, `Quick access`, `OneDrive`, `This PC` drives with live capacity bars, `Recycle Bin`, `Network`; lazy folder tree nodes with expand/collapse + smooth wheel scroll)
  - `pub struct HomeViewState` (Quick Access cards + Drives cards with capacity bars)
  - `pub struct ViewportState` (virtualized `Details`, `ExtraLargeIcons`, `LargeIcons`, `MediumIcons`, `SmallIcons`, `List`, `Tiles` layout engine, column header resizing & sorting, row/grid hit-testing, `Shift`/`Ctrl`/`Ctrl+A` selection, rubberband marquee selection, keyboard navigation, prefetch visibility window `[first_visible - page .. last_visible + page]` for thumbnail worker, `RecycleBin` item rendering)
  - `pub struct DetailsPaneState` (renders large thumbnail/icon + selected item(s) metadata: name, type, size, modified/created dates, attributes)
  - `pub struct StatusBarState` (item count, selection count & byte size formatter, Details/Large-Icons quick toggles)
  - `src/main.rs`: Single-instance IPC check (`try_send_ipc_open`), COM/OLE init (`OleInitialize`), `AppController` managing multiple `ExplorerWindowHost` instances, shared `SharedGraphics`, shared `IconAndThumbCache`, tab tear-off/merge between windows, keyboard shortcuts (`Ctrl+T`, `Ctrl+W`, `Ctrl+Tab`, `Ctrl+L`, `Alt+D`, `Ctrl+F`, `Ctrl+E`, `F2`, `F5`, `Alt+Left`/`Right`/`Up`, `Ctrl+X/C/V/A`, `Del`/`Shift+Del`, `Alt+Shift+P`), and fallback to ancestor/ThisPC if watched directory is deleted externally.

- [ ] **Step 1: Write failing unit tests in `src/ui/controls/viewport.rs` and `src/ui/controls/status_bar.rs`**
  Add tests:
  - `test_viewport_virtualized_visible_range_100k_items`: verifies `visible_range()` for 100,000 items in `Details` and `LargeIcons` computes exact `O(1)` start/end slices (`~25` items for a 720px viewport) without iterating all items.
  - `test_viewport_marquee_and_shift_ctrl_selection`: verifies `Shift+Click` range selection, `Ctrl+Click` toggle, and marquee rectangle intersection in grid/details coordinates.
  - `test_status_bar_formatting`: formats `"42 items"`, `"1 item selected  1.50 MB"`, `"3 items selected  12.4 GB"` accurately.
  - `test_deleted_dir_fallback_location`: tests `resolve_fallback_location(deleted_path)` walks up to nearest existing parent or `Location::ThisPc`.

- [ ] **Step 2: Run tests to verify they fail**
  Run: `cargo test --lib ui::controls::viewport ui::controls::status_bar`
  Expected: FAIL.

- [ ] **Step 3: Implement `nav_pane.rs`, `home_view.rs`, `viewport.rs`, `details_pane.rs`, `status_bar.rs`, and `src/main.rs`**
  - Virtualize drawing strictly over `visible_range` + trigger background thumbnail requests for visible + 1-viewport prefetch buffer.
  - Implement clean custom scrollbar (`6px` thin pill expanding to `10px` on hover, matching Win11 Fluent scrollbars) for both Nav Pane and Content Viewport.
  - Connect `ReadDirectoryChangesW` watcher callbacks -> `PostMessageW(WM_APP_DIR_CHANGED)` -> debounced background rescan preserving scroll offset and selected filenames (or resolving fallback if directory disappeared).

- [ ] **Step 4: Run tests to verify they pass and commit**
  Run: `cargo test --lib`
  Expected: PASS (all unit tests pass).
  Commit: `git add src/; git commit -m "feat: implement workspace panes, virtualized viewport, and single-process multi-window app"`

---

### Task 9: 50k-File Performance Benchmark, Release Build & Live Verification

**Files:**
- Create: `tests/perf_and_integration.rs`

**Interfaces:**
- Consumes: `DirSnapshot`, `scan_directory`, `build_view_indices`, `parse_search_query`, `start_recursive_search`.
- Produces: Automated integration & performance verification suite.

- [ ] **Step 1: Write failing integration/benchmark test in `tests/perf_and_integration.rs`**
  Add test `test_50k_files_scan_sort_filter_performance` (creating a temporary directory with 50,000 files or testing packed snapshot + real scan over thousands of files, asserting `build_view_indices` + natural sort + `parse_search_query` filtering over 50,000 `DirSnapshot` entries completes well under 150ms in release/fast mode, and `scan_directory` over 5,000 real NTFS temp files completes cleanly with exact counts).

- [ ] **Step 2: Run `cargo test`, `cargo clippy`, and `cargo build --release`**
  Run:
  - `cargo test --release`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo build --release`
  Expected: Zero errors, zero warnings, binary built at `target/release/rust-explorer.exe`.

- [ ] **Step 3: Smoke-launch `rust-explorer.exe` and verify startup + IPC single-instance routing**
  Launch `target/release/rust-explorer.exe C:\Windows` briefly (verify process starts cleanly without immediate exit/crash, verify second invocation with another path exits 0 after forwarding via IPC, then stop cleanly) and commit final verification test.
  Commit: `git add tests/; git commit -m "test: add 50k-entry performance benchmark and integration verification"`
