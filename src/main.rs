#![windows_subsystem = "windows"]

use std::cell::RefCell;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf, Prefix};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::core::w;
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT,
    RPC_E_CHANGED_MODE, WPARAM,
};
use windows::Win32::Graphics::Gdi::ScreenToClient;
use windows::Win32::System::DataExchange::{
    AddClipboardFormatListener, RemoveClipboardFormatListener,
};
use windows::Win32::System::Ole::{OleFlushClipboard, OleInitialize, OleUninitialize};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetCapture, GetKeyState, ReleaseCapture, SetCapture, SetFocus, VK_APPS, VK_BACK, VK_CONTROL,
    VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F10, VK_F2, VK_F5, VK_HOME, VK_LEFT, VK_MENU,
    VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, GetCursorPos, GetMessageW, GetWindowRect, IsWindow,
    LoadCursorW as LoadWinCursorW, PostMessageW, PostQuitMessage, SetCursor, SetForegroundWindow,
    SetWindowPos, TranslateMessage, HTCLIENT, IDC_SIZEWE, MSG, SWP_NOACTIVATE, SWP_NOSIZE,
    SWP_NOZORDER, WM_ACTIVATE, WM_APP, WM_COMMAND, WM_CTLCOLOREDIT, WM_SETCURSOR,
};

use rust_explorer::core::config::{AppConfig, FolderViewPrefs};
use rust_explorer::core::lan_share::{
    generate_six_digit_pin, join_rel_path, lan_create_dir, lan_delete, lan_download_file,
    lan_list_dir, lan_rename, lan_upload_path_recursive, DiscoveredPeer, LanError, LanShareService,
    RemoteEntry,
};
use rust_explorer::core::scanner::{
    enumerate_drives, list_subdirs, scan_directory, DriveInfo, ScanError,
};
use rust_explorer::core::search::{parse_search_query, start_recursive_search};
use rust_explorer::core::snapshot::{
    DirSnapshot, EntryFlags, Location, SortColumn, SortOrder, ViewMode,
};
use rust_explorer::core::sort::{build_view_indices, find_typeahead_index};
use rust_explorer::core::updater::{
    check_latest_release, download_installer, spawn_installer_for_restart, ReleaseInfo,
    UpdateCheckResult, GITHUB_RELEASES_PAGE,
};
use rust_explorer::core::watcher::DirWatcher;
use rust_explorer::shell::clipboard::{
    clear_clipboard, copy_paths_to_clipboard, copy_text_to_clipboard, has_clipboard_paths,
    read_paths_from_clipboard, ClipboardEffect,
};
use rust_explorer::shell::context_menu::ContextMenuHost;
use rust_explorer::shell::dnd::{register_drop_target, revoke_drop_target, start_drag_drop};
use rust_explorer::shell::icons::IconAndThumbCache;
use rust_explorer::shell::known_folders::{discover_known_folders, KnownFolders};
use rust_explorer::shell::ops::{
    op_copy_items, op_delete_items, op_move_items, op_new_file, op_new_folder, op_rename_item,
    shell_open_network, shell_open_path,
};
use rust_explorer::shell::recycle_bin::{
    delete_recycle_items, empty_recycle_bin, enumerate_recycle_bin, restore_recycle_items,
    RecycleItem,
};
use rust_explorer::shell::StaComGuard;
use rust_explorer::ui::controls::command_bar::{CommandBarState, CommandId};
use rust_explorer::ui::controls::details_pane::DetailsPaneState;
use rust_explorer::ui::controls::home_view::{HomeViewHit, HomeViewState};
use rust_explorer::ui::controls::inline_edit::{
    InlineEditEvent, InlineEditMode, InlineEditOverlay, WM_INLINE_EDIT_EVENT,
};
use rust_explorer::ui::controls::lan_dialog::{
    confirm_yes_no, prompt_text_dialog, show_info_dialog,
};
use rust_explorer::ui::controls::nav_bar::{NavBarState, NavHit};
use rust_explorer::ui::controls::nav_pane::{NavNodeTarget, NavPaneAction, NavPaneHit, NavPaneState};
use rust_explorer::ui::controls::popup_menu::{FluentPopupMenu, PopupMenuAction};
use rust_explorer::ui::controls::status_bar::{StatusBarHit, StatusBarState};
use rust_explorer::ui::controls::tab_bar::{
    location_title, TabBarState, TabDragAction, TabHit, TabState,
};
use rust_explorer::ui::controls::viewport::{
    resolve_fallback_location, ViewportHit, ViewportState,
};
use rust_explorer::ui::ipc::{start_ipc_server_on, try_send_ipc_open, IpcServerHandle, DEFAULT_IPC_PIPE_NAME};
use rust_explorer::ui::layout::{LayoutMetrics, Rect};
use rust_explorer::ui::renderer::SharedGraphics;
use rust_explorer::ui::theme::ThemeTokens;
use rust_explorer::ui::window::{
    ExplorerWindowHost, MouseButton, PaintContext, WindowConfig, WindowEventHandler,
};

const WM_APP_DRAIN_CMDS: u32 = WM_APP + 0x10;
const WM_APP_THUMB_READY: u32 = WM_APP + 0x16;
const WM_APP_DIR_CHANGED: u32 = WM_APP + 0x17;
const WM_CLIPBOARDUPDATE_MSG: u32 = 0x031D;
const WM_DEVICECHANGE_MSG: u32 = 0x0219;
const DBT_DEVICEARRIVAL: usize = 0x8000;
const DBT_DEVICEREMOVECOMPLETE: usize = 0x8004;

const NAV_MIN_WIDTH_DIP: f32 = 140.0;
const NAV_MAX_WIDTH_DIP: f32 = 480.0;
const DETAILS_MIN_WIDTH_DIP: f32 = 180.0;
const DETAILS_MAX_WIDTH_DIP: f32 = 520.0;
const DRAG_START_THRESHOLD_DIP: f32 = 5.0;
const DROPEFFECT_MOVE_BIT: u32 = 2;

struct OleGuard(bool);

impl OleGuard {
    fn init() -> Result<Self, String> {
        match unsafe { OleInitialize(None) } {
            Ok(()) => Ok(Self(true)),
            Err(e) if e.code() == RPC_E_CHANGED_MODE => Ok(Self(false)),
            Err(e) => Err(format!("OleInitialize failed: {e:?}")),
        }
    }
}

impl Drop for OleGuard {
    fn drop(&mut self) {
        if self.0 {
            unsafe {
                let _ = OleFlushClipboard();
                OleUninitialize();
            }
        }
    }
}

fn hwnd_key(hwnd: HWND) -> usize {
    hwnd.0 as usize
}

fn is_key_down(vk: u16) -> bool {
    unsafe { GetKeyState(vk as i32) < 0 }
}

fn get_cursor_screen_pt() -> POINT {
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    pt
}

fn capture_mouse_if_needed(hwnd: HWND, should_capture: bool) {
    if should_capture && !hwnd.is_invalid() {
        unsafe {
            let _ = SetCapture(hwnd);
        }
    }
}

fn release_mouse_capture_if_owned(hwnd: HWND) {
    if !hwnd.is_invalid() && unsafe { GetCapture() } == hwnd {
        unsafe {
            let _ = ReleaseCapture();
        }
    }
}

fn client_dip_to_screen_pt(hwnd: HWND, x_dip: f32, y_dip: f32, dpi: u32) -> POINT {
    let scale = dpi.max(96) as f32 / 96.0;
    let mut pt = POINT {
        x: (x_dip * scale).round() as i32,
        y: (y_dip * scale).round() as i32,
    };
    unsafe {
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut pt);
    }
    pt
}

/// Parses an address-bar input string into a [`Location`].
pub fn parse_address_input(raw: &str) -> Option<Location> {
    let mut trimmed = raw.trim();
    if trimmed.len() >= 2 && trimmed.starts_with('"') && trimmed.ends_with('"') {
        trimmed = trimmed[1..trimmed.len() - 1].trim();
    }
    if trimmed.is_empty() {
        return None;
    }

    if let Some(rest) = trimmed
        .strip_prefix("lan://")
        .or_else(|| trimmed.strip_prefix("LAN://"))
    {
        let mut parts = rest.trim_matches('/').splitn(3, '/');
        let addr = parts.next()?.trim();
        let share_id = parts.next()?.trim();
        if addr.is_empty() || share_id.is_empty() {
            return None;
        }
        let rel_path = parts.next().unwrap_or("").trim_matches('/').to_string();
        return Some(Location::LanShare {
            addr: addr.to_string(),
            host_name: addr.to_string(),
            share_id: share_id.to_string(),
            share_name: share_id.to_string(),
            rel_path,
        });
    }

    let lower = trimmed.to_ascii_lowercase();
    match lower.as_str() {
        "home" => return Some(Location::Home),
        "this pc" | "thispc" | "computer" => return Some(Location::ThisPc),
        "recycle bin" | "recyclebin" | "shell:recyclebinfolder" => {
            return Some(Location::RecycleBin);
        }
        "network" => return Some(Location::Network),
        _ => {}
    }

    let expanded = expand_env_vars(trimmed);
    let mut p = PathBuf::from(&expanded);
    if expanded.len() == 2 && expanded.as_bytes()[1] == b':' {
        p = PathBuf::from(format!("{expanded}\\"));
    }
    Some(Location::Path(p))
}

fn expand_env_vars(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        if let Some(end) = after.find('%') {
            let var_name = &after[..end];
            if !var_name.is_empty() {
                if let Some(val) = std::env::var_os(var_name) {
                    out.push_str(&val.to_string_lossy());
                    rest = &after[end + 1..];
                    continue;
                }
            }
            out.push('%');
            out.push_str(var_name);
            out.push('%');
            rest = &after[end + 1..];
        } else {
            out.push_str(&rest[start..]);
            rest = "";
            break;
        }
    }
    out.push_str(rest);
    out
}

fn is_unc_path(p: &Path) -> bool {
    matches!(
        p.components().next(),
        Some(Component::Prefix(pre))
            if matches!(pre.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..))
    )
}

/// Parses an optional startup CLI argument into a filesystem path to open.
pub fn parse_startup_path_arg(arg: Option<&OsStr>) -> Option<PathBuf> {
    let raw = arg?;
    if raw.is_empty() {
        return None;
    }
    let s = raw.to_string_lossy();
    let trimmed = s.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return None;
    }
    let p = PathBuf::from(trimmed);
    if is_unc_path(&p) {
        return Some(p);
    }
    if p.is_file() {
        p.parent().map(Path::to_path_buf).or(Some(p))
    } else {
        Some(p)
    }
}

/// Restores selection view indices across a snapshot refresh by matching entry filenames.
pub fn restore_selection_by_names(
    snap: &DirSnapshot,
    view_indices: &[u32],
    names: &HashSet<String>,
) -> HashSet<usize> {
    if names.is_empty() {
        return HashSet::new();
    }
    let mut restored = HashSet::new();
    for (view_idx, &entry_idx) in view_indices.iter().enumerate() {
        let name = snap.name_str(entry_idx as usize);
        if names.contains(name) {
            restored.insert(view_idx);
        }
    }
    restored
}

/// Generates a non-colliding filename inside `dir` (e.g. `"New folder"`, `"New folder (2)"`).
pub fn generate_unique_name(dir: &Path, base: &str, ext: Option<&str>) -> String {
    let make_name = |suffix: Option<usize>| -> String {
        match (suffix, ext) {
            (None, None) => base.to_string(),
            (Some(n), None) => format!("{base} ({n})"),
            (None, Some(e)) => format!("{base}.{e}"),
            (Some(n), Some(e)) => format!("{base} ({n}).{e}"),
        }
    };
    let candidate = make_name(None);
    if !dir.join(&candidate).exists() {
        return candidate;
    }
    for n in 2..10_000 {
        let c = make_name(Some(n));
        if !dir.join(&c).exists() {
            return c;
        }
    }
    make_name(Some(10_000))
}

fn location_key(loc: &Location) -> String {
    match loc {
        Location::Home => "virtual:home".to_string(),
        Location::ThisPc => "virtual:this_pc".to_string(),
        Location::RecycleBin => "virtual:recycle_bin".to_string(),
        Location::Network => "virtual:network".to_string(),
        Location::LanShare {
            addr,
            share_id,
            rel_path,
            ..
        } => format!("lan://{addr}/{share_id}/{rel_path}").to_ascii_lowercase(),
        Location::Path(p) => p.to_string_lossy().to_ascii_lowercase(),
    }
}

fn location_edit_text(loc: &Location) -> String {
    match loc {
        Location::Home => "Home".to_string(),
        Location::ThisPc => "This PC".to_string(),
        Location::RecycleBin => "Recycle Bin".to_string(),
        Location::Network => "Network".to_string(),
        Location::LanShare {
            addr,
            share_id,
            rel_path,
            ..
        } => {
            if rel_path.is_empty() {
                format!("lan://{addr}/{share_id}")
            } else {
                format!("lan://{addr}/{share_id}/{rel_path}")
            }
        }
        Location::Path(p) => p.to_string_lossy().into_owned(),
    }
}

struct TabExtra {
    tab_id: u64,
    recycle_items: Vec<RecycleItem>,
    watch_token: u64,
    loading: bool,
    status_error: Option<String>,
    pending_select_names: Option<HashSet<String>>,
    pending_scroll: Option<f32>,
    pending_rename_after_scan: Option<String>,
    selection_version: u64,
    lan_writable: bool,
    network_targets: Vec<Location>,
}

impl TabExtra {
    fn new(tab_id: u64) -> Self {
        Self {
            tab_id,
            recycle_items: Vec::new(),
            watch_token: 0,
            loading: false,
            status_error: None,
            pending_select_names: None,
            pending_scroll: None,
            pending_rename_after_scan: None,
            selection_version: tab_id << 32,
            lan_writable: false,
            network_targets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct PendingItemDrag {
    view_idx: usize,
    start_x_dip: f32,
    start_y_dip: f32,
    collapse_on_up: bool,
    started: bool,
}

struct ScanCompletion {
    tab_id: u64,
    generation: u64,
    path: PathBuf,
    path_still_exists: bool,
    result: Result<DirSnapshot, ScanError>,
}

struct SubdirsCompletion {
    hwnd_raw: usize,
    node_id: usize,
    path: PathBuf,
    result: Result<Vec<(String, PathBuf, bool)>, ScanError>,
}

struct BreadcrumbSubdirsCompletion {
    hwnd_raw: usize,
    anchor_x_px: i32,
    anchor_y_px: i32,
    current_child: Option<PathBuf>,
    result: Result<Vec<(String, PathBuf, bool)>, ScanError>,
}

struct RecycleCompletion {
    tab_id: u64,
    generation: u64,
    items: Vec<RecycleItem>,
}

struct SearchBatchCompletion {
    tab_id: u64,
    generation: u64,
    snapshot: DirSnapshot,
    done: bool,
}

struct DropFilesEvent {
    hwnd_raw: usize,
    paths: Vec<PathBuf>,
    effect: u32,
}

struct FileOpCompletion {
    tab_id: u64,
    select_name: Option<String>,
    start_rename: bool,
    clear_clipboard: bool,
    preserve_scroll: bool,
    clear_selection: bool,
    error: Option<String>,
}

struct LanListCompletion {
    tab_id: u64,
    generation: u64,
    location: Location,
    result: Result<(Vec<RemoteEntry>, bool), LanError>,
}

struct LanOpCompletion {
    tab_id: u64,
    copied_local_paths: Option<Vec<PathBuf>>,
    open_after_download: Option<PathBuf>,
    refresh_tab: bool,
    error: Option<String>,
}

struct UpdateCheckCompletion {
    hwnd_raw: usize,
    manual: bool,
    result: Result<UpdateCheckResult, String>,
}

struct UpdateDownloadCompletion {
    hwnd_raw: usize,
    tag_name: String,
    result: Result<PathBuf, String>,
}

#[derive(Default)]
struct AsyncMailbox {
    scans: VecDeque<ScanCompletion>,
    subdirs: VecDeque<SubdirsCompletion>,
    breadcrumb_subdirs: VecDeque<BreadcrumbSubdirsCompletion>,
    recycles: VecDeque<RecycleCompletion>,
    search_batches: VecDeque<SearchBatchCompletion>,
    drives: VecDeque<Vec<DriveInfo>>,
    ipc_opens: VecDeque<Option<PathBuf>>,
    drops: VecDeque<DropFilesEvent>,
    file_ops: VecDeque<FileOpCompletion>,
    lan_listings: VecDeque<LanListCompletion>,
    lan_ops: VecDeque<LanOpCompletion>,
    lan_manual_connects: VecDeque<(u64, Result<DiscoveredPeer, LanError>)>,
    update_checks: VecDeque<UpdateCheckCompletion>,
    update_downloads: VecDeque<UpdateDownloadCompletion>,
}

enum PopupKind {
    CommandNew,
    CommandShare,
    CommandSort,
    CommandView,
    CommandMore,
    History,
    Sibling,
}

enum ControllerCmd {
    OpenPopup {
        hwnd: HWND,
        kind: PopupKind,
        anchor_x_px: i32,
        anchor_y_px: i32,
        items: Vec<rust_explorer::ui::controls::popup_menu::PopupMenuItem>,
        open_cmd_btn: Option<CommandId>,
    },
    PopupAction {
        hwnd: HWND,
        action: PopupMenuAction,
    },
    OpenShellContextMenu {
        hwnd: HWND,
        paths: Vec<PathBuf>,
        screen_pt: POINT,
    },
    OpenRecycleContextMenu {
        hwnd: HWND,
        screen_pt: POINT,
        has_selection: bool,
        item_count: usize,
    },
    StartDragDrop {
        hwnd: HWND,
        paths: Vec<PathBuf>,
    },
    TearOffTab {
        source_hwnd: HWND,
        tab_idx: usize,
        screen_pt: POINT,
    },
    FinishTabDrag {
        source_hwnd: HWND,
        tab_idx: usize,
        screen_pt: POINT,
    },
    CloseWindow(HWND),
    SyncPaneWidths {
        hwnd: HWND,
        nav_width_dip: f32,
        details_width_dip: f32,
        show_details_pane: bool,
    },
    SetWindowTitle {
        hwnd: HWND,
        title: String,
    },
    ExecuteFileOp(FileOpCmd),
    PromptConnectLanPeer {
        hwnd: HWND,
        tab_id: u64,
    },
    PromptLanPin {
        hwnd: HWND,
        tab_id: u64,
        addr: String,
        host_name: String,
        share_id: String,
        share_name: String,
        invalid_previous: bool,
    },
    NewWindow(Location),
    RefreshDrives,
    SaveConfig,
    CheckForUpdates {
        hwnd: HWND,
        manual: bool,
    },
    PromptInstallUpdate {
        hwnd: HWND,
        current: String,
        release: ReleaseInfo,
    },
    ShowUpdateMessage {
        hwnd: HWND,
        title: String,
        message: String,
        is_error: bool,
    },
}

enum FileOpCmd {
    CopyToClipboard {
        hwnd: HWND,
        paths: Vec<PathBuf>,
        effect: ClipboardEffect,
    },
    Paste {
        hwnd: HWND,
        tab_id: u64,
        dest_dir: PathBuf,
    },
    Delete {
        hwnd: HWND,
        tab_id: u64,
        paths: Vec<PathBuf>,
        permanent: bool,
    },
    Rename {
        hwnd: HWND,
        tab_id: u64,
        item_path: PathBuf,
        new_name: String,
    },
    NewFolder {
        hwnd: HWND,
        tab_id: u64,
        parent: PathBuf,
    },
    NewFile {
        tab_id: u64,
        parent: PathBuf,
    },
    RestoreRecycle {
        hwnd: HWND,
        tab_id: u64,
        items: Vec<RecycleItem>,
    },
    DeleteRecycle {
        hwnd: HWND,
        tab_id: u64,
        items: Vec<RecycleItem>,
    },
    EmptyRecycle {
        hwnd: HWND,
        tab_id: u64,
    },
    OpenPath {
        hwnd: HWND,
        path: PathBuf,
        verb: Option<String>,
    },
    OpenNetwork(HWND),
    RequestBreadcrumbSubdirs {
        hwnd: HWND,
        parent_path: PathBuf,
        current_child: Option<PathBuf>,
        anchor_x_px: i32,
        anchor_y_px: i32,
    },
    LanCopyToClipboard {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_path: String,
        file_names: Vec<String>,
        pin: Option<String>,
    },
    LanDownloadToDir {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_path: String,
        file_names: Vec<String>,
        dest_dir: PathBuf,
        pin: Option<String>,
    },
    LanOpenFile {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_path: String,
        file_name: String,
        pin: Option<String>,
    },
    LanUploadPaths {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_path: String,
        paths: Vec<PathBuf>,
        pin: Option<String>,
    },
    LanCreateDir {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_path: String,
        pin: Option<String>,
    },
    LanRename {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_path: String,
        new_name: String,
        pin: Option<String>,
    },
    LanDelete {
        tab_id: u64,
        addr: String,
        share_id: String,
        rel_paths: Vec<String>,
        pin: Option<String>,
    },
}

type TabRouteMap = Mutex<HashMap<u64, (isize, Arc<AtomicBool>)>>;

struct SharedAppContext {
    graphics: Rc<SharedGraphics>,
    icon_cache: Arc<IconAndThumbCache>,
    config: AppConfig,
    known_folders: KnownFolders,
    drives: Vec<DriveInfo>,
    next_tab_id: u64,
    next_watch_token: u64,
    pending_cmds: Rc<RefCell<VecDeque<ControllerCmd>>>,
    mailbox: Arc<Mutex<AsyncMailbox>>,
    active_hwnd: Arc<AtomicUsize>,
    tab_routes: Arc<TabRouteMap>,
    lan_service: Arc<LanShareService>,
    lan_peers_dirty: Arc<AtomicBool>,
    lan_pins: HashMap<(String, String), String>,
    update_check_in_flight: Arc<AtomicBool>,
    update_download_in_flight: Arc<AtomicBool>,
}

impl SharedAppContext {
    fn alloc_tab_id(&mut self) -> u64 {
        let id = self.next_tab_id;
        self.next_tab_id = self.next_tab_id.wrapping_add(1);
        id
    }

    fn alloc_watch_token(&mut self) -> u64 {
        let tok = self.next_watch_token;
        self.next_watch_token = self.next_watch_token.wrapping_add(1);
        tok
    }

    fn register_tab_route(&self, tab_id: u64, hwnd: HWND, alive: &Arc<AtomicBool>) {
        if let Ok(mut routes) = self.tab_routes.lock() {
            routes.insert(tab_id, (hwnd.0 as isize, Arc::clone(alive)));
        }
    }

    fn unregister_tab_route(&self, tab_id: u64) {
        if let Ok(mut routes) = self.tab_routes.lock() {
            routes.remove(&tab_id);
        }
    }

    fn unregister_tab_route_if_hwnd(&self, tab_id: u64, hwnd: HWND) {
        if let Ok(mut routes) = self.tab_routes.lock() {
            let expected = hwnd.0 as isize;
            if routes.get(&tab_id).is_some_and(|(raw, _)| *raw == expected) {
                routes.remove(&tab_id);
            }
        }
    }

    fn wake_tab(tab_routes: &TabRouteMap, tab_id: u64, msg: u32, wparam: WPARAM) {
        let target = tab_routes.lock().ok().and_then(|routes| {
            let (raw, alive) = routes.get(&tab_id)?;
            if *raw != 0 && alive.load(Ordering::Acquire) {
                Some(*raw)
            } else {
                None
            }
        });
        if let Some(raw) = target {
            let hwnd = HWND(raw as *mut std::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), msg, wparam, LPARAM(0));
            }
        }
    }

    fn wake_window_if_alive(hwnd_raw: usize, alive: &AtomicBool, msg: u32, wparam: WPARAM) {
        if hwnd_raw != 0 && alive.load(Ordering::Acquire) {
            let hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
            unsafe {
                let _ = PostMessageW(Some(hwnd), msg, wparam, LPARAM(0));
            }
        }
    }

    fn push_cmd(&self, cmd: ControllerCmd, wake_hwnd: Option<HWND>) {
        self.pending_cmds.borrow_mut().push_back(cmd);
        if let Some(hwnd) = wake_hwnd {
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_DRAIN_CMDS, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn save_config(&self) {
        let path = AppConfig::default_config_path();
        let _ = self.config.save_to_path(&path);
    }
}

struct WindowModel {
    hwnd: HWND,
    alive: Arc<AtomicBool>,
    shared: Rc<RefCell<SharedAppContext>>,
    tab_bar: TabBarState,
    tab_extras: Vec<TabExtra>,
    nav_bar: NavBarState,
    command_bar: CommandBarState,
    nav_pane: NavPaneState,
    home_view: HomeViewState,
    viewport: ViewportState,
    details_pane: DetailsPaneState,
    status_bar: StatusBarState,
    inline_edit: InlineEditOverlay,
    active_popup: Option<FluentPopupMenu>,
    layout: LayoutMetrics,
    dpi: u32,
    theme: ThemeTokens,
    window_focused: bool,
    nav_width_dip: f32,
    details_width_dip: f32,
    show_details_pane: bool,
    dragging_nav_splitter: bool,
    dragging_details_splitter: bool,
    dragging_tab: bool,
    hover_cursor_resize: bool,
    pending_item_drag: Option<PendingItemDrag>,
    renaming_item_name: Option<String>,
    can_paste: bool,
    typeahead_buf: String,
    typeahead_last_at: Instant,
    last_prefetch_key: Option<(u64, usize, usize, ViewMode, u32)>,
    last_title: String,
}

impl WindowModel {
    fn new(
        hwnd: HWND,
        shared: Rc<RefCell<SharedAppContext>>,
        initial_tab: TabState,
        initial_extra: TabExtra,
        layout: LayoutMetrics,
        dpi: u32,
        theme: ThemeTokens,
    ) -> Self {
        let (nav_w, details_w, show_details, show_ext, kf, drives, pinned, lan_peers) = {
            let s = shared.borrow();
            (
                s.config.nav_pane_width_dip,
                s.config.details_pane_width_dip,
                s.config.show_details_pane,
                s.config.show_extensions,
                s.known_folders.clone(),
                s.drives.clone(),
                s.config.pinned_folders.clone(),
                s.lan_service.peers(),
            )
        };

        let alive = Arc::new(AtomicBool::new(true));
        shared
            .borrow()
            .register_tab_route(initial_extra.tab_id, hwnd, &alive);

        let mut tab_bar = TabBarState::new(initial_tab.location.clone());
        tab_bar.tabs[0] = initial_tab;
        let mut viewport = ViewportState::new();
        viewport.show_extensions = show_ext;
        let mut nav_pane = NavPaneState::new(&kf, &pinned, &drives);
        nav_pane.set_lan_peers(&lan_peers);

        let mut model = Self {
            hwnd,
            alive,
            shared,
            tab_bar,
            tab_extras: vec![initial_extra],
            nav_bar: NavBarState::new(),
            command_bar: CommandBarState::new(),
            nav_pane,
            home_view: HomeViewState::new(),
            viewport,
            details_pane: DetailsPaneState::new(),
            status_bar: StatusBarState::new(),
            inline_edit: InlineEditOverlay::new(),
            active_popup: None,
            layout,
            dpi,
            theme,
            window_focused: true,
            nav_width_dip: nav_w,
            details_width_dip: details_w,
            show_details_pane: show_details,
            dragging_nav_splitter: false,
            dragging_details_splitter: false,
            dragging_tab: false,
            hover_cursor_resize: false,
            pending_item_drag: None,
            renaming_item_name: None,
            can_paste: has_clipboard_paths(),
            typeahead_buf: String::new(),
            typeahead_last_at: Instant::now(),
            last_prefetch_key: None,
            last_title: String::new(),
        };
        model.recompute_all_layouts();
        model.sync_ui_from_active_tab();
        model
    }

    fn bump_tab_selection_version(&mut self, tab_idx: usize) {
        if let Some(extra) = self.tab_extras.get_mut(tab_idx) {
            extra.selection_version = extra.selection_version.wrapping_add(1);
        }
    }

    fn active_tab(&self) -> &TabState {
        self.tab_bar.active_tab()
    }

    fn active_tab_mut(&mut self) -> &mut TabState {
        self.tab_bar.active_tab_mut()
    }

    fn active_extra(&self) -> &TabExtra {
        &self.tab_extras[self.tab_bar.active_idx]
    }

    fn find_tab_idx_by_id(&self, tab_id: u64) -> Option<usize> {
        self.tab_extras.iter().position(|e| e.tab_id == tab_id)
    }

    fn is_home_or_this_pc(loc: &Location) -> bool {
        matches!(loc, Location::Home | Location::ThisPc)
    }

    fn recompute_all_layouts(&mut self) {
        let loc = self.active_tab().location.clone();
        let vm = self.active_tab().view_mode;
        self.tab_bar.compute_layout(self.layout.tab_strip);
        self.nav_bar.compute_layout(&self.layout, &loc);
        self.command_bar.compute_layout(self.layout.command_bar);
        self.nav_pane.set_rect(self.layout.nav_pane);
        self.home_view.compute_layout(self.layout.viewport);
        self.viewport.set_layout(self.layout.viewport, vm);
        self.details_pane.set_rect(self.layout.details_pane);
        self.status_bar.compute_layout(self.layout.status_bar);

        if let Some(mode) = self.inline_edit.mode() {
            let rect = match mode {
                InlineEditMode::AddressBar => self.address_edit_rect(),
                InlineEditMode::SearchBox => self.search_edit_rect(),
                InlineEditMode::Rename { target_idx, .. } => self.rename_edit_rect(target_idx),
            };
            self.inline_edit.reposition(rect, self.dpi);
        }
    }

    fn address_edit_rect(&self) -> Rect {
        Rect::new(
            self.layout.address_bar.x + 30.0,
            self.layout.address_bar.y + 4.0,
            (self.layout.address_bar.width - 38.0).max(40.0),
            (self.layout.address_bar.height - 8.0).max(20.0),
        )
    }

    fn search_edit_rect(&self) -> Rect {
        Rect::new(
            self.layout.search_box.x + 30.0,
            self.layout.search_box.y + 4.0,
            (self.layout.search_box.width - 60.0).max(40.0),
            (self.layout.search_box.height - 8.0).max(20.0),
        )
    }

    fn rename_edit_rect(&self, view_idx: usize) -> Rect {
        let item_rect = self.viewport.item_rect(view_idx);
        match self.viewport.view_mode {
            ViewMode::Details => Rect::new(
                item_rect.x + 34.0,
                item_rect.y + 3.0,
                (self.viewport.col_widths[0] - 40.0).max(80.0),
                (item_rect.height - 6.0).max(20.0),
            ),
            ViewMode::SmallIcons | ViewMode::List => Rect::new(
                item_rect.x + 28.0,
                item_rect.y + 3.0,
                (item_rect.width - 32.0).max(80.0),
                (item_rect.height - 6.0).max(20.0),
            ),
            ViewMode::Tiles => Rect::new(
                item_rect.x + 56.0,
                item_rect.y + 6.0,
                (item_rect.width - 62.0).max(80.0),
                22.0,
            ),
            ViewMode::ExtraLargeIcons | ViewMode::LargeIcons | ViewMode::MediumIcons => Rect::new(
                item_rect.x + 4.0,
                (item_rect.bottom() - 40.0).max(item_rect.y + 4.0),
                (item_rect.width - 8.0).max(80.0),
                24.0,
            ),
        }
    }

    fn update_home_data(&mut self) {
        let is_this_pc = matches!(self.active_tab().location, Location::ThisPc);
        let (kf, pinned, drives) = {
            let s = self.shared.borrow();
            (
                s.known_folders.clone(),
                s.config.pinned_folders.clone(),
                s.drives.clone(),
            )
        };
        self.home_view
            .update_data(is_this_pc, &kf, &pinned, &drives);
        self.home_view.compute_layout(self.layout.viewport);
    }

    fn sync_ui_from_active_tab(&mut self) {
        let can_paste = self.can_paste;
        let show_ext = self.shared.borrow().config.show_extensions;
        let show_details = self.show_details_pane;
        let lan_writable = self.active_extra().lan_writable;

        let (loc, view_mode, sort_col, sort_order, scroll_offset, item_count, sel_count, sel_bytes, loading, title) = {
            let idx = self.tab_bar.active_idx;
            let tab = &self.tab_bar.tabs[idx];
            let extra = &self.tab_extras[idx];
            let mut bytes = 0u64;
            let count = if Self::is_home_or_this_pc(&tab.location) {
                self.home_view.total_items()
            } else {
                for &vi in &tab.selection {
                    if let Some(&ei) = tab.view_indices.get(vi) {
                        let e = tab.snapshot.entry(ei as usize);
                        if !e.flags.contains(EntryFlags::DIR) {
                            bytes = bytes.saturating_add(e.size);
                        }
                    }
                }
                tab.view_indices.len()
            };
            let sel_n = if Self::is_home_or_this_pc(&tab.location) {
                usize::from(self.home_view.selected.is_some())
            } else {
                tab.selection.len()
            };
            (
                tab.location.clone(),
                tab.view_mode,
                tab.sort_col,
                tab.sort_order,
                tab.scroll_offset,
                count,
                sel_n,
                bytes,
                extra.loading,
                format!("{} - File Explorer", tab.title()),
            )
        };

        if Self::is_home_or_this_pc(&loc) {
            self.update_home_data();
        }
        let item_count = if Self::is_home_or_this_pc(&loc) {
            self.home_view.total_items()
        } else {
            item_count
        };

        self.viewport.view_mode = view_mode;
        self.viewport.sort_col = sort_col;
        self.viewport.sort_order = sort_order;
        self.viewport.is_recycle_bin = matches!(loc, Location::RecycleBin);
        self.viewport.scroll_offset = scroll_offset;
        self.viewport.show_extensions = show_ext;
        self.viewport.set_layout(self.layout.viewport, view_mode);
        self.viewport.clamp_scroll(item_count);
        self.active_tab_mut().scroll_offset = self.viewport.scroll_offset;

        if show_details {
            let is_home = Self::is_home_or_this_pc(&loc);
            let idx = self.tab_bar.active_idx;
            let tab = &self.tab_bar.tabs[idx];
            let content = DetailsPaneState::build_content(
                &loc,
                &tab.snapshot,
                &tab.view_indices,
                &tab.selection,
                is_home.then_some(&self.home_view),
            );
            self.details_pane.sync_content_height(content.fields.len());
        }

        self.nav_bar.sync_from_tab(&self.tab_bar.tabs[self.tab_bar.active_idx]);
        self.nav_bar.progress = if loading { Some(0.45) } else { None };
        self.nav_bar.compute_layout(&self.layout, &loc);

        self.command_bar.update(
            &loc,
            sel_count,
            can_paste,
            item_count,
            show_details,
            lan_writable,
        );
        self.command_bar.compute_layout(self.layout.command_bar);

        self.status_bar
            .update(item_count, sel_count, sel_bytes, view_mode);
        self.status_bar.compute_layout(self.layout.status_bar);

        if !self.hwnd.is_invalid() && self.last_title != title {
            self.last_title = title.clone();
            self.shared.borrow().push_cmd(
                ControllerCmd::SetWindowTitle {
                    hwnd: self.hwnd,
                    title,
                },
                Some(self.hwnd),
            );
        }
        self.trigger_visible_thumbnails_if_needed();
    }

    fn trigger_visible_thumbnails_if_needed(&mut self) {
        let idx = self.tab_bar.active_idx;
        let Location::Path(ref dir) = self.tab_bar.tabs[idx].location else {
            return;
        };
        let dir_clone = dir.clone();
        let vis = self.viewport.visible_range(self.tab_bar.tabs[idx].view_indices.len());
        let key = (
            self.tab_extras[idx].tab_id,
            vis.start,
            vis.end,
            self.viewport.view_mode,
            self.dpi,
        );
        if self.last_prefetch_key == Some(key) {
            return;
        }
        self.last_prefetch_key = Some(key);
        let tab_id = self.tab_extras[idx].tab_id;
        let generation = self.tab_bar.tabs[idx].generation;
        let cache = Arc::clone(&self.shared.borrow().icon_cache);
        let tab = &self.tab_bar.tabs[idx];
        self.viewport.request_visible_thumbnails(
            Some(&dir_clone),
            &tab.snapshot,
            &tab.view_indices,
            &cache,
            tab_id,
            generation,
            self.hwnd,
            WM_APP_THUMB_READY,
            self.dpi,
        );
    }

    fn apply_folder_prefs_for_location(&mut self, tab_idx: usize) {
        let loc_k = location_key(&self.tab_bar.tabs[tab_idx].location);
        let prefs = self.shared.borrow().config.view_for(&loc_k);
        self.tab_bar.tabs[tab_idx].view_mode = prefs.view_mode;
        self.tab_bar.tabs[tab_idx].sort_col = prefs.sort_col;
        self.tab_bar.tabs[tab_idx].sort_order = prefs.sort_order;
    }

    fn save_active_folder_prefs(&mut self) {
        let tab = self.active_tab();
        let loc_k = location_key(&tab.location);
        let prefs = FolderViewPrefs {
            view_mode: tab.view_mode,
            sort_col: tab.sort_col,
            sort_order: tab.sort_order,
        };
        {
            let mut s = self.shared.borrow_mut();
            s.config.set_view_for(loc_k, prefs);
        }
        self.shared
            .borrow()
            .push_cmd(ControllerCmd::SaveConfig, Some(self.hwnd));
    }

    fn rebuild_tab_view_indices(&mut self, tab_idx: usize) {
        let show_hidden = self.shared.borrow().config.show_hidden;
        let tab = &mut self.tab_bar.tabs[tab_idx];
        let parsed = if tab.search_query.trim().is_empty() {
            None
        } else {
            Some(parse_search_query(&tab.search_query))
        };
        let folders_first = !matches!(tab.location, Location::RecycleBin);
        tab.view_indices = build_view_indices(
            &tab.snapshot,
            show_hidden,
            parsed.as_ref(),
            tab.sort_col,
            tab.sort_order,
            folders_first,
        );
    }

    fn start_load_for_tab(&mut self, tab_idx: usize, preserve_selection: bool) {
        self.start_load_for_tab_with_scroll(tab_idx, preserve_selection, preserve_selection);
    }

    fn start_load_for_tab_with_scroll(
        &mut self,
        tab_idx: usize,
        preserve_selection: bool,
        preserve_scroll: bool,
    ) {
        if !preserve_selection && tab_idx == self.tab_bar.active_idx {
            self.close_inline_edit();
        }
        self.last_prefetch_key = None;

        if preserve_selection {
            let tab = &self.tab_bar.tabs[tab_idx];
            let names: HashSet<String> = tab
                .selection
                .iter()
                .filter_map(|&vi| tab.view_indices.get(vi))
                .map(|&ei| tab.snapshot.name_str(ei as usize).to_string())
                .collect();
            self.tab_extras[tab_idx].pending_select_names = Some(names);
        } else {
            self.tab_extras[tab_idx].pending_select_names = None;
        }

        if preserve_scroll {
            let scroll = if tab_idx == self.tab_bar.active_idx {
                self.viewport.scroll_offset
            } else {
                self.tab_bar.tabs[tab_idx].scroll_offset
            };
            self.tab_bar.tabs[tab_idx].scroll_offset = scroll;
            self.tab_extras[tab_idx].pending_scroll = Some(scroll);
        } else {
            self.tab_extras[tab_idx].pending_scroll = None;
        }

        let tab_id = self.tab_extras[tab_idx].tab_id;
        let loc = self.tab_bar.tabs[tab_idx].location.clone();
        self.tab_bar.tabs[tab_idx].cancel_background_work();
        let gen = self.tab_bar.tabs[tab_idx].next_generation();
        self.shared
            .borrow()
            .icon_cache
            .set_scope_min_generation(tab_id, gen);
        self.tab_extras[tab_idx].status_error = None;

        match loc {
            Location::Home | Location::ThisPc => {
                self.tab_bar.tabs[tab_idx].snapshot = DirSnapshot::new();
                self.tab_bar.tabs[tab_idx].view_indices.clear();
                self.tab_bar.tabs[tab_idx].selection.clear();
                self.tab_extras[tab_idx].recycle_items.clear();
                self.tab_extras[tab_idx].loading = false;
                self.bump_tab_selection_version(tab_idx);
                if tab_idx == self.tab_bar.active_idx {
                    self.home_view.selected = None;
                    self.home_view.scroll_offset = 0.0;
                    self.sync_ui_from_active_tab();
                }
            }
            Location::RecycleBin => {
                self.tab_extras[tab_idx].loading = true;
                if tab_idx == self.tab_bar.active_idx {
                    self.sync_ui_from_active_tab();
                }
                let (mailbox, tab_routes) = {
                    let s = self.shared.borrow();
                    (Arc::clone(&s.mailbox), Arc::clone(&s.tab_routes))
                };
                let _ = std::thread::Builder::new()
                    .name("recycle-enum".to_string())
                    .spawn(move || {
                        let items = enumerate_recycle_bin();
                        if let Ok(mut mb) = mailbox.lock() {
                            mb.recycles.push_back(RecycleCompletion {
                                tab_id,
                                generation: gen,
                                items,
                            });
                        }
                        SharedAppContext::wake_tab(
                            &tab_routes,
                            tab_id,
                            WM_APP_DRAIN_CMDS,
                            WPARAM(0),
                        );
                    });
            }
            Location::Network => {
                self.tab_extras[tab_idx].recycle_items.clear();
                self.tab_extras[tab_idx].network_targets.clear();
                self.tab_extras[tab_idx].lan_writable = false;
                self.tab_extras[tab_idx].loading = false;

                let (peers, local_shares, local_addr) = {
                    let s = self.shared.borrow();
                    (
                        s.lan_service.peers(),
                        s.lan_service.local_shares(),
                        s.lan_service.local_addr_display(),
                    )
                };
                let mut snap = DirSnapshot::with_capacity(peers.len() * 2 + local_shares.len());
                let mut targets = Vec::new();
                for peer in &peers {
                    for share in &peer.shares {
                        let mode = if share.writable { "Read-Write" } else { "Read-only" };
                        let pin_tag = if share.pin_required { " · PIN" } else { "" };
                        let detail = format!("{mode}{pin_tag} · {}", peer.addr);
                        snap.push_entry(
                            &format!("{} ({})", share.name, peer.host_name),
                            &detail,
                            0,
                            0,
                            0,
                            0,
                            -1,
                            EntryFlags::DIR,
                        );
                        targets.push(Location::LanShare {
                            addr: peer.addr.clone(),
                            host_name: peer.host_name.clone(),
                            share_id: share.share_id.clone(),
                            share_name: share.name.clone(),
                            rel_path: String::new(),
                        });
                    }
                }
                for cfg in &local_shares {
                    let mode = if cfg.writable { "Read-Write" } else { "Read-only" };
                    let pin_tag = if cfg.pin.as_deref().is_some_and(|p| !p.is_empty()) {
                        " · PIN"
                    } else {
                        ""
                    };
                    let detail = format!("Shared by you ({mode}{pin_tag}) · {local_addr}");
                    snap.push_entry(
                        &format!("{} (This PC)", cfg.name),
                        &detail,
                        0,
                        0,
                        0,
                        0,
                        -1,
                        EntryFlags::DIR,
                    );
                    targets.push(Location::Path(cfg.path.clone()));
                }
                if targets.is_empty() {
                    self.tab_extras[tab_idx].status_error = Some(
                        "No LAN shares discovered yet. Use Share -> Connect to PC by IP, or share a folder from another Rust Explorer."
                            .to_string(),
                    );
                }
                self.tab_extras[tab_idx].network_targets = targets;
                self.tab_bar.tabs[tab_idx].snapshot = snap;
                self.rebuild_tab_view_indices(tab_idx);
                self.tab_bar.tabs[tab_idx].selection.clear();
                self.bump_tab_selection_version(tab_idx);
                if tab_idx == self.tab_bar.active_idx {
                    self.sync_ui_from_active_tab();
                }
            }
            Location::LanShare {
                addr,
                host_name,
                share_id,
                share_name,
                rel_path,
            } => {
                self.tab_extras[tab_idx].loading = true;
                self.tab_extras[tab_idx].recycle_items.clear();
                self.tab_extras[tab_idx].network_targets.clear();
                if tab_idx == self.tab_bar.active_idx {
                    self.sync_ui_from_active_tab();
                }
                let (mailbox, tab_routes, pin) = {
                    let s = self.shared.borrow();
                    (
                        Arc::clone(&s.mailbox),
                        Arc::clone(&s.tab_routes),
                        s.lan_pins
                            .get(&(addr.clone(), share_id.clone()))
                            .cloned(),
                    )
                };
                let loc_for_res = Location::LanShare {
                    addr: addr.clone(),
                    host_name,
                    share_id: share_id.clone(),
                    share_name,
                    rel_path: rel_path.clone(),
                };
                let _ = std::thread::Builder::new()
                    .name("lan-list".to_string())
                    .spawn(move || {
                        let result = lan_list_dir(&addr, &share_id, &rel_path, pin.as_deref());
                        if let Ok(mut mb) = mailbox.lock() {
                            mb.lan_listings.push_back(LanListCompletion {
                                tab_id,
                                generation: gen,
                                location: loc_for_res,
                                result,
                            });
                        }
                        SharedAppContext::wake_tab(
                            &tab_routes,
                            tab_id,
                            WM_APP_DRAIN_CMDS,
                            WPARAM(0),
                        );
                    });
            }
            Location::Path(path) => {
                self.tab_extras[tab_idx].loading = true;
                self.tab_extras[tab_idx].recycle_items.clear();
                self.start_watcher_for_tab(tab_idx, &path);
                if tab_idx == self.tab_bar.active_idx {
                    self.sync_ui_from_active_tab();
                }
                let (mailbox, tab_routes) = {
                    let s = self.shared.borrow();
                    (Arc::clone(&s.mailbox), Arc::clone(&s.tab_routes))
                };
                let _ = std::thread::Builder::new()
                    .name("dir-scan".to_string())
                    .spawn(move || {
                        let result = scan_directory(&path, None);
                        let path_still_exists = if result.is_err() { path.is_dir() } else { true };
                        if let Ok(mut mb) = mailbox.lock() {
                            mb.scans.push_back(ScanCompletion {
                                tab_id,
                                generation: gen,
                                path,
                                path_still_exists,
                                result,
                            });
                        }
                        SharedAppContext::wake_tab(
                            &tab_routes,
                            tab_id,
                            WM_APP_DRAIN_CMDS,
                            WPARAM(0),
                        );
                    });
            }
        }
    }

    fn start_watcher_for_tab(&mut self, tab_idx: usize, path: &Path) {
        let token = self.shared.borrow_mut().alloc_watch_token();
        self.tab_extras[tab_idx].watch_token = token;
        let tab_id = self.tab_extras[tab_idx].tab_id;
        let tab_routes = Arc::clone(&self.shared.borrow().tab_routes);
        let watcher = DirWatcher::start(
            path.to_path_buf(),
            120,
            Box::new(move || {
                SharedAppContext::wake_tab(
                    &tab_routes,
                    tab_id,
                    WM_APP_DIR_CHANGED,
                    WPARAM(token as usize),
                );
            }),
        )
        .ok();
        self.tab_bar.tabs[tab_idx].watcher = watcher;
    }

    fn navigate_active_to(&mut self, target: Location) {
        if target == self.active_tab().location && !self.active_tab().search_active {
            return;
        }
        self.save_active_scroll();
        self.active_tab_mut().navigate_to(target);
        self.apply_folder_prefs_for_location(self.tab_bar.active_idx);
        self.tab_bar.compute_layout(self.layout.tab_strip);
        self.start_load_for_tab(self.tab_bar.active_idx, false);
        self.invalidate();
    }

    fn save_active_scroll(&mut self) {
        let s = self.viewport.scroll_offset;
        self.active_tab_mut().scroll_offset = s;
    }

    fn go_back(&mut self) {
        self.save_active_scroll();
        if self.active_tab_mut().go_back().is_some() {
            self.apply_folder_prefs_for_location(self.tab_bar.active_idx);
            self.tab_bar.compute_layout(self.layout.tab_strip);
            self.start_load_for_tab(self.tab_bar.active_idx, false);
            self.invalidate();
        }
    }

    fn go_forward(&mut self) {
        self.save_active_scroll();
        if self.active_tab_mut().go_forward().is_some() {
            self.apply_folder_prefs_for_location(self.tab_bar.active_idx);
            self.tab_bar.compute_layout(self.layout.tab_strip);
            self.start_load_for_tab(self.tab_bar.active_idx, false);
            self.invalidate();
        }
    }

    fn go_up(&mut self) {
        self.save_active_scroll();
        if self.active_tab_mut().go_up().is_some() {
            self.apply_folder_prefs_for_location(self.tab_bar.active_idx);
            self.tab_bar.compute_layout(self.layout.tab_strip);
            self.start_load_for_tab(self.tab_bar.active_idx, false);
            self.invalidate();
        }
    }

    fn refresh_active_tab(&mut self) {
        let tab_idx = self.tab_bar.active_idx;
        if self.tab_bar.tabs[tab_idx].search_active {
            let q = self.tab_bar.tabs[tab_idx].search_query.clone();
            self.start_search(q);
        } else {
            self.start_load_for_tab(tab_idx, true);
        }
        self.shared
            .borrow()
            .push_cmd(ControllerCmd::RefreshDrives, Some(self.hwnd));
        self.invalidate();
    }

    fn add_and_activate_tab(&mut self, location: Location) {
        self.save_active_scroll();
        self.close_inline_edit();
        let tab_id = self.shared.borrow_mut().alloc_tab_id();
        self.shared
            .borrow()
            .register_tab_route(tab_id, self.hwnd, &self.alive);
        let idx = self.tab_bar.add_tab(location);
        self.tab_extras.push(TabExtra::new(tab_id));
        self.apply_folder_prefs_for_location(idx);
        self.tab_bar.compute_layout(self.layout.tab_strip);
        self.start_load_for_tab(idx, false);
        self.invalidate();
    }

    fn close_tab_or_window(&mut self, idx: usize) {
        self.close_inline_edit();
        if self.tab_bar.tabs.len() <= 1 {
            self.shared
                .borrow()
                .push_cmd(ControllerCmd::CloseWindow(self.hwnd), Some(self.hwnd));
            return;
        }
        if self.tab_bar.close_tab(idx) {
            let closed_extra = self.tab_extras.remove(idx);
            let s = self.shared.borrow();
            s.unregister_tab_route(closed_extra.tab_id);
            s.icon_cache.drop_scope(closed_extra.tab_id);
            drop(s);
            self.tab_bar.compute_layout(self.layout.tab_strip);
            self.sync_ui_from_active_tab();
            self.invalidate();
        }
    }

    fn switch_to_tab(&mut self, idx: usize) {
        if idx >= self.tab_bar.tabs.len() || idx == self.tab_bar.active_idx {
            return;
        }
        self.save_active_scroll();
        self.close_inline_edit();
        self.tab_bar.switch_tab(idx);
        self.tab_bar.compute_layout(self.layout.tab_strip);
        self.last_prefetch_key = None;
        self.sync_ui_from_active_tab();
        self.invalidate();
    }

    fn cycle_tab(&mut self, reverse: bool) {
        if self.tab_bar.tabs.len() <= 1 {
            return;
        }
        self.save_active_scroll();
        self.close_inline_edit();
        if reverse {
            self.tab_bar.prev_tab();
        } else {
            self.tab_bar.next_tab();
        }
        self.tab_bar.compute_layout(self.layout.tab_strip);
        self.last_prefetch_key = None;
        self.sync_ui_from_active_tab();
        self.invalidate();
    }

    fn open_address_edit(&mut self) {
        let initial = location_edit_text(&self.active_tab().location);
        let rect = self.address_edit_rect();
        if self
            .inline_edit
            .open(
                self.hwnd,
                rect,
                self.dpi,
                self.theme,
                InlineEditMode::AddressBar,
                &initial,
            )
            .is_ok()
        {
            self.nav_bar.address_editing = true;
            self.nav_bar.search_editing = false;
            self.invalidate();
        }
    }

    fn open_search_edit(&mut self) {
        let initial = self.active_tab().search_query.clone();
        let rect = self.search_edit_rect();
        if self
            .inline_edit
            .open(
                self.hwnd,
                rect,
                self.dpi,
                self.theme,
                InlineEditMode::SearchBox,
                &initial,
            )
            .is_ok()
        {
            self.nav_bar.search_editing = true;
            self.nav_bar.address_editing = false;
            self.invalidate();
        }
    }

    fn open_rename_edit(&mut self) {
        let can_rename = match self.active_tab().location {
            Location::Path(_) => true,
            Location::LanShare { .. } => self.active_extra().lan_writable,
            _ => false,
        };
        if !can_rename {
            return;
        }
        if self.active_tab().selection.len() != 1 {
            return;
        }
        let Some(&view_idx) = self.active_tab().selection.iter().next() else {
            return;
        };
        let Some(&entry_idx) = self.active_tab().view_indices.get(view_idx) else {
            return;
        };
        self.viewport.ensure_visible(view_idx, self.active_tab().view_indices.len());
        self.save_active_scroll();
        let name = self.active_tab().snapshot.name_str(entry_idx as usize).to_string();
        let is_dir = self
            .active_tab()
            .snapshot
            .entry(entry_idx as usize)
            .flags
            .contains(EntryFlags::DIR);
        let rect = self.rename_edit_rect(view_idx);
        if self
            .inline_edit
            .open(
                self.hwnd,
                rect,
                self.dpi,
                self.theme,
                InlineEditMode::Rename {
                    target_idx: view_idx,
                    is_dir,
                },
                &name,
            )
            .is_ok()
        {
            self.renaming_item_name = Some(name);
            self.nav_bar.address_editing = false;
            self.nav_bar.search_editing = false;
            self.invalidate();
        }
    }

    fn close_inline_edit(&mut self) {
        if self.inline_edit.is_open() {
            self.inline_edit.close();
        }
        self.renaming_item_name = None;
        self.nav_bar.address_editing = false;
        self.nav_bar.search_editing = false;
    }

    fn has_active_drag(&self) -> bool {
        self.dragging_nav_splitter
            || self.dragging_details_splitter
            || self.dragging_tab
            || self.viewport.is_resizing_column()
            || self.viewport.is_marquee_active()
            || self.viewport.scrollbar.dragging
            || self.nav_pane.scrollbar.dragging
            || self.home_view.scrollbar.dragging
            || self.details_pane.scrollbar.dragging
            || self.pending_item_drag.is_some()
    }

    fn cancel_active_drags(&mut self) {
        self.dragging_nav_splitter = false;
        self.dragging_details_splitter = false;
        self.dragging_tab = false;
        self.tab_bar.end_drag();
        self.viewport.end_column_resize();
        self.viewport.end_marquee();
        self.viewport.scrollbar.on_mouse_up();
        self.nav_pane.on_mouse_up();
        self.home_view.on_mouse_up();
        self.details_pane.on_mouse_up();
        self.pending_item_drag = None;
        self.tab_bar.pressed = None;
        self.nav_bar.pressed = None;
        self.command_bar.pressed = None;
        self.status_bar.pressed = None;
        self.hover_cursor_resize = false;
    }

    fn start_search(&mut self, query_raw: String) {
        let tab_idx = self.tab_bar.active_idx;
        let trimmed = query_raw.trim().to_string();
        self.tab_bar.tabs[tab_idx].search_query = query_raw;

        if trimmed.is_empty() {
            self.tab_bar.tabs[tab_idx].search_active = false;
            self.tab_bar.tabs[tab_idx].cancel_background_work();
            self.start_load_for_tab(tab_idx, false);
            return;
        }

        match self.tab_bar.tabs[tab_idx].location.clone() {
            Location::Path(root) => {
                self.tab_bar.tabs[tab_idx].cancel_background_work();
                self.tab_bar.tabs[tab_idx].search_active = true;
                self.tab_bar.tabs[tab_idx].snapshot = DirSnapshot::new();
                self.tab_bar.tabs[tab_idx].view_indices.clear();
                self.tab_bar.tabs[tab_idx].selection.clear();
                self.tab_extras[tab_idx].loading = true;
                self.bump_tab_selection_version(tab_idx);
                let gen = self.tab_bar.tabs[tab_idx].next_generation();
                let tab_id = self.tab_extras[tab_idx].tab_id;
                self.last_prefetch_key = None;
                self.shared
                    .borrow()
                    .icon_cache
                    .set_scope_min_generation(tab_id, gen);
                let parsed = parse_search_query(&trimmed);
                let cancel = Arc::new(AtomicBool::new(false));
                let (mailbox, tab_routes) = {
                    let s = self.shared.borrow();
                    (Arc::clone(&s.mailbox), Arc::clone(&s.tab_routes))
                };
                let handle = start_recursive_search(
                    root,
                    parsed,
                    gen,
                    cancel,
                    Box::new(move |g, snap, done| {
                        if let Ok(mut mb) = mailbox.lock() {
                            mb.search_batches.push_back(SearchBatchCompletion {
                                tab_id,
                                generation: g,
                                snapshot: snap,
                                done,
                            });
                        }
                        SharedAppContext::wake_tab(
                            &tab_routes,
                            tab_id,
                            WM_APP_DRAIN_CMDS,
                            WPARAM(0),
                        );
                    }),
                );
                self.tab_bar.tabs[tab_idx].search_handle = Some(handle);
                self.sync_ui_from_active_tab();
            }
            Location::RecycleBin | Location::Network | Location::LanShare { .. } => {
                self.tab_bar.tabs[tab_idx].search_active = true;
                self.rebuild_tab_view_indices(tab_idx);
                self.sync_ui_from_active_tab();
            }
            Location::Home | Location::ThisPc => {}
        }
        self.invalidate();
    }

    fn selected_filesystem_paths(&self) -> Vec<PathBuf> {
        let tab = self.active_tab();
        let Location::Path(ref base_dir) = tab.location else {
            return Vec::new();
        };
        let mut sorted_vis: Vec<usize> = tab.selection.iter().copied().collect();
        sorted_vis.sort_unstable();
        sorted_vis
            .into_iter()
            .filter_map(|vi| tab.view_indices.get(vi))
            .filter_map(|&ei| ViewportState::entry_full_path(Some(base_dir), &tab.snapshot, ei as usize))
            .collect()
    }

    fn selected_recycle_items(&self) -> Vec<RecycleItem> {
        let tab = self.active_tab();
        let extra = self.active_extra();
        let mut sorted_vis: Vec<usize> = tab.selection.iter().copied().collect();
        sorted_vis.sort_unstable();
        sorted_vis
            .into_iter()
            .filter_map(|vi| tab.view_indices.get(vi))
            .filter_map(|&ei| extra.recycle_items.get(ei as usize).cloned())
            .collect()
    }

    fn share_menu_target_dir(&self) -> Option<PathBuf> {
        let selected = self.selected_filesystem_paths();
        if selected.len() == 1 && selected[0].is_dir() {
            return Some(selected[0].clone());
        }
        if let Location::Path(ref dir) = self.active_tab().location {
            Some(dir.clone())
        } else {
            None
        }
    }

    fn selected_remote_names(&self, include_dirs: bool) -> Vec<String> {
        let tab = self.active_tab();
        let mut sorted_vis: Vec<usize> = tab.selection.iter().copied().collect();
        sorted_vis.sort_unstable();
        sorted_vis
            .into_iter()
            .filter_map(|vi| tab.view_indices.get(vi))
            .filter_map(|&ei| {
                let is_dir = tab.snapshot.entry(ei as usize).flags.contains(EntryFlags::DIR);
                if include_dirs || !is_dir {
                    Some(tab.snapshot.name_str(ei as usize).to_string())
                } else {
                    None
                }
            })
            .collect()
    }

    fn unique_remote_folder_name(&self) -> String {
        let snap = &self.active_tab().snapshot;
        let mut existing = HashSet::new();
        for i in 0..snap.len() {
            existing.insert(snap.name_str(i).to_ascii_lowercase());
        }
        if !existing.contains("new folder") {
            return "New folder".to_string();
        }
        for n in 2..10_000 {
            let cand = format!("New folder ({n})");
            if !existing.contains(&cand.to_ascii_lowercase()) {
                return cand;
            }
        }
        "New folder (10000)".to_string()
    }

    fn activate_selected_item(&mut self) {
        let loc = self.active_tab().location.clone();
        if Self::is_home_or_this_pc(&loc) {
            if let Some(id) = self.home_view.selected {
                if let Some(target) = self.home_view.card_location(id) {
                    self.navigate_active_to(target);
                }
            }
            return;
        }
        if matches!(loc, Location::Network) {
            let target = self
                .active_tab()
                .selection
                .iter()
                .next()
                .and_then(|&vi| self.active_tab().view_indices.get(vi))
                .and_then(|&ei| self.active_extra().network_targets.get(ei as usize))
                .cloned();
            if let Some(dest) = target {
                self.navigate_active_to(dest);
            }
            return;
        }
        if let Location::LanShare {
            addr,
            host_name,
            share_id,
            share_name,
            rel_path,
        } = loc
        {
            let tab = self.active_tab();
            if tab.selection.len() == 1 {
                if let Some(&vi) = tab.selection.iter().next() {
                    if let Some(&ei) = tab.view_indices.get(vi) {
                        let name = tab.snapshot.name_str(ei as usize).to_string();
                        let is_dir = tab
                            .snapshot
                            .entry(ei as usize)
                            .flags
                            .contains(EntryFlags::DIR);
                        if is_dir {
                            self.navigate_active_to(Location::LanShare {
                                addr,
                                host_name,
                                share_id,
                                share_name,
                                rel_path: join_rel_path(&rel_path, &name),
                            });
                        } else {
                            let tab_id = self.active_extra().tab_id;
                            let pin = self
                                .shared
                                .borrow()
                                .lan_pins
                                .get(&(addr.clone(), share_id.clone()))
                                .cloned();
                            self.shared.borrow().push_cmd(
                                ControllerCmd::ExecuteFileOp(FileOpCmd::LanOpenFile {
                                    tab_id,
                                    addr,
                                    share_id,
                                    rel_path,
                                    file_name: name,
                                    pin,
                                }),
                                Some(self.hwnd),
                            );
                        }
                    }
                }
            }
            return;
        }
        let Location::Path(ref base_dir) = loc else {
            return;
        };
        let tab = self.active_tab();
        if tab.selection.len() == 1 {
            if let Some(&vi) = tab.selection.iter().next() {
                if let Some(&ei) = tab.view_indices.get(vi) {
                    let entry = tab.snapshot.entry(ei as usize);
                    if let Some(full_path) =
                        ViewportState::entry_full_path(Some(base_dir), &tab.snapshot, ei as usize)
                    {
                        if entry.flags.contains(EntryFlags::DIR) {
                            self.navigate_active_to(Location::Path(full_path));
                        } else {
                            self.shared.borrow().push_cmd(
                                ControllerCmd::ExecuteFileOp(FileOpCmd::OpenPath {
                                    hwnd: self.hwnd,
                                    path: full_path,
                                    verb: None,
                                }),
                                Some(self.hwnd),
                            );
                        }
                    }
                }
            }
        } else {
            for p in self.selected_filesystem_paths() {
                self.shared.borrow().push_cmd(
                    ControllerCmd::ExecuteFileOp(FileOpCmd::OpenPath {
                        hwnd: self.hwnd,
                        path: p,
                        verb: None,
                    }),
                    Some(self.hwnd),
                );
            }
        }
    }

    fn toggle_details_pane(&mut self) {
        self.show_details_pane = !self.show_details_pane;
        {
            let mut s = self.shared.borrow_mut();
            s.config.show_details_pane = self.show_details_pane;
        }
        self.layout = LayoutMetrics::compute(
            self.layout.width_dip,
            self.layout.height_dip,
            self.nav_width_dip,
            self.details_width_dip,
            self.show_details_pane,
        );
        self.recompute_all_layouts();
        self.sync_ui_from_active_tab();
        let (nw, dw, sd) = (self.nav_width_dip, self.details_width_dip, self.show_details_pane);
        self.shared.borrow().push_cmd(
            ControllerCmd::SyncPaneWidths {
                hwnd: self.hwnd,
                nav_width_dip: nw,
                details_width_dip: dw,
                show_details_pane: sd,
            },
            Some(self.hwnd),
        );
        self.shared
            .borrow()
            .push_cmd(ControllerCmd::SaveConfig, Some(self.hwnd));
        self.invalidate();
    }

    fn set_view_mode(&mut self, vm: ViewMode) {
        self.active_tab_mut().view_mode = vm;
        self.last_prefetch_key = None;
        self.save_active_folder_prefs();
        self.sync_ui_from_active_tab();
        self.invalidate();
    }

    fn set_sort(&mut self, col: SortColumn, order: Option<SortOrder>) {
        let tab_idx = self.tab_bar.active_idx;
        let next_order = match order {
            Some(o) => o,
            None => {
                if self.tab_bar.tabs[tab_idx].sort_col == col {
                    if self.tab_bar.tabs[tab_idx].sort_order == SortOrder::Ascending {
                        SortOrder::Descending
                    } else {
                        SortOrder::Ascending
                    }
                } else {
                    SortOrder::Ascending
                }
            }
        };
        self.tab_bar.tabs[tab_idx].sort_col = col;
        self.tab_bar.tabs[tab_idx].sort_order = next_order;
        self.rebuild_tab_view_indices(tab_idx);
        self.tab_bar.tabs[tab_idx].selection.clear();
        self.bump_tab_selection_version(tab_idx);
        self.last_prefetch_key = None;
        self.save_active_folder_prefs();
        self.sync_ui_from_active_tab();
        self.invalidate();
    }

    fn trigger_properties(&self) {
        let paths = self.selected_filesystem_paths();
        let target = if let Some(first) = paths.into_iter().next() {
            Some(first)
        } else if let Location::Path(ref dir) = self.active_tab().location {
            Some(dir.clone())
        } else {
            None
        };
        if let Some(path) = target {
            self.shared.borrow().push_cmd(
                ControllerCmd::ExecuteFileOp(FileOpCmd::OpenPath {
                    hwnd: self.hwnd,
                    path,
                    verb: Some("properties".to_string()),
                }),
                Some(self.hwnd),
            );
        }
    }

    fn trigger_command_action(&mut self, id: CommandId) {
        match id {
            CommandId::New => {
                if let Some(rect) = self.command_bar.button_rect(CommandId::New) {
                    let pt = client_dip_to_screen_pt(self.hwnd, rect.x, rect.bottom() + 2.0, self.dpi);
                    let items = FluentPopupMenu::build_new_menu();
                    self.shared.borrow().push_cmd(
                        ControllerCmd::OpenPopup {
                            hwnd: self.hwnd,
                            kind: PopupKind::CommandNew,
                            anchor_x_px: pt.x,
                            anchor_y_px: pt.y,
                            items,
                            open_cmd_btn: Some(CommandId::New),
                        },
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::Cut => {
                let paths = self.selected_filesystem_paths();
                if !paths.is_empty() {
                    self.shared.borrow().push_cmd(
                        ControllerCmd::ExecuteFileOp(FileOpCmd::CopyToClipboard {
                            hwnd: self.hwnd,
                            paths,
                            effect: ClipboardEffect::Move,
                        }),
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::Copy => {
                if let Location::LanShare {
                    addr,
                    share_id,
                    rel_path,
                    ..
                } = self.active_tab().location.clone()
                {
                    let file_names = self.selected_remote_names(false);
                    if !file_names.is_empty() {
                        let tab_id = self.active_extra().tab_id;
                        let pin = self
                            .shared
                            .borrow()
                            .lan_pins
                            .get(&(addr.clone(), share_id.clone()))
                            .cloned();
                        self.shared.borrow().push_cmd(
                            ControllerCmd::ExecuteFileOp(FileOpCmd::LanCopyToClipboard {
                                tab_id,
                                addr,
                                share_id,
                                rel_path,
                                file_names,
                                pin,
                            }),
                            Some(self.hwnd),
                        );
                    }
                    return;
                }
                let paths = self.selected_filesystem_paths();
                if !paths.is_empty() {
                    self.shared.borrow().push_cmd(
                        ControllerCmd::ExecuteFileOp(FileOpCmd::CopyToClipboard {
                            hwnd: self.hwnd,
                            paths,
                            effect: ClipboardEffect::Copy,
                        }),
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::Paste => {
                if let Location::Path(dest_dir) = self.active_tab().location.clone() {
                    let tab_id = self.active_extra().tab_id;
                    self.shared.borrow().push_cmd(
                        ControllerCmd::ExecuteFileOp(FileOpCmd::Paste {
                            hwnd: self.hwnd,
                            tab_id,
                            dest_dir,
                        }),
                        Some(self.hwnd),
                    );
                } else if let Location::LanShare {
                    addr,
                    share_id,
                    rel_path,
                    ..
                } = self.active_tab().location.clone()
                {
                    if self.active_extra().lan_writable {
                        if let Some((paths, _)) = read_paths_from_clipboard() {
                            let tab_id = self.active_extra().tab_id;
                            let pin = self
                                .shared
                                .borrow()
                                .lan_pins
                                .get(&(addr.clone(), share_id.clone()))
                                .cloned();
                            self.shared.borrow().push_cmd(
                                ControllerCmd::ExecuteFileOp(FileOpCmd::LanUploadPaths {
                                    tab_id,
                                    addr,
                                    share_id,
                                    rel_path,
                                    paths,
                                    pin,
                                }),
                                Some(self.hwnd),
                            );
                        }
                    }
                }
            }
            CommandId::Rename => self.open_rename_edit(),
            CommandId::Delete => self.trigger_delete(false),
            CommandId::Restore => {
                let items = self.selected_recycle_items();
                if !items.is_empty() {
                    let tab_id = self.active_extra().tab_id;
                    self.shared.borrow().push_cmd(
                        ControllerCmd::ExecuteFileOp(FileOpCmd::RestoreRecycle {
                            hwnd: self.hwnd,
                            tab_id,
                            items,
                        }),
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::EmptyRecycleBin => {
                let tab_id = self.active_extra().tab_id;
                self.shared.borrow().push_cmd(
                    ControllerCmd::ExecuteFileOp(FileOpCmd::EmptyRecycle {
                        hwnd: self.hwnd,
                        tab_id,
                    }),
                    Some(self.hwnd),
                );
            }
            CommandId::Share => {
                if let Some(rect) = self.command_bar.button_rect(CommandId::Share) {
                    let pt = client_dip_to_screen_pt(self.hwnd, rect.x, rect.bottom() + 2.0, self.dpi);
                    let items = match self.active_tab().location {
                        Location::Path(_) => {
                            let target = self.share_menu_target_dir();
                            let s = self.shared.borrow();
                            let existing = target
                                .as_deref()
                                .and_then(|p| s.lan_service.find_share_by_path(p));
                            let local_addr = s.lan_service.local_addr_display();
                            FluentPopupMenu::build_share_menu_local(existing.as_ref(), &local_addr)
                        }
                        Location::LanShare { .. } => FluentPopupMenu::build_share_menu_remote(
                            self.active_extra().lan_writable,
                            !self.active_tab().selection.is_empty(),
                        ),
                        _ => FluentPopupMenu::build_share_menu_network(),
                    };
                    self.shared.borrow().push_cmd(
                        ControllerCmd::OpenPopup {
                            hwnd: self.hwnd,
                            kind: PopupKind::CommandShare,
                            anchor_x_px: pt.x,
                            anchor_y_px: pt.y,
                            items,
                            open_cmd_btn: Some(CommandId::Share),
                        },
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::Sort => {
                if let Some(rect) = self.command_bar.button_rect(CommandId::Sort) {
                    let pt = client_dip_to_screen_pt(self.hwnd, rect.x, rect.bottom() + 2.0, self.dpi);
                    let tab = self.active_tab();
                    let items = FluentPopupMenu::build_sort_menu(
                        tab.sort_col,
                        tab.sort_order,
                        matches!(tab.location, Location::RecycleBin),
                    );
                    self.shared.borrow().push_cmd(
                        ControllerCmd::OpenPopup {
                            hwnd: self.hwnd,
                            kind: PopupKind::CommandSort,
                            anchor_x_px: pt.x,
                            anchor_y_px: pt.y,
                            items,
                            open_cmd_btn: Some(CommandId::Sort),
                        },
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::View => {
                if let Some(rect) = self.command_bar.button_rect(CommandId::View) {
                    let pt = client_dip_to_screen_pt(self.hwnd, rect.x, rect.bottom() + 2.0, self.dpi);
                    let items = FluentPopupMenu::build_view_menu(
                        self.active_tab().view_mode,
                        self.show_details_pane,
                    );
                    self.shared.borrow().push_cmd(
                        ControllerCmd::OpenPopup {
                            hwnd: self.hwnd,
                            kind: PopupKind::CommandView,
                            anchor_x_px: pt.x,
                            anchor_y_px: pt.y,
                            items,
                            open_cmd_btn: Some(CommandId::View),
                        },
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::More => {
                if let Some(rect) = self.command_bar.button_rect(CommandId::More) {
                    let pt = client_dip_to_screen_pt(self.hwnd, rect.x, rect.bottom() + 2.0, self.dpi);
                    let (sh, se, cu) = {
                        let s = self.shared.borrow();
                        (
                            s.config.show_hidden,
                            s.config.show_extensions,
                            s.config.check_updates_on_startup,
                        )
                    };
                    let items = FluentPopupMenu::build_more_menu(sh, se, cu);
                    self.shared.borrow().push_cmd(
                        ControllerCmd::OpenPopup {
                            hwnd: self.hwnd,
                            kind: PopupKind::CommandMore,
                            anchor_x_px: pt.x,
                            anchor_y_px: pt.y,
                            items,
                            open_cmd_btn: Some(CommandId::More),
                        },
                        Some(self.hwnd),
                    );
                }
            }
            CommandId::DetailsPane => self.toggle_details_pane(),
        }
    }

    fn trigger_delete(&mut self, permanent: bool) {
        if matches!(self.active_tab().location, Location::RecycleBin) {
            let items = self.selected_recycle_items();
            if !items.is_empty() {
                let tab_id = self.active_extra().tab_id;
                self.shared.borrow().push_cmd(
                    ControllerCmd::ExecuteFileOp(FileOpCmd::DeleteRecycle {
                        hwnd: self.hwnd,
                        tab_id,
                        items,
                    }),
                    Some(self.hwnd),
                );
            }
            return;
        }
        if let Location::LanShare {
            addr,
            share_id,
            rel_path,
            ..
        } = self.active_tab().location.clone()
        {
            if self.active_extra().lan_writable {
                let names = self.selected_remote_names(true);
                if !names.is_empty() {
                    let rel_paths: Vec<String> = names
                        .into_iter()
                        .map(|n| join_rel_path(&rel_path, &n))
                        .collect();
                    let tab_id = self.active_extra().tab_id;
                    let pin = self
                        .shared
                        .borrow()
                        .lan_pins
                        .get(&(addr.clone(), share_id.clone()))
                        .cloned();
                    self.shared.borrow().push_cmd(
                        ControllerCmd::ExecuteFileOp(FileOpCmd::LanDelete {
                            tab_id,
                            addr,
                            share_id,
                            rel_paths,
                            pin,
                        }),
                        Some(self.hwnd),
                    );
                }
            }
            return;
        }
        let paths = self.selected_filesystem_paths();
        if !paths.is_empty() {
            let tab_id = self.active_extra().tab_id;
            self.shared.borrow().push_cmd(
                ControllerCmd::ExecuteFileOp(FileOpCmd::Delete {
                    hwnd: self.hwnd,
                    tab_id,
                    paths,
                    permanent,
                }),
                Some(self.hwnd),
            );
        }
    }

    fn handle_inline_edit_events(&mut self) {
        let mut events = Vec::new();
        while let Some(ev) = self.inline_edit.pop_event() {
            events.push(ev);
        }
        for ev in events {
            match ev {
                InlineEditEvent::CommitAddress(raw) => {
                    self.close_inline_edit();
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                    }
                    if let Some(target) = parse_address_input(&raw) {
                        self.navigate_active_to(target);
                    }
                }
                InlineEditEvent::CommitSearch(q) => {
                    self.close_inline_edit();
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                    }
                    self.start_search(q);
                }
                InlineEditEvent::SearchTextChanged(q) => {
                    self.start_search(q);
                }
                InlineEditEvent::CommitRename { target_idx, new_name } => {
                    self.close_inline_edit();
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                    }
                    let tab_id = self.active_extra().tab_id;
                    if let Location::Path(ref base_dir) = self.active_tab().location {
                        if let Some(&ei) = self.active_tab().view_indices.get(target_idx) {
                            if let Some(old_path) = ViewportState::entry_full_path(
                                Some(base_dir),
                                &self.active_tab().snapshot,
                                ei as usize,
                            ) {
                                self.shared.borrow().push_cmd(
                                    ControllerCmd::ExecuteFileOp(FileOpCmd::Rename {
                                        hwnd: self.hwnd,
                                        tab_id,
                                        item_path: old_path,
                                        new_name,
                                    }),
                                    Some(self.hwnd),
                                );
                            }
                        }
                    } else if let Location::LanShare {
                        addr,
                        share_id,
                        rel_path,
                        ..
                    } = self.active_tab().location.clone()
                    {
                        if self.active_extra().lan_writable {
                            if let Some(&ei) = self.active_tab().view_indices.get(target_idx) {
                                let old_name =
                                    self.active_tab().snapshot.name_str(ei as usize).to_string();
                                let pin = self
                                    .shared
                                    .borrow()
                                    .lan_pins
                                    .get(&(addr.clone(), share_id.clone()))
                                    .cloned();
                                self.shared.borrow().push_cmd(
                                    ControllerCmd::ExecuteFileOp(FileOpCmd::LanRename {
                                        tab_id,
                                        addr,
                                        share_id,
                                        rel_path: join_rel_path(&rel_path, &old_name),
                                        new_name,
                                        pin,
                                    }),
                                    Some(self.hwnd),
                                );
                            }
                        }
                    }
                }
                InlineEditEvent::ValidationFailed(_) => {
                    self.invalidate();
                }
                InlineEditEvent::Cancelled => {
                    self.close_inline_edit();
                    unsafe {
                        let _ = SetFocus(Some(self.hwnd));
                    }
                    self.invalidate();
                }
            }
        }
    }

    fn handle_key_shortcut(&mut self, vk: u16, ctrl: bool, shift: bool, alt: bool) -> bool {
        // Global shortcuts
        if ctrl && !alt {
            match vk {
                x if x == b'T' as u16 => {
                    self.add_and_activate_tab(Location::Home);
                    return true;
                }
                x if x == b'W' as u16 => {
                    let idx = self.tab_bar.active_idx;
                    self.close_tab_or_window(idx);
                    return true;
                }
                x if x == VK_TAB.0 => {
                    self.cycle_tab(shift);
                    return true;
                }
                x if x == b'L' as u16 => {
                    self.open_address_edit();
                    return true;
                }
                x if x == b'F' as u16 || x == b'E' as u16 => {
                    self.open_search_edit();
                    return true;
                }
                x if x == b'N' as u16 && !shift => {
                    let loc = self.active_tab().location.clone();
                    self.shared
                        .borrow()
                        .push_cmd(ControllerCmd::NewWindow(loc), Some(self.hwnd));
                    return true;
                }
                x if x == b'N' as u16 && shift => {
                    if let Location::Path(parent) = self.active_tab().location.clone() {
                        let tab_id = self.active_extra().tab_id;
                        self.shared.borrow().push_cmd(
                            ControllerCmd::ExecuteFileOp(FileOpCmd::NewFolder {
                                hwnd: self.hwnd,
                                tab_id,
                                parent,
                            }),
                            Some(self.hwnd),
                        );
                    } else if let Location::LanShare {
                        addr,
                        share_id,
                        rel_path,
                        ..
                    } = self.active_tab().location.clone()
                    {
                        if self.active_extra().lan_writable {
                            let tab_id = self.active_extra().tab_id;
                            let folder_name = self.unique_remote_folder_name();
                            let pin = self
                                .shared
                                .borrow()
                                .lan_pins
                                .get(&(addr.clone(), share_id.clone()))
                                .cloned();
                            self.shared.borrow().push_cmd(
                                ControllerCmd::ExecuteFileOp(FileOpCmd::LanCreateDir {
                                    tab_id,
                                    addr,
                                    share_id,
                                    rel_path: join_rel_path(&rel_path, &folder_name),
                                    pin,
                                }),
                                Some(self.hwnd),
                            );
                        }
                    }
                    return true;
                }
                x if x == b'X' as u16 => {
                    self.trigger_command_action(CommandId::Cut);
                    return true;
                }
                x if x == b'C' as u16 => {
                    self.trigger_command_action(CommandId::Copy);
                    return true;
                }
                x if x == b'V' as u16 => {
                    self.trigger_command_action(CommandId::Paste);
                    return true;
                }
                x if x == b'A' as u16
                    && !Self::is_home_or_this_pc(&self.active_tab().location) =>
                {
                    let idx = self.tab_bar.active_idx;
                    let item_count = self.tab_bar.tabs[idx].view_indices.len();
                    let ModelParts {
                        tab_bar, viewport, ..
                    } = split_model(self);
                    viewport.select_all(item_count, &mut tab_bar.tabs[idx].selection);
                    self.bump_tab_selection_version(idx);
                    self.sync_ui_from_active_tab();
                    return true;
                }
                _ => {}
            }
        }

        if alt && !ctrl {
            match vk {
                x if x == b'D' as u16 => {
                    self.open_address_edit();
                    return true;
                }
                x if x == VK_RETURN.0 && !shift => {
                    self.trigger_properties();
                    return true;
                }
                x if x == VK_LEFT.0 => {
                    self.go_back();
                    return true;
                }
                x if x == VK_RIGHT.0 => {
                    self.go_forward();
                    return true;
                }
                x if x == VK_UP.0 => {
                    self.go_up();
                    return true;
                }
                x if x == b'P' as u16 && shift => {
                    self.toggle_details_pane();
                    return true;
                }
                _ => {}
            }
        }

        if !ctrl && !alt {
            match vk {
                x if x == VK_F2.0 => {
                    self.open_rename_edit();
                    return true;
                }
                x if x == VK_F5.0 => {
                    self.refresh_active_tab();
                    return true;
                }
                x if x == VK_DELETE.0 => {
                    self.trigger_delete(shift);
                    return true;
                }
                x if x == VK_RETURN.0 => {
                    self.activate_selected_item();
                    return true;
                }
                x if x == VK_BACK.0 => {
                    self.go_up();
                    return true;
                }
                x if x == VK_ESCAPE.0 => {
                    if let Some(p) = self.active_popup.take() {
                        p.close();
                        return true;
                    }
                    if self.active_tab().search_active {
                        self.start_search(String::new());
                        return true;
                    }
                    if !self.active_tab().selection.is_empty() {
                        let idx = self.tab_bar.active_idx;
                        self.active_tab_mut().selection.clear();
                        self.bump_tab_selection_version(idx);
                        self.sync_ui_from_active_tab();
                        return true;
                    }
                }
                x if x == VK_APPS.0 || (x == VK_F10.0 && shift) => {
                    let loc = self.active_tab().location.clone();
                    if let Location::Path(dir) = loc {
                        let paths = self.selected_filesystem_paths();
                        let target_paths = if paths.is_empty() { vec![dir] } else { paths };
                        let pt = self
                            .viewport
                            .focused_idx
                            .map(|fi| {
                                let r = self.viewport.item_rect(fi);
                                client_dip_to_screen_pt(self.hwnd, r.x + 24.0, r.bottom(), self.dpi)
                            })
                            .unwrap_or_else(|| {
                                client_dip_to_screen_pt(
                                    self.hwnd,
                                    self.layout.viewport.x + 40.0,
                                    self.layout.viewport.y + 40.0,
                                    self.dpi,
                                )
                            });
                        self.shared.borrow().push_cmd(
                            ControllerCmd::OpenShellContextMenu {
                                hwnd: self.hwnd,
                                paths: target_paths,
                                screen_pt: pt,
                            },
                            Some(self.hwnd),
                        );
                        return true;
                    }
                }
                y if (y == VK_UP.0
                    || y == VK_DOWN.0
                    || y == VK_LEFT.0
                    || y == VK_RIGHT.0
                    || y == VK_HOME.0
                    || y == VK_END.0
                    || y == VK_PRIOR.0
                    || y == VK_NEXT.0)
                    && !Self::is_home_or_this_pc(&self.active_tab().location) =>
                {
                    let idx = self.tab_bar.active_idx;
                    let item_count = self.tab_bar.tabs[idx].view_indices.len();
                    let moved = {
                        let ModelParts {
                            tab_bar, viewport, ..
                        } = split_model(self);
                        viewport.navigate_key(
                            vk,
                            shift,
                            ctrl,
                            item_count,
                            &mut tab_bar.tabs[idx].selection,
                        )
                    };
                    if moved {
                        self.bump_tab_selection_version(idx);
                        self.save_active_scroll();
                        self.trigger_visible_thumbnails_if_needed();
                        self.sync_ui_from_active_tab();
                        return true;
                    }
                }
                _ => {}
            }
        }

        false
    }

    fn invalidate(&self) {
        if !self.hwnd.is_invalid() {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }
}

struct ExplorerWindowHandler {
    model: Rc<RefCell<WindowModel>>,
}

impl ExplorerWindowHandler {
    fn handle_mouse_down(
        m: &mut WindowModel,
        button: MouseButton,
        x_dip: f32,
        y_dip: f32,
        modifiers: u32,
        click_count: u32,
    ) -> bool {
        unsafe {
            let _ = SetFocus(Some(m.hwnd));
        }
        if m.inline_edit.is_open() {
            m.close_inline_edit();
        }
        if let Some(p) = m.active_popup.take() {
            p.close();
        }
        m.command_bar.open_menu = None;

        let ctrl = (modifiers & 0x0008) != 0 || is_key_down(VK_CONTROL.0);
        let shift = (modifiers & 0x0004) != 0 || is_key_down(VK_SHIFT.0);

        // Middle click on tab closes it
        if button == MouseButton::Middle && m.layout.tab_strip.contains(x_dip, y_dip) {
            if let TabHit::Tab(idx) = m.tab_bar.hit_test(x_dip, y_dip) {
                m.close_tab_or_window(idx);
                return true;
            }
            return false;
        }

        // Right click handling
        if button == MouseButton::Right {
            if m.layout.nav_bar.contains(x_dip, y_dip) {
                match m.nav_bar.hit_test(x_dip, y_dip) {
                    Some(NavHit::Back) if !m.active_tab().back.is_empty() => {
                        let entries: Vec<(String, Location)> = m
                            .active_tab()
                            .back
                            .iter()
                            .rev()
                            .take(10)
                            .map(|l| (location_title(l), l.clone()))
                            .collect();
                        let pt = client_dip_to_screen_pt(
                            m.hwnd,
                            m.nav_bar.back_rect.x,
                            m.nav_bar.back_rect.bottom() + 2.0,
                            m.dpi,
                        );
                        m.shared.borrow().push_cmd(
                            ControllerCmd::OpenPopup {
                                hwnd: m.hwnd,
                                kind: PopupKind::History,
                                anchor_x_px: pt.x,
                                anchor_y_px: pt.y,
                                items: FluentPopupMenu::build_history_menu(&entries),
                                open_cmd_btn: None,
                            },
                            Some(m.hwnd),
                        );
                        return true;
                    }
                    Some(NavHit::Forward) if !m.active_tab().forward.is_empty() => {
                        let entries: Vec<(String, Location)> = m
                            .active_tab()
                            .forward
                            .iter()
                            .rev()
                            .take(10)
                            .map(|l| (location_title(l), l.clone()))
                            .collect();
                        let pt = client_dip_to_screen_pt(
                            m.hwnd,
                            m.nav_bar.forward_rect.x,
                            m.nav_bar.forward_rect.bottom() + 2.0,
                            m.dpi,
                        );
                        m.shared.borrow().push_cmd(
                            ControllerCmd::OpenPopup {
                                hwnd: m.hwnd,
                                kind: PopupKind::History,
                                anchor_x_px: pt.x,
                                anchor_y_px: pt.y,
                                items: FluentPopupMenu::build_history_menu(&entries),
                                open_cmd_btn: None,
                            },
                            Some(m.hwnd),
                        );
                        return true;
                    }
                    _ => {}
                }
            }

            if m.layout.nav_pane.contains(x_dip, y_dip) {
                if let Some(NavPaneHit::Row(vis_idx)) = m.nav_pane.hit_test(x_dip, y_dip) {
                    let node_id = m.nav_pane.visible_ids[vis_idx];
                    if let NavNodeTarget::Location(Location::Path(ref p)) = m.nav_pane.nodes[node_id].target {
                        let screen_pt = client_dip_to_screen_pt(m.hwnd, x_dip, y_dip, m.dpi);
                        m.shared.borrow().push_cmd(
                            ControllerCmd::OpenShellContextMenu {
                                hwnd: m.hwnd,
                                paths: vec![p.clone()],
                                screen_pt,
                            },
                            Some(m.hwnd),
                        );
                        return true;
                    }
                }
            }

            if m.layout.viewport.contains(x_dip, y_dip) {
                let loc = m.active_tab().location.clone();
                let screen_pt = client_dip_to_screen_pt(m.hwnd, x_dip, y_dip, m.dpi);
                if WindowModel::is_home_or_this_pc(&loc) {
                    if let Some(HomeViewHit::Card(id)) = m.home_view.hit_test(x_dip, y_dip) {
                        m.home_view.selected = Some(id);
                        if let Some(p) = m.home_view.card_path(id).cloned() {
                            m.shared.borrow().push_cmd(
                                ControllerCmd::OpenShellContextMenu {
                                    hwnd: m.hwnd,
                                    paths: vec![p],
                                    screen_pt,
                                },
                                Some(m.hwnd),
                            );
                        }
                        m.sync_ui_from_active_tab();
                        return true;
                    }
                    return false;
                }

                let item_count = m.active_tab().view_indices.len();
                match m.viewport.hit_test(x_dip, y_dip, item_count) {
                    Some(ViewportHit::Item(view_idx)) => {
                        if !m.active_tab().selection.contains(&view_idx) {
                            let idx = m.tab_bar.active_idx;
                            let ModelParts {
                                tab_bar, viewport, ..
                            } = split_model(m);
                            viewport.click_item(view_idx, false, false, &mut tab_bar.tabs[idx].selection);
                            m.sync_ui_from_active_tab();
                        }
                        if matches!(loc, Location::RecycleBin) {
                            let has_sel = !m.active_tab().selection.is_empty();
                            m.shared.borrow().push_cmd(
                                ControllerCmd::OpenRecycleContextMenu {
                                    hwnd: m.hwnd,
                                    screen_pt,
                                    has_selection: has_sel,
                                    item_count,
                                },
                                Some(m.hwnd),
                            );
                        } else {
                            let paths = m.selected_filesystem_paths();
                            if !paths.is_empty() {
                                m.shared.borrow().push_cmd(
                                    ControllerCmd::OpenShellContextMenu {
                                        hwnd: m.hwnd,
                                        paths,
                                        screen_pt,
                                    },
                                    Some(m.hwnd),
                                );
                            }
                        }
                        return true;
                    }
                    Some(ViewportHit::Background) => {
                        m.active_tab_mut().selection.clear();
                        m.sync_ui_from_active_tab();
                        if let Location::Path(dir) = loc {
                            m.shared.borrow().push_cmd(
                                ControllerCmd::OpenShellContextMenu {
                                    hwnd: m.hwnd,
                                    paths: vec![dir],
                                    screen_pt,
                                },
                                Some(m.hwnd),
                            );
                        } else if matches!(loc, Location::RecycleBin) {
                            m.shared.borrow().push_cmd(
                                ControllerCmd::OpenRecycleContextMenu {
                                    hwnd: m.hwnd,
                                    screen_pt,
                                    has_selection: false,
                                    item_count,
                                },
                                Some(m.hwnd),
                            );
                        }
                        return true;
                    }
                    _ => {}
                }
            }
            return false;
        }

        if button != MouseButton::Left {
            return false;
        }

        // Splitters
        if m.layout.nav_splitter.contains(x_dip, y_dip) {
            m.dragging_nav_splitter = true;
            return true;
        }
        if m.layout.details_pane.width > 0.0 && m.layout.details_splitter.contains(x_dip, y_dip) {
            m.dragging_details_splitter = true;
            return true;
        }

        // Tier 1: Tab bar
        if m.layout.tab_strip.contains(x_dip, y_dip) {
            let hit = m.tab_bar.hit_test(x_dip, y_dip);
            m.tab_bar.pressed = Some(hit);
            match hit {
                TabHit::Tab(idx) => {
                    m.switch_to_tab(idx);
                    m.tab_bar.begin_drag(idx, x_dip, y_dip);
                    m.dragging_tab = true;
                }
                TabHit::AddButton => {
                    m.add_and_activate_tab(Location::Home);
                }
                TabHit::CloseButton(idx) => {
                    m.close_tab_or_window(idx);
                }
                TabHit::Empty => {}
            }
            return true;
        }

        // Tier 2: Nav bar
        if m.layout.nav_bar.contains(x_dip, y_dip) {
            if let Some(hit) = m.nav_bar.hit_test(x_dip, y_dip) {
                m.nav_bar.pressed = Some(hit);
                match hit {
                    NavHit::Back => m.go_back(),
                    NavHit::Forward => m.go_forward(),
                    NavHit::Up => m.go_up(),
                    NavHit::Refresh => m.refresh_active_tab(),
                    NavHit::BreadcrumbLabel(i) => {
                        if let Some(seg) = m.nav_bar.segments.get(i).cloned() {
                            m.navigate_active_to(seg.target);
                        }
                    }
                    NavHit::BreadcrumbChevron(i) => {
                        if let Some(seg) = m.nav_bar.segments.get(i).cloned() {
                            let child_path = m.nav_bar.segments.get(i + 1).and_then(|next| {
                                if let Location::Path(ref p) = next.target {
                                    Some(p.clone())
                                } else {
                                    None
                                }
                            });
                            let pt = client_dip_to_screen_pt(
                                m.hwnd,
                                seg.chevron_rect.x,
                                seg.chevron_rect.bottom() + 2.0,
                                m.dpi,
                            );
                            match seg.target {
                                Location::ThisPc => {
                                    let drives = m.shared.borrow().drives.clone();
                                    let siblings: Vec<(String, Location, bool)> = drives
                                        .into_iter()
                                        .map(|d| {
                                            let p = PathBuf::from(&d.root);
                                            let is_cur = child_path.as_ref() == Some(&p);
                                            let label = if d.label.is_empty() {
                                                d.root.trim_end_matches('\\').to_string()
                                            } else {
                                                format!("{} ({})", d.label, d.root.trim_end_matches('\\'))
                                            };
                                            (label, Location::Path(p), is_cur)
                                        })
                                        .collect();
                                    if !siblings.is_empty() {
                                        m.shared.borrow().push_cmd(
                                            ControllerCmd::OpenPopup {
                                                hwnd: m.hwnd,
                                                kind: PopupKind::Sibling,
                                                anchor_x_px: pt.x,
                                                anchor_y_px: pt.y,
                                                items: FluentPopupMenu::build_sibling_menu(&siblings),
                                                open_cmd_btn: None,
                                            },
                                            Some(m.hwnd),
                                        );
                                    }
                                }
                                Location::Path(parent_path) => {
                                    m.shared.borrow().push_cmd(
                                        ControllerCmd::ExecuteFileOp(
                                            FileOpCmd::RequestBreadcrumbSubdirs {
                                                hwnd: m.hwnd,
                                                parent_path,
                                                current_child: child_path,
                                                anchor_x_px: pt.x,
                                                anchor_y_px: pt.y,
                                            },
                                        ),
                                        Some(m.hwnd),
                                    );
                                }
                                _ => {}
                            }
                        }
                    }
                    NavHit::BreadcrumbOverflow => {
                        let entries: Vec<(String, Location)> = m
                            .nav_bar
                            .overflow_segments
                            .iter()
                            .map(|s| (s.label.clone(), s.target.clone()))
                            .collect();
                        if !entries.is_empty() {
                            let pt = client_dip_to_screen_pt(
                                m.hwnd,
                                m.nav_bar.overflow_rect.x,
                                m.nav_bar.overflow_rect.bottom() + 2.0,
                                m.dpi,
                            );
                            m.shared.borrow().push_cmd(
                                ControllerCmd::OpenPopup {
                                    hwnd: m.hwnd,
                                    kind: PopupKind::History,
                                    anchor_x_px: pt.x,
                                    anchor_y_px: pt.y,
                                    items: FluentPopupMenu::build_history_menu(&entries),
                                    open_cmd_btn: None,
                                },
                                Some(m.hwnd),
                            );
                        }
                    }
                    NavHit::AddressBarBackground => m.open_address_edit(),
                    NavHit::SearchClear => {
                        m.close_inline_edit();
                        m.start_search(String::new());
                    }
                    NavHit::SearchBox => m.open_search_edit(),
                }
                return true;
            }
        }

        // Tier 3: Command bar
        if m.layout.command_bar.contains(x_dip, y_dip) {
            if let Some(id) = m.command_bar.hit_test(x_dip, y_dip) {
                if m.command_bar.is_enabled(id) {
                    m.command_bar.pressed = Some(id);
                    m.trigger_command_action(id);
                }
                return true;
            }
        }

        // Tier 4: Status bar
        if m.layout.status_bar.contains(x_dip, y_dip) {
            if let Some(hit) = m.status_bar.hit_test(x_dip, y_dip) {
                m.status_bar.pressed = Some(hit);
                match hit {
                    StatusBarHit::DetailsView => m.set_view_mode(ViewMode::Details),
                    StatusBarHit::LargeIconsView => m.set_view_mode(ViewMode::LargeIcons),
                }
                return true;
            }
        }

        // Left Nav Pane
        if m.layout.nav_pane.contains(x_dip, y_dip) {
            if let Some(action) = m.nav_pane.on_mouse_down(x_dip, y_dip) {
                match action {
                    NavPaneAction::None => {}
                    NavPaneAction::Navigate(loc) => m.navigate_active_to(loc),
                    NavPaneAction::OpenNetwork => {
                        m.shared.borrow().push_cmd(
                            ControllerCmd::ExecuteFileOp(FileOpCmd::OpenNetwork(m.hwnd)),
                            Some(m.hwnd),
                        );
                    }
                    NavPaneAction::RequestSubdirs { node_id, path } => {
                        let mailbox = Arc::clone(&m.shared.borrow().mailbox);
                        let alive = Arc::clone(&m.alive);
                        let hwnd_raw = hwnd_key(m.hwnd);
                        let _ = std::thread::Builder::new()
                            .name("nav-subdirs".to_string())
                            .spawn(move || {
                                let result = list_subdirs(&path);
                                if let Ok(mut mb) = mailbox.lock() {
                                    mb.subdirs.push_back(SubdirsCompletion {
                                        hwnd_raw,
                                        node_id,
                                        path,
                                        result,
                                    });
                                }
                                SharedAppContext::wake_window_if_alive(
                                    hwnd_raw,
                                    &alive,
                                    WM_APP_DRAIN_CMDS,
                                    WPARAM(0),
                                );
                            });
                    }
                }
            }
            return true;
        }

        // Details pane scrollbar
        if m.layout.details_pane.width > 0.0 && m.layout.details_pane.contains(x_dip, y_dip) {
            return m.details_pane.on_mouse_down(x_dip, y_dip);
        }

        // Workspace
        if m.layout.viewport.contains(x_dip, y_dip) {
            if WindowModel::is_home_or_this_pc(&m.active_tab().location) {
                let changed = m.home_view.on_mouse_down(x_dip, y_dip);
                if click_count >= 2 {
                    if let Some(HomeViewHit::Card(id)) = m.home_view.hit_test(x_dip, y_dip) {
                        if let Some(target) = m.home_view.card_location(id) {
                            m.navigate_active_to(target);
                            return true;
                        }
                    }
                }
                if changed {
                    let active_idx = m.tab_bar.active_idx;
                    m.bump_tab_selection_version(active_idx);
                    m.sync_ui_from_active_tab();
                }
                return true;
            }

            let item_count = m.active_tab().view_indices.len();
            match m.viewport.hit_test(x_dip, y_dip, item_count) {
                Some(ViewportHit::Scrollbar) => {
                    let body = m.viewport.body_rect();
                    let content_h = m.viewport.content_height(item_count);
                    let cur_scroll = m.viewport.scroll_offset;
                    if let Some(next_s) = m.viewport.scrollbar.on_mouse_down(
                        body,
                        x_dip,
                        y_dip,
                        content_h,
                        body.height,
                        cur_scroll,
                    ) {
                        m.viewport.scroll_offset = next_s;
                        m.save_active_scroll();
                        m.trigger_visible_thumbnails_if_needed();
                    }
                    return true;
                }
                Some(ViewportHit::ColumnDivider(col_idx)) => {
                    m.viewport.begin_column_resize(col_idx, x_dip);
                    return true;
                }
                Some(ViewportHit::ColumnHeader(col_idx)) => {
                    let col = m.viewport.column_for_index(col_idx);
                    m.set_sort(col, None);
                    return true;
                }
                Some(ViewportHit::Item(view_idx)) => {
                    if click_count >= 2 {
                        m.pending_item_drag = None;
                        let idx = m.tab_bar.active_idx;
                        let ModelParts {
                            tab_bar, viewport, ..
                        } = split_model(m);
                        viewport.click_item(view_idx, false, false, &mut tab_bar.tabs[idx].selection);
                        m.bump_tab_selection_version(idx);
                        m.activate_selected_item();
                        return true;
                    }
                    let already_selected = m.active_tab().selection.contains(&view_idx);
                    let multi = m.active_tab().selection.len() > 1;
                    let is_fs = matches!(m.active_tab().location, Location::Path(_));
                    if already_selected && !ctrl && !shift && multi && is_fs {
                        // Defer collapsing multi-selection until mouse-up in case user drags.
                        m.pending_item_drag = Some(PendingItemDrag {
                            view_idx,
                            start_x_dip: x_dip,
                            start_y_dip: y_dip,
                            collapse_on_up: true,
                            started: false,
                        });
                    } else {
                        let idx = m.tab_bar.active_idx;
                        let ModelParts {
                            tab_bar, viewport, ..
                        } = split_model(m);
                        viewport.click_item(view_idx, ctrl, shift, &mut tab_bar.tabs[idx].selection);
                        m.bump_tab_selection_version(idx);
                        m.sync_ui_from_active_tab();
                        if is_fs {
                            m.pending_item_drag = Some(PendingItemDrag {
                                view_idx,
                                start_x_dip: x_dip,
                                start_y_dip: y_dip,
                                collapse_on_up: false,
                                started: false,
                            });
                        }
                    }
                    return true;
                }
                Some(ViewportHit::Background) => {
                    let idx = m.tab_bar.active_idx;
                    if !ctrl {
                        m.active_tab_mut().selection.clear();
                        m.bump_tab_selection_version(idx);
                    }
                    let ModelParts {
                        tab_bar, viewport, ..
                    } = split_model(m);
                    viewport.begin_marquee(x_dip, y_dip, ctrl, &tab_bar.tabs[idx].selection);
                    m.sync_ui_from_active_tab();
                    return true;
                }
                None => {}
            }
        }

        false
    }
}

impl WindowEventHandler for ExplorerWindowHandler {
    fn on_paint(&mut self, ctx: &mut PaintContext<'_>) {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return;
        };
        m.hwnd = ctx.hwnd;
        m.dpi = ctx.dpi;
        m.theme = *ctx.theme;

        let layout = LayoutMetrics::compute(
            ctx.layout.width_dip,
            ctx.layout.height_dip,
            m.nav_width_dip,
            m.details_width_dip,
            m.show_details_pane,
        );
        if m.layout != layout {
            m.layout = layout;
            m.recompute_all_layouts();
        }

        // Paint workspace pane backgrounds & hairline separators using our up-to-date layout
        // (supports immediate live splitter drag and Details Pane toggle).
        ctx.rt.fill_rect(layout.nav_pane, ctx.theme.surface_secondary);
        ctx.rt.fill_rect(layout.nav_splitter, ctx.theme.surface_secondary);
        ctx.rt.fill_rect(layout.viewport, ctx.theme.surface_base);
        if layout.details_pane.width > 0.0 {
            ctx.rt.fill_rect(layout.details_splitter, ctx.theme.surface_secondary);
            ctx.rt.fill_rect(layout.details_pane, ctx.theme.surface_secondary);
        }
        ctx.rt.fill_rect(layout.status_bar, ctx.theme.surface_secondary);
        ctx.rt.draw_line(
            0.0,
            layout.command_bar.bottom(),
            layout.width_dip,
            layout.command_bar.bottom(),
            ctx.theme.border_hairline,
            1.0,
        );
        ctx.rt.draw_line(
            layout.nav_splitter.x,
            layout.nav_splitter.y,
            layout.nav_splitter.x,
            layout.nav_splitter.bottom(),
            ctx.theme.border_hairline,
            1.0,
        );
        if layout.details_pane.width > 0.0 {
            ctx.rt.draw_line(
                layout.details_splitter.x,
                layout.details_splitter.y,
                layout.details_splitter.x,
                layout.details_splitter.bottom(),
                ctx.theme.border_hairline,
                1.0,
            );
        }
        ctx.rt.draw_line(
            0.0,
            layout.status_bar.y,
            layout.width_dip,
            layout.status_bar.y,
            ctx.theme.border_hairline,
            1.0,
        );

        // Tier 1: Tab bar
        m.tab_bar
            .render(ctx.rt, ctx.graphics, ctx.theme, layout.tab_strip);

        // Tier 2: Nav bar
        m.nav_bar.render(ctx.rt, ctx.graphics, ctx.theme, &layout);

        // Tier 3: Command bar
        m.command_bar
            .render(ctx.rt, ctx.graphics, ctx.theme, layout.command_bar);

        // Left Nav Pane
        let active_loc = m.active_tab().location.clone();
        m.nav_pane
            .render(ctx.rt, ctx.graphics, ctx.theme, &active_loc);

        // Content Viewport or Home/ThisPC
        if WindowModel::is_home_or_this_pc(&active_loc) {
            m.home_view.render(ctx.rt, ctx.graphics, ctx.theme);
        } else {
            let icon_cache = Arc::clone(&m.shared.borrow().icon_cache);
            let focused = m.window_focused;
            let dpi = ctx.dpi;
            let base_dir = match active_loc {
                Location::Path(ref p) => Some(p.clone()),
                _ => None,
            };
            let idx = m.tab_bar.active_idx;
            let status_error = m.tab_extras[idx].status_error.clone();
            let sel_ver = m.tab_extras[idx].selection_version;
            let ModelParts {
                tab_bar,
                viewport,
                details_pane,
                status_bar,
                inline_edit,
                ..
            } = split_model(&mut m);
            let tab = &tab_bar.tabs[idx];
            viewport.render(
                ctx.rt,
                ctx.graphics,
                ctx.theme,
                &tab.snapshot,
                &tab.view_indices,
                &tab.selection,
                base_dir.as_deref(),
                &icon_cache,
                dpi,
                focused,
                status_error.as_deref(),
            );
            if layout.details_pane.width > 0.0 {
                details_pane.render_cached(
                    ctx.rt,
                    ctx.graphics,
                    ctx.theme,
                    &tab.location,
                    &tab.snapshot,
                    &tab.view_indices,
                    &tab.selection,
                    base_dir.as_deref(),
                    &icon_cache,
                    dpi,
                    None,
                    tab.generation,
                    sel_ver,
                );
            }
            status_bar.render(ctx.rt, ctx.graphics, ctx.theme, layout.status_bar);
            inline_edit.render_validation_tooltip(ctx.rt, ctx.graphics, ctx.theme);
            return;
        }

        // Details pane + Status bar for Home/ThisPC
        if layout.details_pane.width > 0.0 {
            let icon_cache = Arc::clone(&m.shared.borrow().icon_cache);
            let idx = m.tab_bar.active_idx;
            let sel_ver = m.tab_extras[idx].selection_version;
            let ModelParts {
                tab_bar,
                home_view,
                details_pane,
                ..
            } = split_model(&mut m);
            let tab = &tab_bar.tabs[idx];
            details_pane.render_cached(
                ctx.rt,
                ctx.graphics,
                ctx.theme,
                &tab.location,
                &tab.snapshot,
                &tab.view_indices,
                &tab.selection,
                None,
                &icon_cache,
                ctx.dpi,
                Some(home_view),
                tab.generation,
                sel_ver,
            );
        }
        m.status_bar
            .render(ctx.rt, ctx.graphics, ctx.theme, layout.status_bar);
        m.inline_edit
            .render_validation_tooltip(ctx.rt, ctx.graphics, ctx.theme);
    }

    fn on_resize(&mut self, layout: &LayoutMetrics, dpi: u32) {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return;
        };
        m.dpi = dpi;
        m.layout = LayoutMetrics::compute(
            layout.width_dip,
            layout.height_dip,
            m.nav_width_dip,
            m.details_width_dip,
            m.show_details_pane,
        );
        m.recompute_all_layouts();
        m.trigger_visible_thumbnails_if_needed();
        m.invalidate();
    }

    fn on_dpi_changed(&mut self, dpi: u32, layout: &LayoutMetrics) {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return;
        };
        m.dpi = dpi;
        m.layout = LayoutMetrics::compute(
            layout.width_dip,
            layout.height_dip,
            m.nav_width_dip,
            m.details_width_dip,
            m.show_details_pane,
        );
        m.last_prefetch_key = None;
        m.recompute_all_layouts();
        m.trigger_visible_thumbnails_if_needed();
    }

    fn on_theme_changed(&mut self, theme: &ThemeTokens) {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return;
        };
        m.theme = *theme;
        m.inline_edit.apply_theme(*theme);
    }

    fn interactive_tab_rects(&self) -> Vec<Rect> {
        self.model
            .try_borrow()
            .map(|m| m.tab_bar.interactive_rects())
            .unwrap_or_default()
    }

    fn on_mouse_move(&mut self, x_dip: f32, y_dip: f32, _modifiers: u32) -> bool {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return false;
        };
        let mut dirty = false;

        if m.dragging_nav_splitter {
            let max_w = (m.layout.width_dip * 0.45).clamp(NAV_MIN_WIDTH_DIP, NAV_MAX_WIDTH_DIP);
            m.nav_width_dip = x_dip.clamp(NAV_MIN_WIDTH_DIP, max_w);
            m.layout = LayoutMetrics::compute(
                m.layout.width_dip,
                m.layout.height_dip,
                m.nav_width_dip,
                m.details_width_dip,
                m.show_details_pane,
            );
            m.recompute_all_layouts();
            m.hover_cursor_resize = true;
            return true;
        }
        if m.dragging_details_splitter {
            let max_w = (m.layout.width_dip * 0.45).clamp(DETAILS_MIN_WIDTH_DIP, DETAILS_MAX_WIDTH_DIP);
            m.details_width_dip = (m.layout.width_dip - x_dip).clamp(DETAILS_MIN_WIDTH_DIP, max_w);
            m.layout = LayoutMetrics::compute(
                m.layout.width_dip,
                m.layout.height_dip,
                m.nav_width_dip,
                m.details_width_dip,
                m.show_details_pane,
            );
            m.recompute_all_layouts();
            m.hover_cursor_resize = true;
            return true;
        }

        // Tab drag
        let screen_pt = get_cursor_screen_pt();
        match m.tab_bar.update_drag(x_dip, y_dip, screen_pt) {
            TabDragAction::Reordered { from, to } => {
                m.tab_extras.swap(from, to);
                dirty = true;
            }
            TabDragAction::TearOff(tab_idx, pt) => {
                m.shared.borrow().push_cmd(
                    ControllerCmd::TearOffTab {
                        source_hwnd: m.hwnd,
                        tab_idx,
                        screen_pt: pt,
                    },
                    Some(m.hwnd),
                );
                dirty = true;
            }
            TabDragAction::None => {}
        }

        // Column resize in viewport
        if m.viewport.is_resizing_column() && m.viewport.update_column_resize(x_dip) {
            m.hover_cursor_resize = true;
            return true;
        }

        // Marquee drag in viewport
        if m.viewport.is_marquee_active() {
            let idx = m.tab_bar.active_idx;
            let ModelParts {
                tab_bar, viewport, ..
            } = split_model(&mut m);
            let tab = &mut tab_bar.tabs[idx];
            viewport.update_marquee(x_dip, y_dip, tab.view_indices.len(), &mut tab.selection);
            m.bump_tab_selection_version(idx);
            m.sync_ui_from_active_tab();
            return true;
        }

        // Pending item drag -> StartDragDrop
        if let Some(pending) = m.pending_item_drag {
            if !pending.started {
                let dx = x_dip - pending.start_x_dip;
                let dy = y_dip - pending.start_y_dip;
                if dx * dx + dy * dy >= DRAG_START_THRESHOLD_DIP * DRAG_START_THRESHOLD_DIP {
                    m.pending_item_drag = None;
                    let paths = m.selected_filesystem_paths();
                    if !paths.is_empty() {
                        m.shared.borrow().push_cmd(
                            ControllerCmd::StartDragDrop {
                                hwnd: m.hwnd,
                                paths,
                            },
                            Some(m.hwnd),
                        );
                    }
                }
            }
        }

        // Scrollbar drag in viewport
        if m.viewport.scrollbar.dragging {
            let item_count = m.active_tab().view_indices.len();
            let body = m.viewport.body_rect();
            let content_h = m.viewport.content_height(item_count);
            let cur_scroll = m.viewport.scroll_offset;
            let (_, next_s) = m.viewport.scrollbar.on_mouse_move(
                body,
                x_dip,
                y_dip,
                content_h,
                body.height,
                cur_scroll,
            );
            if let Some(s) = next_s {
                m.viewport.scroll_offset = s;
                m.save_active_scroll();
                m.trigger_visible_thumbnails_if_needed();
                return true;
            }
        }

        // Hover states across regions
        let next_tab_hover = if m.layout.tab_strip.contains(x_dip, y_dip) {
            Some(m.tab_bar.hit_test(x_dip, y_dip))
        } else {
            None
        };
        if m.tab_bar.hovered != next_tab_hover {
            m.tab_bar.hovered = next_tab_hover;
            dirty = true;
        }

        let next_nav_hover = if m.layout.nav_bar.contains(x_dip, y_dip) {
            m.nav_bar.hit_test(x_dip, y_dip)
        } else {
            None
        };
        if m.nav_bar.hovered != next_nav_hover {
            m.nav_bar.hovered = next_nav_hover;
            dirty = true;
        }

        let next_cmd_hover = if m.layout.command_bar.contains(x_dip, y_dip) {
            m.command_bar.hit_test(x_dip, y_dip)
        } else {
            None
        };
        if m.command_bar.hovered != next_cmd_hover {
            m.command_bar.hovered = next_cmd_hover;
            dirty = true;
        }

        let next_status_hover = if m.layout.status_bar.contains(x_dip, y_dip) {
            m.status_bar.hit_test(x_dip, y_dip)
        } else {
            None
        };
        if m.status_bar.hovered != next_status_hover {
            m.status_bar.hovered = next_status_hover;
            dirty = true;
        }

        if m.nav_pane.on_mouse_move(x_dip, y_dip) {
            dirty = true;
        }
        if m.layout.details_pane.width > 0.0 && m.details_pane.on_mouse_move(x_dip, y_dip) {
            dirty = true;
        }

        let is_home = WindowModel::is_home_or_this_pc(&m.active_tab().location);
        let mut resize_cursor = m.layout.nav_splitter.contains(x_dip, y_dip)
            || (m.layout.details_pane.width > 0.0 && m.layout.details_splitter.contains(x_dip, y_dip));

        if is_home {
            if m.home_view.on_mouse_move(x_dip, y_dip) {
                dirty = true;
            }
        } else {
            let item_count = m.active_tab().view_indices.len();
            let body = m.viewport.body_rect();
            let content_h = m.viewport.content_height(item_count);
            let cur_scroll = m.viewport.scroll_offset;
            let (sb_chg, _) = m.viewport.scrollbar.on_mouse_move(
                body,
                x_dip,
                y_dip,
                content_h,
                body.height,
                cur_scroll,
            );
            if sb_chg {
                dirty = true;
            }

            let hit = m.viewport.hit_test(x_dip, y_dip, item_count);
            let (nh_idx, nh_hdr, nh_div) = match hit {
                Some(ViewportHit::Item(i)) => (Some(i), None, None),
                Some(ViewportHit::ColumnHeader(i)) => (None, Some(i), None),
                Some(ViewportHit::ColumnDivider(i)) => {
                    resize_cursor = true;
                    (None, None, Some(i))
                }
                _ => (None, None, None),
            };
            if m.viewport.hovered_idx != nh_idx
                || m.viewport.hovered_header != nh_hdr
                || m.viewport.hovered_divider != nh_div
            {
                m.viewport.hovered_idx = nh_idx;
                m.viewport.hovered_header = nh_hdr;
                m.viewport.hovered_divider = nh_div;
                dirty = true;
            }
        }

        m.hover_cursor_resize = resize_cursor;
        dirty
    }

    fn on_mouse_leave(&mut self) {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return;
        };
        m.tab_bar.hovered = None;
        m.nav_bar.hovered = None;
        m.command_bar.hovered = None;
        m.status_bar.hovered = None;
        m.nav_pane.on_mouse_leave();
        m.home_view.on_mouse_leave();
        m.details_pane.on_mouse_leave();
        m.viewport.hovered_idx = None;
        m.viewport.hovered_header = None;
        m.viewport.hovered_divider = None;
        m.viewport.scrollbar.hovered = false;
        m.hover_cursor_resize = false;
        if m.hwnd.is_invalid() || unsafe { GetCapture() } != m.hwnd {
            m.cancel_active_drags();
        }
    }

    fn on_capture_changed(&mut self) {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return;
        };
        m.cancel_active_drags();
    }

    fn on_mouse_down(
        &mut self,
        button: MouseButton,
        x_dip: f32,
        y_dip: f32,
        modifiers: u32,
        click_count: u32,
    ) -> bool {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return false;
        };
        let handled = Self::handle_mouse_down(&mut m, button, x_dip, y_dip, modifiers, click_count);
        capture_mouse_if_needed(m.hwnd, m.has_active_drag());
        handled
    }

    fn on_mouse_up(&mut self, button: MouseButton, x_dip: f32, y_dip: f32, _modifiers: u32) -> bool {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return false;
        };
        let mut dirty = false;

        m.tab_bar.pressed = None;
        m.nav_bar.pressed = None;
        m.command_bar.pressed = None;
        m.status_bar.pressed = None;

        if button == MouseButton::Left {
            if m.dragging_nav_splitter || m.dragging_details_splitter {
                m.dragging_nav_splitter = false;
                m.dragging_details_splitter = false;
                let (nw, dw, sd) = (m.nav_width_dip, m.details_width_dip, m.show_details_pane);
                {
                    let mut s = m.shared.borrow_mut();
                    s.config.nav_pane_width_dip = nw;
                    s.config.details_pane_width_dip = dw;
                }
                m.shared.borrow().push_cmd(
                    ControllerCmd::SyncPaneWidths {
                        hwnd: m.hwnd,
                        nav_width_dip: nw,
                        details_width_dip: dw,
                        show_details_pane: sd,
                    },
                    Some(m.hwnd),
                );
                m.shared
                    .borrow()
                    .push_cmd(ControllerCmd::SaveConfig, Some(m.hwnd));
                release_mouse_capture_if_owned(m.hwnd);
                return true;
            }

            // If user dropped a tab drag inside another window's tab strip, merge!
            if m.dragging_tab {
                m.dragging_tab = false;
                let active_idx = m.tab_bar.active_idx;
                let screen_pt = get_cursor_screen_pt();
                if !m.layout.tab_strip.contains(x_dip, y_dip) && m.tab_bar.tabs.len() > 1 {
                    m.shared.borrow().push_cmd(
                        ControllerCmd::FinishTabDrag {
                            source_hwnd: m.hwnd,
                            tab_idx: active_idx,
                            screen_pt,
                        },
                        Some(m.hwnd),
                    );
                }
                m.tab_bar.end_drag();
            }

            if m.viewport.end_column_resize() {
                dirty = true;
            }
            if m.viewport.end_marquee() {
                dirty = true;
            }
            if m.viewport.scrollbar.on_mouse_up() {
                dirty = true;
            }
            if m.nav_pane.on_mouse_up() {
                dirty = true;
            }
            if m.home_view.on_mouse_up() {
                dirty = true;
            }
            if m.details_pane.on_mouse_up() {
                dirty = true;
            }
            if let Some(pending) = m.pending_item_drag.take() {
                if pending.collapse_on_up && !pending.started {
                    let idx = m.tab_bar.active_idx;
                    let ModelParts {
                        tab_bar, viewport, ..
                    } = split_model(&mut m);
                    viewport.click_item(pending.view_idx, false, false, &mut tab_bar.tabs[idx].selection);
                    m.bump_tab_selection_version(idx);
                    m.sync_ui_from_active_tab();
                    dirty = true;
                }
            }
            release_mouse_capture_if_owned(m.hwnd);
        }

        dirty
    }

    fn on_mouse_wheel(
        &mut self,
        delta_y: f32,
        _delta_x: f32,
        x_dip: f32,
        y_dip: f32,
        modifiers: u32,
    ) -> bool {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return false;
        };
        let ctrl = (modifiers & 0x0008) != 0 || is_key_down(VK_CONTROL.0);

        if ctrl && m.layout.viewport.contains(x_dip, y_dip) {
            let modes = [
                ViewMode::Details,
                ViewMode::List,
                ViewMode::SmallIcons,
                ViewMode::Tiles,
                ViewMode::MediumIcons,
                ViewMode::LargeIcons,
                ViewMode::ExtraLargeIcons,
            ];
            let cur = m.active_tab().view_mode;
            if let Some(pos) = modes.iter().position(|&v| v == cur) {
                let next = if delta_y > 0.0 {
                    modes[(pos + 1).min(modes.len() - 1)]
                } else {
                    modes[pos.saturating_sub(1)]
                };
                if next != cur {
                    m.set_view_mode(next);
                    return true;
                }
            }
            return false;
        }

        if m.layout.nav_pane.contains(x_dip, y_dip) {
            return m.nav_pane.on_mouse_wheel(delta_y);
        }
        if m.layout.details_pane.width > 0.0 && m.layout.details_pane.contains(x_dip, y_dip) {
            return m.details_pane.on_mouse_wheel(delta_y);
        }
        if m.layout.viewport.contains(x_dip, y_dip) {
            if WindowModel::is_home_or_this_pc(&m.active_tab().location) {
                return m.home_view.on_mouse_wheel(delta_y);
            }
            let item_count = m.active_tab().view_indices.len();
            if m.viewport.on_mouse_wheel(delta_y, item_count) {
                m.save_active_scroll();
                m.trigger_visible_thumbnails_if_needed();
                return true;
            }
        }
        false
    }

    fn on_key_down(&mut self, vk: u16, _lparam: LPARAM) -> bool {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return false;
        };
        let ctrl = is_key_down(VK_CONTROL.0);
        let shift = is_key_down(VK_SHIFT.0);
        let alt = is_key_down(VK_MENU.0);
        m.handle_key_shortcut(vk, ctrl, shift, alt)
    }

    fn on_char(&mut self, ch: char) -> bool {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return false;
        };
        if m.inline_edit.is_open()
            || is_key_down(VK_CONTROL.0)
            || is_key_down(VK_MENU.0)
            || ch.is_control()
        {
            return false;
        }
        if WindowModel::is_home_or_this_pc(&m.active_tab().location) {
            return false;
        }
        if m.typeahead_last_at.elapsed() > Duration::from_millis(700) {
            m.typeahead_buf.clear();
        }
        m.typeahead_last_at = Instant::now();
        m.typeahead_buf.push(ch);

        let start_after = m.viewport.focused_idx.unwrap_or(usize::MAX);
        let query = m.typeahead_buf.clone();
        let tab = m.active_tab();
        let found = find_typeahead_index(&tab.snapshot, &tab.view_indices, &query, start_after);
        if let Some(target_idx) = found {
            let idx = m.tab_bar.active_idx;
            let count = m.tab_bar.tabs[idx].view_indices.len();
            let ModelParts {
                tab_bar, viewport, ..
            } = split_model(&mut m);
            viewport.click_item(target_idx, false, false, &mut tab_bar.tabs[idx].selection);
            viewport.ensure_visible(target_idx, count);
            m.bump_tab_selection_version(idx);
            m.save_active_scroll();
            m.trigger_visible_thumbnails_if_needed();
            m.sync_ui_from_active_tab();
            return true;
        }
        false
    }

    fn on_app_message(
        &mut self,
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let Ok(mut m) = self.model.try_borrow_mut() else {
            return None;
        };
        if let Some(res) = m.inline_edit.handle_parent_message(msg, wparam, lparam) {
            return Some(res);
        }

        match msg {
            WM_INLINE_EDIT_EVENT => {
                m.handle_inline_edit_events();
                Some(LRESULT(0))
            }
            WM_APP_THUMB_READY => {
                m.invalidate();
                Some(LRESULT(0))
            }
            WM_APP_DIR_CHANGED => {
                let token = wparam.0 as u64;
                if let Some(tab_idx) = m.tab_extras.iter().position(|e| e.watch_token == token) {
                    if matches!(m.tab_bar.tabs[tab_idx].location, Location::Path(_))
                        && !m.tab_bar.tabs[tab_idx].search_active
                    {
                        m.start_load_for_tab(tab_idx, true);
                    }
                }
                Some(LRESULT(0))
            }
            WM_CLIPBOARDUPDATE_MSG => {
                m.can_paste = has_clipboard_paths();
                m.sync_ui_from_active_tab();
                m.invalidate();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                let active = (wparam.0 & 0xFFFF) as u32 != 0;
                m.window_focused = active;
                if active {
                    m.shared
                        .borrow()
                        .active_hwnd
                        .store(hwnd_key(hwnd), Ordering::Release);
                    m.can_paste = has_clipboard_paths();
                    m.sync_ui_from_active_tab();
                }
                m.invalidate();
                None
            }
            WM_SETCURSOR => {
                let hit = (lparam.0 & 0xFFFF) as u32;
                if hit == HTCLIENT && m.hover_cursor_resize {
                    if let Ok(cur) = unsafe { LoadWinCursorW(None, IDC_SIZEWE) } {
                        unsafe {
                            let _ = SetCursor(Some(cur));
                        }
                        return Some(LRESULT(1));
                    }
                }
                None
            }
            WM_DEVICECHANGE_MSG => {
                if wparam.0 == DBT_DEVICEARRIVAL || wparam.0 == DBT_DEVICEREMOVECOMPLETE {
                    m.shared
                        .borrow()
                        .push_cmd(ControllerCmd::RefreshDrives, Some(hwnd));
                }
                None
            }
            WM_APP_DRAIN_CMDS => Some(LRESULT(0)),
            WM_COMMAND | WM_CTLCOLOREDIT => None,
            _ => None,
        }
    }

    fn on_destroy(&mut self, hwnd: HWND) {
        if let Ok(mut m) = self.model.try_borrow_mut() {
            m.alive.store(false, Ordering::Release);
            m.close_inline_edit();
            if let Some(p) = m.active_popup.take() {
                p.close();
            }
            for tab in &mut m.tab_bar.tabs {
                tab.cancel_background_work();
            }
            let s = m.shared.borrow();
            let cache = Arc::clone(&s.icon_cache);
            for extra in &m.tab_extras {
                s.unregister_tab_route_if_hwnd(extra.tab_id, hwnd);
                cache.drop_scope(extra.tab_id);
            }
            unsafe {
                let _ = RemoveClipboardFormatListener(hwnd);
            }
            let _ = revoke_drop_target(hwnd);
            s.push_cmd(ControllerCmd::CloseWindow(hwnd), None);
        }
    }
}

struct ModelParts<'a> {
    tab_bar: &'a mut TabBarState,
    home_view: &'a mut HomeViewState,
    viewport: &'a mut ViewportState,
    details_pane: &'a mut DetailsPaneState,
    status_bar: &'a mut StatusBarState,
    inline_edit: &'a mut InlineEditOverlay,
}

fn split_model(m: &mut WindowModel) -> ModelParts<'_> {
    ModelParts {
        tab_bar: &mut m.tab_bar,
        home_view: &mut m.home_view,
        viewport: &mut m.viewport,
        details_pane: &mut m.details_pane,
        status_bar: &mut m.status_bar,
        inline_edit: &mut m.inline_edit,
    }
}

struct ManagedWindow {
    host: ExplorerWindowHost,
    model: Rc<RefCell<WindowModel>>,
    menu_host: Rc<ContextMenuHost>,
}

pub struct AppController {
    shared: Rc<RefCell<SharedAppContext>>,
    windows: HashMap<usize, ManagedWindow>,
    post_quit_on_last_close: bool,
}

impl AppController {
    pub fn new(post_quit_on_last_close: bool) -> Result<Self, String> {
        let graphics = Rc::new(SharedGraphics::new()?);
        let icon_cache = Arc::new(IconAndThumbCache::new());
        let config = AppConfig::load_default_or_init();
        let known_folders = discover_known_folders();
        let mailbox = Arc::new(Mutex::new(AsyncMailbox::default()));
        let active_hwnd = Arc::new(AtomicUsize::new(0));
        let lan_peers_dirty = Arc::new(AtomicBool::new(false));
        let dirty_cb = Arc::clone(&lan_peers_dirty);
        let wake_hwnd = Arc::clone(&active_hwnd);
        let on_peers_changed: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
            dirty_cb.store(true, Ordering::Release);
            let raw = wake_hwnd.load(Ordering::Acquire);
            if raw != 0 {
                let hwnd = HWND(raw as *mut std::ffi::c_void);
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_APP_DRAIN_CMDS, WPARAM(0), LPARAM(0));
                }
            }
        });
        let lan_service = Arc::new(if post_quit_on_last_close {
            LanShareService::start(config.shared_folders.clone(), on_peers_changed)?
        } else {
            LanShareService::start_for_test(
                0,
                false,
                config.shared_folders.clone(),
                on_peers_changed,
            )?
        });

        let shared = Rc::new(RefCell::new(SharedAppContext {
            graphics,
            icon_cache,
            config,
            known_folders,
            drives: Vec::new(),
            next_tab_id: 1,
            next_watch_token: 1,
            pending_cmds: Rc::new(RefCell::new(VecDeque::new())),
            mailbox,
            active_hwnd,
            tab_routes: Arc::new(Mutex::new(HashMap::new())),
            lan_service,
            lan_peers_dirty,
            lan_pins: HashMap::new(),
            update_check_in_flight: Arc::new(AtomicBool::new(false)),
            update_download_in_flight: Arc::new(AtomicBool::new(false)),
        }));

        let controller = Self {
            shared,
            windows: HashMap::new(),
            post_quit_on_last_close,
        };
        controller.spawn_drives_refresh();
        Ok(controller)
    }

    pub fn window_count(&self) -> usize {
        self.windows.len()
    }

    pub fn open_window(
        &mut self,
        initial_location: Location,
        visible: bool,
        pos_px: Option<(i32, i32)>,
    ) -> Result<HWND, String> {
        let tab_id = self.shared.borrow_mut().alloc_tab_id();
        let tab = TabState::new(initial_location.clone());
        let extra = TabExtra::new(tab_id);
        self.open_window_with_tab(tab, extra, visible, pos_px)
    }

    fn open_window_with_tab(
        &mut self,
        mut tab: TabState,
        extra: TabExtra,
        visible: bool,
        pos_px: Option<(i32, i32)>,
    ) -> Result<HWND, String> {
        let (graphics, nav_w, details_w, show_details, title) = {
            let s = self.shared.borrow();
            (
                Rc::clone(&s.graphics),
                s.config.nav_pane_width_dip,
                s.config.details_pane_width_dip,
                s.config.show_details_pane,
                format!("{} - File Explorer", tab.title()),
            )
        };
        let loc_k = location_key(&tab.location);
        let prefs = self.shared.borrow().config.view_for(&loc_k);
        if tab.snapshot.is_empty() && matches!(tab.location, Location::Home | Location::ThisPc) {
            tab.view_mode = prefs.view_mode;
            tab.sort_col = prefs.sort_col;
            tab.sort_order = prefs.sort_order;
        }

        let cfg = WindowConfig {
            title,
            width_dip: 1280.0,
            height_dip: 800.0,
            nav_width_dip: nav_w,
            details_width_dip: details_w,
            show_details_pane: show_details,
            visible,
        };

        let host = ExplorerWindowHost::create(
            graphics,
            cfg,
            Box::new(rust_explorer::ui::window::NoopWindowHandler),
        )?;
        let hwnd = host.hwnd();
        unsafe {
            let _ = AddClipboardFormatListener(hwnd);
        }
        if let Some((px, py)) = pos_px {
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    px,
                    py,
                    0,
                    0,
                    SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }

        let menu_host = Rc::new(ContextMenuHost::new());
        host.set_context_menu_host(Rc::clone(&menu_host));

        let model = Rc::new(RefCell::new(WindowModel::new(
            hwnd,
            Rc::clone(&self.shared),
            tab,
            extra,
            host.layout(),
            host.dpi(),
            host.theme(),
        )));

        host.set_handler(Box::new(ExplorerWindowHandler {
            model: Rc::clone(&model),
        }));

        // Register OLE IDropTarget for external/internal file drops
        let mailbox_drop = Arc::clone(&self.shared.borrow().mailbox);
        let alive_drop = Arc::clone(&model.borrow().alive);
        let hwnd_raw = hwnd_key(hwnd);
        let _ = register_drop_target(
            hwnd,
            Box::new(move |paths, _screen_pt, effect| {
                if let Ok(mut mb) = mailbox_drop.lock() {
                    mb.drops.push_back(DropFilesEvent {
                        hwnd_raw,
                        paths,
                        effect,
                    });
                }
                SharedAppContext::wake_window_if_alive(
                    hwnd_raw,
                    &alive_drop,
                    WM_APP_DRAIN_CMDS,
                    WPARAM(0),
                );
            }),
        );

        self.shared
            .borrow()
            .active_hwnd
            .store(hwnd_raw, Ordering::Release);

        {
            let mut m = model.borrow_mut();
            let needs_load = m.active_tab().snapshot.is_empty()
                || matches!(m.active_tab().location, Location::Home | Location::ThisPc);
            if needs_load {
                m.start_load_for_tab(0, false);
            } else if let Location::Path(p) = m.active_tab().location.clone() {
                m.start_watcher_for_tab(0, &p);
                m.sync_ui_from_active_tab();
            } else {
                m.sync_ui_from_active_tab();
            }
        }
        host.invalidate();

        self.windows.insert(
            hwnd_raw,
            ManagedWindow {
                host,
                model,
                menu_host,
            },
        );
        Ok(hwnd)
    }

    fn spawn_drives_refresh(&self) {
        let mailbox = Arc::clone(&self.shared.borrow().mailbox);
        let active_hwnd = Arc::clone(&self.shared.borrow().active_hwnd);
        let _ = std::thread::Builder::new()
            .name("drives-enum".to_string())
            .spawn(move || {
                let drives = enumerate_drives();
                if let Ok(mut mb) = mailbox.lock() {
                    mb.drives.push_back(drives);
                }
                let raw = active_hwnd.load(Ordering::Acquire);
                if raw != 0 {
                    let hwnd = HWND(raw as *mut std::ffi::c_void);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_APP_DRAIN_CMDS, WPARAM(0), LPARAM(0));
                    }
                }
            });
    }

    fn spawn_update_check(&self, hwnd: HWND, manual: bool) {
        let (in_flight, mailbox, alive) = {
            let s = self.shared.borrow();
            let alive = self
                .windows
                .get(&hwnd_key(hwnd))
                .map(|w| Arc::clone(&w.model.borrow().alive))
                .unwrap_or_else(|| Arc::new(AtomicBool::new(true)));
            (
                Arc::clone(&s.update_check_in_flight),
                Arc::clone(&s.mailbox),
                alive,
            )
        };
        if in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            if manual {
                self.shared.borrow().push_cmd(
                    ControllerCmd::ShowUpdateMessage {
                        hwnd,
                        title: "Check for updates".to_string(),
                        message: "An update check is already in progress.".to_string(),
                        is_error: false,
                    },
                    Some(hwnd),
                );
            }
            return;
        }
        let hwnd_raw = hwnd_key(hwnd);
        let in_flight_thread = Arc::clone(&in_flight);
        let spawned = std::thread::Builder::new()
            .name("update-check".to_string())
            .spawn(move || {
                let result = check_latest_release();
                if let Ok(mut mb) = mailbox.lock() {
                    mb.update_checks.push_back(UpdateCheckCompletion {
                        hwnd_raw,
                        manual,
                        result,
                    });
                }
                in_flight_thread.store(false, Ordering::Release);
                SharedAppContext::wake_window_if_alive(
                    hwnd_raw,
                    &alive,
                    WM_APP_DRAIN_CMDS,
                    WPARAM(0),
                );
            });
        if spawned.is_err() {
            in_flight.store(false, Ordering::Release);
        }
    }

    fn spawn_update_download(&self, hwnd: HWND, release: ReleaseInfo) {
        let (in_flight, mailbox, alive) = {
            let s = self.shared.borrow();
            let alive = self
                .windows
                .get(&hwnd_key(hwnd))
                .map(|w| Arc::clone(&w.model.borrow().alive))
                .unwrap_or_else(|| Arc::new(AtomicBool::new(true)));
            (
                Arc::clone(&s.update_download_in_flight),
                Arc::clone(&s.mailbox),
                alive,
            )
        };
        if in_flight
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .is_err()
        {
            self.shared.borrow().push_cmd(
                ControllerCmd::ShowUpdateMessage {
                    hwnd,
                    title: "Update in progress".to_string(),
                    message: "An update download is already in progress.".to_string(),
                    is_error: false,
                },
                Some(hwnd),
            );
            return;
        }
        let hwnd_raw = hwnd_key(hwnd);
        let tag_name = release.tag_name.clone();
        let in_flight_thread = Arc::clone(&in_flight);
        let spawned = std::thread::Builder::new()
            .name("update-download".to_string())
            .spawn(move || {
                let result = download_installer(&release);
                if let Ok(mut mb) = mailbox.lock() {
                    mb.update_downloads.push_back(UpdateDownloadCompletion {
                        hwnd_raw,
                        tag_name,
                        result,
                    });
                }
                in_flight_thread.store(false, Ordering::Release);
                SharedAppContext::wake_window_if_alive(
                    hwnd_raw,
                    &alive,
                    WM_APP_DRAIN_CMDS,
                    WPARAM(0),
                );
            });
        if spawned.is_err() {
            in_flight.store(false, Ordering::Release);
        }
    }

    fn find_window_tab_strip_at(&self, screen_pt: POINT, exclude: HWND) -> Option<HWND> {
        for (&raw, win) in &self.windows {
            if raw == hwnd_key(exclude) {
                continue;
            }
            let mut wr = RECT::default();
            if unsafe { GetWindowRect(win.host.hwnd(), &mut wr) }.is_err() {
                continue;
            }
            if screen_pt.x < wr.left
                || screen_pt.x > wr.right
                || screen_pt.y < wr.top
                || screen_pt.y > wr.bottom
            {
                continue;
            }
            let mut pt = screen_pt;
            if !unsafe { ScreenToClient(win.host.hwnd(), &mut pt) }.as_bool() {
                continue;
            }
            let scale = 96.0 / win.host.dpi().max(96) as f32;
            let x_dip = pt.x as f32 * scale;
            let y_dip = pt.y as f32 * scale;
            if win.host.layout().tab_strip.contains(x_dip, y_dip) {
                return Some(win.host.hwnd());
            }
        }
        None
    }

    pub fn tear_off_tab(
        &mut self,
        source_hwnd: HWND,
        tab_idx: usize,
        screen_pt: POINT,
    ) -> Result<HWND, String> {
        if let Some(target_hwnd) = self.find_window_tab_strip_at(screen_pt, source_hwnd) {
            if self.merge_tab(source_hwnd, tab_idx, target_hwnd) {
                return Ok(target_hwnd);
            }
        }

        let (mut tab, extra, visible) = {
            let Some(src) = self.windows.get(&hwnd_key(source_hwnd)) else {
                return Err("Source window not found".to_string());
            };
            let mut m = src.model.borrow_mut();
            if m.tab_bar.tabs.len() <= 1 || tab_idx >= m.tab_bar.tabs.len() {
                return Ok(source_hwnd);
            }
            m.save_active_scroll();
            m.close_inline_edit();
            let mut removed_tab = m.tab_bar.tabs.remove(tab_idx);
            removed_tab.watcher = None;
            let removed_extra = m.tab_extras.remove(tab_idx);
            if m.tab_bar.active_idx >= m.tab_bar.tabs.len() {
                m.tab_bar.active_idx = m.tab_bar.tabs.len() - 1;
            } else if tab_idx < m.tab_bar.active_idx {
                m.tab_bar.active_idx -= 1;
            }
            let strip = m.layout.tab_strip;
            m.tab_bar.end_drag();
            m.dragging_tab = false;
            release_mouse_capture_if_owned(source_hwnd);
            m.tab_bar.compute_layout(strip);
            m.sync_ui_from_active_tab();
            m.invalidate();
            let vis = unsafe {
                windows::Win32::UI::WindowsAndMessaging::IsWindowVisible(source_hwnd).as_bool()
            };
            (removed_tab, removed_extra, vis)
        };
        tab.watcher = None;

        self.open_window_with_tab(
            tab,
            extra,
            visible,
            Some(((screen_pt.x - 100).max(0), (screen_pt.y - 20).max(0))),
        )
    }

    pub fn merge_tab(&mut self, source_hwnd: HWND, tab_idx: usize, target_hwnd: HWND) -> bool {
        if source_hwnd == target_hwnd {
            return false;
        }
        if !self.windows.contains_key(&hwnd_key(source_hwnd))
            || !self.windows.contains_key(&hwnd_key(target_hwnd))
        {
            return false;
        }

        let (mut removed_tab, removed_extra, should_close_source) = {
            let src = &self.windows[&hwnd_key(source_hwnd)];
            let mut m = src.model.borrow_mut();
            if tab_idx >= m.tab_bar.tabs.len() {
                return false;
            }
            m.save_active_scroll();
            m.close_inline_edit();
            let mut t = m.tab_bar.tabs.remove(tab_idx);
            t.watcher = None;
            let e = m.tab_extras.remove(tab_idx);
            let empty = m.tab_bar.tabs.is_empty();
            if !empty {
                if m.tab_bar.active_idx >= m.tab_bar.tabs.len() {
                    m.tab_bar.active_idx = m.tab_bar.tabs.len() - 1;
                } else if tab_idx < m.tab_bar.active_idx {
                    m.tab_bar.active_idx -= 1;
                }
                let strip = m.layout.tab_strip;
                m.tab_bar.end_drag();
                m.dragging_tab = false;
                m.tab_bar.compute_layout(strip);
                m.sync_ui_from_active_tab();
                m.invalidate();
            }
            (t, e, empty)
        };
        removed_tab.watcher = None;

        if let Some(dst) = self.windows.get(&hwnd_key(target_hwnd)) {
            let mut m = dst.model.borrow_mut();
            let dst_alive = Arc::clone(&m.alive);
            let moved_tab_id = removed_extra.tab_id;
            m.shared
                .borrow()
                .register_tab_route(moved_tab_id, target_hwnd, &dst_alive);
            m.save_active_scroll();
            m.close_inline_edit();
            m.tab_bar.tabs.push(removed_tab);
            m.tab_extras.push(removed_extra);
            let new_idx = m.tab_bar.tabs.len() - 1;
            m.tab_bar.switch_tab(new_idx);
            let strip = m.layout.tab_strip;
            m.tab_bar.compute_layout(strip);
            if let Location::Path(p) = m.tab_bar.tabs[new_idx].location.clone() {
                m.start_watcher_for_tab(new_idx, &p);
            }
            m.sync_ui_from_active_tab();
            m.invalidate();
        }

        if should_close_source {
            self.remove_and_destroy_window(source_hwnd);
        }
        true
    }

    fn remove_and_destroy_window(&mut self, hwnd: HWND) {
        self.windows.remove(&hwnd_key(hwnd));
        if unsafe { windows::Win32::UI::WindowsAndMessaging::IsWindow(Some(hwnd)).as_bool() } {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
        }
        self.update_active_hwnd_after_removal();
    }

    fn remove_window_record(&mut self, hwnd: HWND) {
        self.windows.remove(&hwnd_key(hwnd));
        self.update_active_hwnd_after_removal();
    }

    fn update_active_hwnd_after_removal(&self) {
        let next = self.windows.keys().next().copied().unwrap_or(0);
        self.shared
            .borrow()
            .active_hwnd
            .store(next, Ordering::Release);
        if self.windows.is_empty() && self.post_quit_on_last_close {
            unsafe { PostQuitMessage(0) };
        }
    }

    fn find_window_and_tab(&mut self, tab_id: u64) -> Option<(Rc<RefCell<WindowModel>>, usize)> {
        for win in self.windows.values() {
            let m = win.model.borrow();
            if let Some(idx) = m.find_tab_idx_by_id(tab_id) {
                return Some((Rc::clone(&win.model), idx));
            }
        }
        None
    }

    pub fn process_pending_commands(&mut self) {
        self.drain_async_mailbox();

        loop {
            let cmd = {
                let s = self.shared.borrow();
                let mut q = s.pending_cmds.borrow_mut();
                q.pop_front()
            };
            let Some(cmd) = cmd else {
                break;
            };
            self.execute_command(cmd);
            self.drain_async_mailbox();
        }
    }

    fn refresh_network_tabs(&mut self) {
        let peers = self.shared.borrow().lan_service.peers();
        for win in self.windows.values() {
            let mut m = win.model.borrow_mut();
            m.nav_pane.set_lan_peers(&peers);
            let reload_indices: Vec<usize> = m
                .tab_bar
                .tabs
                .iter()
                .enumerate()
                .filter_map(|(i, t)| matches!(t.location, Location::Network).then_some(i))
                .collect();
            for tab_idx in reload_indices {
                m.start_load_for_tab(tab_idx, true);
            }
            m.invalidate();
        }
    }

    fn spawn_lan_op<F>(&self, tab_id: u64, op: F)
    where
        F: FnOnce() -> LanOpCompletion + Send + 'static,
    {
        let (mailbox, tab_routes) = {
            let s = self.shared.borrow();
            (Arc::clone(&s.mailbox), Arc::clone(&s.tab_routes))
        };
        let _ = std::thread::Builder::new()
            .name("lan-op".to_string())
            .spawn(move || {
                let comp = op();
                if let Ok(mut mb) = mailbox.lock() {
                    mb.lan_ops.push_back(comp);
                }
                SharedAppContext::wake_tab(&tab_routes, tab_id, WM_APP_DRAIN_CMDS, WPARAM(0));
            });
    }

    fn spawn_file_op<F>(&self, tab_id: u64, op: F)
    where
        F: FnOnce() -> FileOpCompletion + Send + 'static,
    {
        let (mailbox, tab_routes) = {
            let s = self.shared.borrow();
            (Arc::clone(&s.mailbox), Arc::clone(&s.tab_routes))
        };
        let _ = std::thread::Builder::new()
            .name("file-op".to_string())
            .spawn(move || {
                let _com = StaComGuard::init().ok();
                let completion = op();
                if let Ok(mut mb) = mailbox.lock() {
                    mb.file_ops.push_back(completion);
                }
                SharedAppContext::wake_tab(&tab_routes, tab_id, WM_APP_DRAIN_CMDS, WPARAM(0));
            });
    }

    fn drain_async_mailbox(&mut self) {
        let (
            scans,
            subdirs,
            bc_subdirs,
            recycles,
            batches,
            drives_list,
            ipc_opens,
            drops,
            file_ops,
            lan_listings,
            lan_ops,
            lan_manual_connects,
            update_checks,
            update_downloads,
            peers_dirty,
        ) = {
            let s = self.shared.borrow();
            let dirty = s.lan_peers_dirty.swap(false, Ordering::AcqRel);
            let Ok(mut mb) = s.mailbox.lock() else {
                if dirty {
                    drop(s);
                    self.refresh_network_tabs();
                }
                return;
            };
            (
                mb.scans.drain(..).collect::<Vec<_>>(),
                mb.subdirs.drain(..).collect::<Vec<_>>(),
                mb.breadcrumb_subdirs.drain(..).collect::<Vec<_>>(),
                mb.recycles.drain(..).collect::<Vec<_>>(),
                mb.search_batches.drain(..).collect::<Vec<_>>(),
                mb.drives.drain(..).collect::<Vec<_>>(),
                mb.ipc_opens.drain(..).collect::<Vec<_>>(),
                mb.drops.drain(..).collect::<Vec<_>>(),
                mb.file_ops.drain(..).collect::<Vec<_>>(),
                mb.lan_listings.drain(..).collect::<Vec<_>>(),
                mb.lan_ops.drain(..).collect::<Vec<_>>(),
                mb.lan_manual_connects.drain(..).collect::<Vec<_>>(),
                mb.update_checks.drain(..).collect::<Vec<_>>(),
                mb.update_downloads.drain(..).collect::<Vec<_>>(),
                dirty,
            )
        };

        if peers_dirty {
            self.refresh_network_tabs();
        }

        for drives in drives_list {
            self.shared.borrow_mut().drives = drives.clone();
            for win in self.windows.values() {
                let mut m = win.model.borrow_mut();
                m.nav_pane.set_drives(&drives);
                if WindowModel::is_home_or_this_pc(&m.active_tab().location) {
                    m.update_home_data();
                    m.sync_ui_from_active_tab();
                }
                m.invalidate();
            }
        }

        for sub in subdirs {
            if let Some(win) = self.windows.get(&sub.hwnd_raw) {
                let mut m = win.model.borrow_mut();
                if let Ok(children) = sub.result {
                    m.nav_pane.apply_subdirs(sub.node_id, &sub.path, children);
                } else if let Some(node) = m.nav_pane.nodes.get_mut(sub.node_id) {
                    node.loading = false;
                }
                m.invalidate();
            }
        }

        for bc in bc_subdirs {
            if let Ok(children) = bc.result {
                let siblings: Vec<(String, Location, bool)> = children
                    .into_iter()
                    .map(|(name, p, _)| {
                        let is_cur = bc.current_child.as_ref() == Some(&p);
                        (name, Location::Path(p), is_cur)
                    })
                    .collect();
                if !siblings.is_empty() {
                    let items = FluentPopupMenu::build_sibling_menu(&siblings);
                    self.open_popup_for_window(
                        HWND(bc.hwnd_raw as *mut std::ffi::c_void),
                        PopupKind::Sibling,
                        bc.anchor_x_px,
                        bc.anchor_y_px,
                        items,
                        None,
                    );
                }
            }
        }

        for scan in scans {
            if let Some((model_rc, tab_idx)) = self.find_window_and_tab(scan.tab_id) {
                let mut m = model_rc.borrow_mut();
                if m.tab_bar.tabs[tab_idx].generation != scan.generation {
                    continue;
                }
                m.tab_extras[tab_idx].loading = false;
                match scan.result {
                    Ok(snap) => {
                        let active_rename_name = if tab_idx == m.tab_bar.active_idx
                            && m.inline_edit.is_open()
                            && matches!(m.inline_edit.mode(), Some(InlineEditMode::Rename { .. }))
                        {
                            m.renaming_item_name.clone()
                        } else {
                            None
                        };

                        m.tab_bar.tabs[tab_idx].snapshot = snap;
                        m.rebuild_tab_view_indices(tab_idx);

                        if let Some(names) = m.tab_extras[tab_idx].pending_select_names.take() {
                            m.tab_bar.tabs[tab_idx].selection = restore_selection_by_names(
                                &m.tab_bar.tabs[tab_idx].snapshot,
                                &m.tab_bar.tabs[tab_idx].view_indices,
                                &names,
                            );
                        } else {
                            m.tab_bar.tabs[tab_idx].selection.clear();
                        }
                        m.bump_tab_selection_version(tab_idx);
                        if let Some(scroll) = m.tab_extras[tab_idx].pending_scroll.take() {
                            m.tab_bar.tabs[tab_idx].scroll_offset = scroll;
                        }

                        if let Some(target_name) =
                            m.tab_extras[tab_idx].pending_rename_after_scan.take()
                        {
                            let names = HashSet::from([target_name]);
                            let sel = restore_selection_by_names(
                                &m.tab_bar.tabs[tab_idx].snapshot,
                                &m.tab_bar.tabs[tab_idx].view_indices,
                                &names,
                            );
                            if !sel.is_empty() {
                                m.tab_bar.tabs[tab_idx].selection = sel;
                                m.bump_tab_selection_version(tab_idx);
                                if tab_idx == m.tab_bar.active_idx {
                                    m.sync_ui_from_active_tab();
                                    m.open_rename_edit();
                                }
                            }
                        }

                        if tab_idx == m.tab_bar.active_idx {
                            m.sync_ui_from_active_tab();
                            if let Some(rename_name) = active_rename_name {
                                let found_idx = m.tab_bar.tabs[tab_idx]
                                    .view_indices
                                    .iter()
                                    .position(|&ei| {
                                        m.tab_bar.tabs[tab_idx].snapshot.name_str(ei as usize)
                                            == rename_name
                                    });
                                if let Some(new_idx) = found_idx {
                                    m.inline_edit.set_rename_target(new_idx);
                                    let rect = m.rename_edit_rect(new_idx);
                                    let dpi = m.dpi;
                                    m.inline_edit.reposition(rect, dpi);
                                } else {
                                    m.close_inline_edit();
                                }
                            }
                        }
                    }
                    Err(err)
                        if matches!(err, ScanError::NotFound)
                            || (matches!(err, ScanError::AccessDenied) && !scan.path_still_exists) =>
                    {
                        m.tab_bar.tabs[tab_idx].watcher = None;
                        let fallback = resolve_fallback_location(&scan.path);
                        m.tab_bar.tabs[tab_idx].navigate_to(fallback);
                        m.apply_folder_prefs_for_location(tab_idx);
                        let strip = m.layout.tab_strip;
                        m.tab_bar.compute_layout(strip);
                        m.start_load_for_tab(tab_idx, false);
                    }
                    Err(err) => {
                        m.tab_bar.tabs[tab_idx].snapshot = DirSnapshot::new();
                        m.tab_bar.tabs[tab_idx].view_indices.clear();
                        m.tab_extras[tab_idx].status_error = Some(err.to_string());
                        if tab_idx == m.tab_bar.active_idx {
                            m.sync_ui_from_active_tab();
                        }
                    }
                }
                m.invalidate();
            }
        }

        for rec in recycles {
            if let Some((model_rc, tab_idx)) = self.find_window_and_tab(rec.tab_id) {
                let mut m = model_rc.borrow_mut();
                if m.tab_bar.tabs[tab_idx].generation != rec.generation {
                    continue;
                }
                let mut snap = DirSnapshot::with_capacity(rec.items.len());
                for it in &rec.items {
                    let flags = if it.is_dir {
                        EntryFlags::DIR
                    } else {
                        EntryFlags::NONE
                    };
                    snap.push_entry(
                        &it.name,
                        &it.original_location,
                        it.size,
                        it.date_deleted_ft,
                        0,
                        0,
                        -1,
                        flags,
                    );
                }
                m.tab_extras[tab_idx].recycle_items = rec.items;
                m.tab_extras[tab_idx].loading = false;
                m.tab_bar.tabs[tab_idx].snapshot = snap;
                m.rebuild_tab_view_indices(tab_idx);
                m.tab_bar.tabs[tab_idx].selection.clear();
                m.bump_tab_selection_version(tab_idx);
                if tab_idx == m.tab_bar.active_idx {
                    m.sync_ui_from_active_tab();
                }
                m.invalidate();
            }
        }

        for batch in batches {
            if let Some((model_rc, tab_idx)) = self.find_window_and_tab(batch.tab_id) {
                let mut m = model_rc.borrow_mut();
                if m.tab_bar.tabs[tab_idx].generation != batch.generation {
                    continue;
                }
                if !batch.snapshot.is_empty() {
                    let snap = &mut m.tab_bar.tabs[tab_idx].snapshot;
                    for i in 0..batch.snapshot.len() {
                        let e = batch.snapshot.entry(i);
                        snap.push_entry(
                            batch.snapshot.name_str(i),
                            batch.snapshot.rel_path_str(i),
                            e.size,
                            e.modified_ft,
                            e.created_ft,
                            e.attributes,
                            e.icon_index,
                            e.flags,
                        );
                    }
                    m.rebuild_tab_view_indices(tab_idx);
                }
                if batch.done {
                    m.tab_extras[tab_idx].loading = false;
                }
                if tab_idx == m.tab_bar.active_idx {
                    m.sync_ui_from_active_tab();
                }
                m.invalidate();
            }
        }

        for opt_path in ipc_opens {
            let loc = opt_path.map(Location::Path).unwrap_or(Location::Home);
            let target_raw = self.shared.borrow().active_hwnd.load(Ordering::Acquire);
            if let Some(win) = self.windows.get(&target_raw) {
                {
                    let mut m = win.model.borrow_mut();
                    m.add_and_activate_tab(loc);
                }
                unsafe {
                    let _ = SetForegroundWindow(win.host.hwnd());
                }
                win.host.show();
            } else {
                let _ = self.open_window(loc, true, None);
            }
        }

        for drop in drops {
            let target = self.windows.get(&drop.hwnd_raw).and_then(|win| {
                let m = win.model.borrow();
                match m.active_tab().location.clone() {
                    Location::Path(dir) => Some((
                        hwnd_key(win.host.hwnd()),
                        m.active_extra().tab_id,
                        Some(dir),
                        None,
                    )),
                    Location::LanShare {
                        addr,
                        share_id,
                        rel_path,
                        ..
                    } if m.active_extra().lan_writable => {
                        let pin = m
                            .shared
                            .borrow()
                            .lan_pins
                            .get(&(addr.clone(), share_id.clone()))
                            .cloned();
                        Some((
                            hwnd_key(win.host.hwnd()),
                            m.active_extra().tab_id,
                            None,
                            Some((addr, share_id, rel_path, pin)),
                        ))
                    }
                    _ => None,
                }
            });
            match target {
                Some((hwnd_raw, tab_id, Some(dest), None)) => {
                    let is_move = (drop.effect & DROPEFFECT_MOVE_BIT) != 0;
                    self.spawn_file_op(tab_id, move || {
                        let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                        let res = if is_move {
                            op_move_items(owner, &drop.paths, &dest, false)
                        } else {
                            op_copy_items(owner, &drop.paths, &dest, false)
                        };
                        FileOpCompletion {
                            tab_id,
                            select_name: None,
                            start_rename: false,
                            clear_clipboard: false,
                            preserve_scroll: true,
                            clear_selection: false,
                            error: res.err(),
                        }
                    });
                }
                Some((_, tab_id, None, Some((addr, share_id, rel_path, pin)))) => {
                    self.spawn_lan_op(tab_id, move || {
                        let mut first_err = None;
                        for p in &drop.paths {
                            if let Err(e) = lan_upload_path_recursive(
                                &addr,
                                &share_id,
                                &rel_path,
                                pin.as_deref(),
                                p,
                            ) {
                                first_err = Some(e.to_string());
                                break;
                            }
                        }
                        LanOpCompletion {
                            tab_id,
                            copied_local_paths: None,
                            open_after_download: None,
                            refresh_tab: true,
                            error: first_err,
                        }
                    });
                }
                _ => {}
            }
        }

        for listing in lan_listings {
            if let Some((model_rc, tab_idx)) = self.find_window_and_tab(listing.tab_id) {
                let mut m = model_rc.borrow_mut();
                if m.tab_bar.tabs[tab_idx].generation != listing.generation {
                    continue;
                }
                m.tab_extras[tab_idx].loading = false;
                match listing.result {
                    Ok((entries, writable)) => {
                        m.tab_extras[tab_idx].lan_writable = writable;
                        let mut snap = DirSnapshot::with_capacity(entries.len());
                        for e in entries {
                            let mut flags = EntryFlags::NONE;
                            if e.is_dir {
                                flags |= EntryFlags::DIR;
                            }
                            if e.readonly {
                                flags |= EntryFlags::READONLY;
                            }
                            snap.push_entry(
                                &e.name,
                                "",
                                e.size,
                                e.modified_ft,
                                e.created_ft,
                                if e.is_dir { 0x10 } else { 0x20 },
                                -1,
                                flags,
                            );
                        }
                        m.tab_bar.tabs[tab_idx].snapshot = snap;
                        m.rebuild_tab_view_indices(tab_idx);
                        if let Some(names) = m.tab_extras[tab_idx].pending_select_names.take() {
                            m.tab_bar.tabs[tab_idx].selection = restore_selection_by_names(
                                &m.tab_bar.tabs[tab_idx].snapshot,
                                &m.tab_bar.tabs[tab_idx].view_indices,
                                &names,
                            );
                        } else {
                            m.tab_bar.tabs[tab_idx].selection.clear();
                        }
                        m.bump_tab_selection_version(tab_idx);
                        if let Some(scroll) = m.tab_extras[tab_idx].pending_scroll.take() {
                            m.tab_bar.tabs[tab_idx].scroll_offset = scroll;
                        }
                        if tab_idx == m.tab_bar.active_idx {
                            m.sync_ui_from_active_tab();
                        }
                    }
                    Err(err @ LanError::PinRequired) | Err(err @ LanError::InvalidPin) => {
                        m.tab_bar.tabs[tab_idx].snapshot = DirSnapshot::new();
                        m.tab_bar.tabs[tab_idx].view_indices.clear();
                        m.tab_extras[tab_idx].status_error = Some(err.to_string());
                        if let Location::LanShare {
                            addr,
                            host_name,
                            share_id,
                            share_name,
                            ..
                        } = listing.location
                        {
                            let invalid_previous = matches!(err, LanError::InvalidPin);
                            if invalid_previous {
                                m.shared
                                    .borrow_mut()
                                    .lan_pins
                                    .remove(&(addr.clone(), share_id.clone()));
                            }
                            let hwnd = m.hwnd;
                            m.shared.borrow().push_cmd(
                                ControllerCmd::PromptLanPin {
                                    hwnd,
                                    tab_id: listing.tab_id,
                                    addr,
                                    host_name,
                                    share_id,
                                    share_name,
                                    invalid_previous,
                                },
                                Some(hwnd),
                            );
                        }
                        if tab_idx == m.tab_bar.active_idx {
                            m.sync_ui_from_active_tab();
                        }
                    }
                    Err(err) => {
                        m.tab_bar.tabs[tab_idx].snapshot = DirSnapshot::new();
                        m.tab_bar.tabs[tab_idx].view_indices.clear();
                        m.tab_extras[tab_idx].status_error = Some(err.to_string());
                        if tab_idx == m.tab_bar.active_idx {
                            m.sync_ui_from_active_tab();
                        }
                    }
                }
                m.invalidate();
            }
        }

        for comp in lan_ops {
            if let Some(paths) = comp.copied_local_paths {
                let _ = copy_paths_to_clipboard(&paths, ClipboardEffect::Copy);
            }
            if let Some((model_rc, tab_idx)) = self.find_window_and_tab(comp.tab_id) {
                let hwnd = {
                    let mut m = model_rc.borrow_mut();
                    m.can_paste = has_clipboard_paths();
                    if let Some(err) = comp.error {
                        m.tab_extras[tab_idx].status_error = Some(err);
                        if tab_idx == m.tab_bar.active_idx {
                            m.sync_ui_from_active_tab();
                        }
                    } else if comp.refresh_tab {
                        m.start_load_for_tab(tab_idx, true);
                    } else if tab_idx == m.tab_bar.active_idx {
                        m.sync_ui_from_active_tab();
                    }
                    m.invalidate();
                    m.hwnd
                };
                if let Some(open_path) = comp.open_after_download {
                    let _ = shell_open_path(hwnd, &open_path, None);
                }
            }
        }

        for comp in update_checks {
            let target_hwnd = HWND(comp.hwnd_raw as *mut std::ffi::c_void);
            let wake_hwnd = if unsafe { IsWindow(Some(target_hwnd)).as_bool() } {
                target_hwnd
            } else {
                let raw = self.shared.borrow().active_hwnd.load(Ordering::Acquire);
                HWND(raw as *mut std::ffi::c_void)
            };
            match comp.result {
                Ok(UpdateCheckResult::Available { current, release }) => {
                    self.shared.borrow().push_cmd(
                        ControllerCmd::PromptInstallUpdate {
                            hwnd: wake_hwnd,
                            current,
                            release,
                        },
                        Some(wake_hwnd),
                    );
                }
                Ok(UpdateCheckResult::UpToDate {
                    current,
                    latest_tag,
                }) => {
                    if comp.manual {
                        self.shared.borrow().push_cmd(
                            ControllerCmd::ShowUpdateMessage {
                                hwnd: wake_hwnd,
                                title: "Check for updates".to_string(),
                                message: format!(
                                    "You're up to date!\n\nInstalled version: v{current}\nLatest release: {latest_tag}"
                                ),
                                is_error: false,
                            },
                            Some(wake_hwnd),
                        );
                    }
                }
                Err(err) => {
                    if comp.manual {
                        self.shared.borrow().push_cmd(
                            ControllerCmd::ShowUpdateMessage {
                                hwnd: wake_hwnd,
                                title: "Check for updates".to_string(),
                                message: format!(
                                    "Could not check for updates:\n{err}\n\nReleases page:\n{GITHUB_RELEASES_PAGE}"
                                ),
                                is_error: true,
                            },
                            Some(wake_hwnd),
                        );
                    }
                }
            }
        }

        for comp in update_downloads {
            let target_hwnd = HWND(comp.hwnd_raw as *mut std::ffi::c_void);
            let wake_hwnd = if unsafe { IsWindow(Some(target_hwnd)).as_bool() } {
                target_hwnd
            } else {
                let raw = self.shared.borrow().active_hwnd.load(Ordering::Acquire);
                HWND(raw as *mut std::ffi::c_void)
            };
            match comp.result {
                Ok(setup_path) => match spawn_installer_for_restart(&setup_path) {
                    Ok(()) => {
                        let hwnds: Vec<HWND> =
                            self.windows.values().map(|w| w.host.hwnd()).collect();
                        for h in hwnds {
                            self.remove_and_destroy_window(h);
                        }
                        return;
                    }
                    Err(err) => {
                        self.shared.borrow().push_cmd(
                            ControllerCmd::ShowUpdateMessage {
                                hwnd: wake_hwnd,
                                title: "Update failed".to_string(),
                                message: format!(
                                    "Downloaded {} but failed to launch the installer:\n{err}\n\nReleases page:\n{GITHUB_RELEASES_PAGE}",
                                    comp.tag_name
                                ),
                                is_error: true,
                            },
                            Some(wake_hwnd),
                        );
                    }
                },
                Err(err) => {
                    self.shared.borrow().push_cmd(
                        ControllerCmd::ShowUpdateMessage {
                            hwnd: wake_hwnd,
                            title: "Update download failed".to_string(),
                            message: format!(
                                "Failed to download {}:\n{err}\n\nReleases page:\n{GITHUB_RELEASES_PAGE}",
                                comp.tag_name
                            ),
                            is_error: true,
                        },
                        Some(wake_hwnd),
                    );
                }
            }
        }

        for (tab_id, res) in lan_manual_connects {
            match res {
                Ok(_peer) => {
                    self.refresh_network_tabs();
                    if let Some((model_rc, tab_idx)) = self.find_window_and_tab(tab_id) {
                        let mut m = model_rc.borrow_mut();
                        m.tab_extras[tab_idx].status_error = None;
                        if m.tab_bar.tabs[tab_idx].location == Location::Network {
                            m.start_load_for_tab(tab_idx, false);
                        } else if tab_idx == m.tab_bar.active_idx {
                            m.navigate_active_to(Location::Network);
                        }
                        m.invalidate();
                    }
                }
                Err(err) => {
                    if let Some((model_rc, tab_idx)) = self.find_window_and_tab(tab_id) {
                        let mut m = model_rc.borrow_mut();
                        m.tab_extras[tab_idx].status_error = Some(err.to_string());
                        m.invalidate();
                    }
                }
            }
        }

        for comp in file_ops {
            if comp.clear_clipboard {
                let _ = clear_clipboard();
            }
            if let Some((model_rc, tab_idx)) = self.find_window_and_tab(comp.tab_id) {
                let mut m = model_rc.borrow_mut();
                if comp.clear_clipboard {
                    m.can_paste = has_clipboard_paths();
                }
                if let Some(err) = comp.error {
                    m.tab_extras[tab_idx].status_error = Some(err);
                    if tab_idx == m.tab_bar.active_idx {
                        m.sync_ui_from_active_tab();
                    }
                    m.invalidate();
                    continue;
                }
                if comp.clear_selection {
                    m.tab_bar.tabs[tab_idx].selection.clear();
                    m.bump_tab_selection_version(tab_idx);
                }
                if comp.start_rename {
                    m.tab_extras[tab_idx].pending_rename_after_scan = comp.select_name;
                    m.start_load_for_tab_with_scroll(tab_idx, false, comp.preserve_scroll);
                } else if let Some(name) = comp.select_name {
                    m.start_load_for_tab_with_scroll(tab_idx, false, comp.preserve_scroll);
                    m.tab_extras[tab_idx].pending_select_names = Some(HashSet::from([name]));
                } else {
                    m.start_load_for_tab(tab_idx, true);
                }
                m.invalidate();
            }
        }
    }

    fn open_popup_for_window(
        &mut self,
        hwnd: HWND,
        _kind: PopupKind,
        anchor_x_px: i32,
        anchor_y_px: i32,
        items: Vec<rust_explorer::ui::controls::popup_menu::PopupMenuItem>,
        open_cmd_btn: Option<CommandId>,
    ) {
        let Some(win) = self.windows.get(&hwnd_key(hwnd)) else {
            return;
        };
        let (graphics, theme, dpi, shared_ctx) = {
            let mut m = win.model.borrow_mut();
            if let Some(prev) = m.active_popup.take() {
                prev.close();
            }
            m.command_bar.open_menu = open_cmd_btn;
            m.invalidate();
            let gfx = Rc::clone(&m.shared.borrow().graphics);
            let shared_clone = Rc::clone(&m.shared);
            (gfx, m.theme, m.dpi, shared_clone)
        };

        let target_hwnd = hwnd;
        if let Ok(popup) = FluentPopupMenu::show(
            hwnd,
            graphics,
            theme,
            dpi,
            anchor_x_px,
            anchor_y_px,
            items,
            Box::new(move |action| {
                shared_ctx.borrow().push_cmd(
                    ControllerCmd::PopupAction {
                        hwnd: target_hwnd,
                        action,
                    },
                    Some(target_hwnd),
                );
            }),
        ) {
            win.model.borrow_mut().active_popup = Some(popup);
        }
    }

    fn execute_command(&mut self, cmd: ControllerCmd) {
        match cmd {
            ControllerCmd::OpenPopup {
                hwnd,
                kind,
                anchor_x_px,
                anchor_y_px,
                items,
                open_cmd_btn,
            } => {
                self.open_popup_for_window(hwnd, kind, anchor_x_px, anchor_y_px, items, open_cmd_btn);
            }
            ControllerCmd::PopupAction { hwnd, action } => {
                let mut need_network_refresh = false;
                {
                    let Some(win) = self.windows.get(&hwnd_key(hwnd)) else {
                        return;
                    };
                    let mut m = win.model.borrow_mut();
                    m.command_bar.open_menu = None;
                    m.active_popup = None;
                    match action {
                        PopupMenuAction::NewFolder => {
                            if let Location::Path(parent) = m.active_tab().location.clone() {
                                let tab_id = m.active_extra().tab_id;
                                m.shared.borrow().push_cmd(
                                    ControllerCmd::ExecuteFileOp(FileOpCmd::NewFolder {
                                        hwnd,
                                        tab_id,
                                        parent,
                                    }),
                                    Some(hwnd),
                                );
                            } else if let Location::LanShare {
                                addr,
                                share_id,
                                rel_path,
                                ..
                            } = m.active_tab().location.clone()
                            {
                                if m.active_extra().lan_writable {
                                    let tab_id = m.active_extra().tab_id;
                                    let folder_name = m.unique_remote_folder_name();
                                    let pin = m
                                        .shared
                                        .borrow()
                                        .lan_pins
                                        .get(&(addr.clone(), share_id.clone()))
                                        .cloned();
                                    m.shared.borrow().push_cmd(
                                        ControllerCmd::ExecuteFileOp(FileOpCmd::LanCreateDir {
                                            tab_id,
                                            addr,
                                            share_id,
                                            rel_path: join_rel_path(&rel_path, &folder_name),
                                            pin,
                                        }),
                                        Some(hwnd),
                                    );
                                }
                            }
                        }
                        PopupMenuAction::NewTextDocument => {
                            if let Location::Path(parent) = m.active_tab().location.clone() {
                                let tab_id = m.active_extra().tab_id;
                                m.shared.borrow().push_cmd(
                                    ControllerCmd::ExecuteFileOp(FileOpCmd::NewFile {
                                        tab_id,
                                        parent,
                                    }),
                                    Some(hwnd),
                                );
                            }
                        }
                        PopupMenuAction::SortColumn(col) => m.set_sort(col, None),
                        PopupMenuAction::SortOrder(ord) => {
                            let col = m.active_tab().sort_col;
                            m.set_sort(col, Some(ord));
                        }
                        PopupMenuAction::ViewMode(vm) => m.set_view_mode(vm),
                        PopupMenuAction::ToggleShowHidden => {
                            {
                                let mut s = m.shared.borrow_mut();
                                s.config.show_hidden = !s.config.show_hidden;
                            }
                            let idx = m.tab_bar.active_idx;
                            m.rebuild_tab_view_indices(idx);
                            m.sync_ui_from_active_tab();
                            m.shared
                                .borrow()
                                .push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                        }
                        PopupMenuAction::ToggleShowExtensions => {
                            {
                                let mut s = m.shared.borrow_mut();
                                s.config.show_extensions = !s.config.show_extensions;
                            }
                            m.sync_ui_from_active_tab();
                            m.shared
                                .borrow()
                                .push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                        }
                        PopupMenuAction::CheckForUpdates => {
                            m.shared.borrow().push_cmd(
                                ControllerCmd::CheckForUpdates { hwnd, manual: true },
                                Some(hwnd),
                            );
                        }
                        PopupMenuAction::ToggleCheckUpdatesOnStartup => {
                            {
                                let mut s = m.shared.borrow_mut();
                                s.config.check_updates_on_startup =
                                    !s.config.check_updates_on_startup;
                            }
                            m.shared
                                .borrow()
                                .push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                        }
                        PopupMenuAction::ToggleDetailsPane => m.toggle_details_pane(),
                        PopupMenuAction::NavigateHistory(loc)
                        | PopupMenuAction::NavigateSibling(loc) => m.navigate_active_to(loc),
                        PopupMenuAction::SelectAll => {
                            if !WindowModel::is_home_or_this_pc(&m.active_tab().location) {
                                let idx = m.tab_bar.active_idx;
                                let count = m.tab_bar.tabs[idx].view_indices.len();
                                let ModelParts {
                                    tab_bar, viewport, ..
                                } = split_model(&mut m);
                                viewport.select_all(count, &mut tab_bar.tabs[idx].selection);
                                m.bump_tab_selection_version(idx);
                                m.sync_ui_from_active_tab();
                            }
                        }
                        PopupMenuAction::Refresh => m.refresh_active_tab(),
                        PopupMenuAction::ShareFolder { writable, with_pin } => {
                            if let Some(dir) = m.share_menu_target_dir() {
                                let pin = with_pin.then(generate_six_digit_pin);
                                let cfg = {
                                    let mut s = m.shared.borrow_mut();
                                    let cfg = s.lan_service.upsert_share(dir, writable, pin.clone());
                                    s.config.shared_folders = s.lan_service.local_shares();
                                    let uri = s.lan_service.share_lan_uri(&cfg.share_id);
                                    let clip = if let Some(ref p) = cfg.pin {
                                        format!("{uri} (PIN: {p})")
                                    } else {
                                        uri
                                    };
                                    let _ = copy_text_to_clipboard(&clip);
                                    cfg
                                };
                                let _ = cfg;
                                m.shared
                                    .borrow()
                                    .push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                                need_network_refresh = true;
                            }
                        }
                        PopupMenuAction::ToggleShareWritable => {
                            if let Some(dir) = m.share_menu_target_dir() {
                                let mut s = m.shared.borrow_mut();
                                if let Some(cur) = s.lan_service.find_share_by_path(&dir) {
                                    s.lan_service
                                        .upsert_share(cur.path, !cur.writable, cur.pin);
                                    s.config.shared_folders = s.lan_service.local_shares();
                                    s.push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                                    need_network_refresh = true;
                                }
                            }
                        }
                        PopupMenuAction::RotateSharePin => {
                            if let Some(dir) = m.share_menu_target_dir() {
                                let pin = generate_six_digit_pin();
                                let mut s = m.shared.borrow_mut();
                                if let Some(cur) = s.lan_service.find_share_by_path(&dir) {
                                    let cfg = s.lan_service.upsert_share(
                                        cur.path,
                                        cur.writable,
                                        Some(pin.clone()),
                                    );
                                    s.config.shared_folders = s.lan_service.local_shares();
                                    let uri = s.lan_service.share_lan_uri(&cfg.share_id);
                                    let _ = copy_text_to_clipboard(&format!("{uri} (PIN: {pin})"));
                                    s.push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                                    need_network_refresh = true;
                                }
                            }
                        }
                        PopupMenuAction::ClearSharePin => {
                            if let Some(dir) = m.share_menu_target_dir() {
                                let mut s = m.shared.borrow_mut();
                                if let Some(cur) = s.lan_service.find_share_by_path(&dir) {
                                    s.lan_service.upsert_share(cur.path, cur.writable, None);
                                    s.config.shared_folders = s.lan_service.local_shares();
                                    s.push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                                    need_network_refresh = true;
                                }
                            }
                        }
                        PopupMenuAction::CopyShareAddress => match m.active_tab().location.clone() {
                            Location::LanShare {
                                addr,
                                share_id,
                                rel_path,
                                ..
                            } => {
                                let uri = if rel_path.is_empty() {
                                    format!("lan://{addr}/{share_id}")
                                } else {
                                    format!("lan://{addr}/{share_id}/{rel_path}")
                                };
                                let _ = copy_text_to_clipboard(&uri);
                            }
                            Location::Path(_) => {
                                if let Some(dir) = m.share_menu_target_dir() {
                                    let s = m.shared.borrow();
                                    if let Some(cur) = s.lan_service.find_share_by_path(&dir) {
                                        let uri = s.lan_service.share_lan_uri(&cur.share_id);
                                        let text = if let Some(ref p) = cur.pin {
                                            format!("{uri} (PIN: {p})")
                                        } else {
                                            uri
                                        };
                                        let _ = copy_text_to_clipboard(&text);
                                    }
                                }
                            }
                            _ => {}
                        },
                        PopupMenuAction::StopSharingFolder => {
                            if let Some(dir) = m.share_menu_target_dir() {
                                let mut s = m.shared.borrow_mut();
                                if s.lan_service.remove_share_by_path(&dir) {
                                    s.config.shared_folders = s.lan_service.local_shares();
                                    s.push_cmd(ControllerCmd::SaveConfig, Some(hwnd));
                                    need_network_refresh = true;
                                }
                            }
                        }
                        PopupMenuAction::ConnectLanPeer => {
                            let tab_id = m.active_extra().tab_id;
                            m.shared.borrow().push_cmd(
                                ControllerCmd::PromptConnectLanPeer { hwnd, tab_id },
                                Some(hwnd),
                            );
                        }
                        PopupMenuAction::OpenWindowsNetwork => {
                            m.shared.borrow().push_cmd(
                                ControllerCmd::ExecuteFileOp(FileOpCmd::OpenNetwork(hwnd)),
                                Some(hwnd),
                            );
                        }
                        PopupMenuAction::DownloadRemoteSelected => {
                            if let Location::LanShare {
                                addr,
                                share_id,
                                rel_path,
                                ..
                            } = m.active_tab().location.clone()
                            {
                                let file_names = m.selected_remote_names(false);
                                if !file_names.is_empty() {
                                    let tab_id = m.active_extra().tab_id;
                                    let s = m.shared.borrow();
                                    let dest_dir = s
                                        .known_folders
                                        .downloads
                                        .clone()
                                        .unwrap_or_else(std::env::temp_dir);
                                    let pin = s
                                        .lan_pins
                                        .get(&(addr.clone(), share_id.clone()))
                                        .cloned();
                                    s.push_cmd(
                                        ControllerCmd::ExecuteFileOp(FileOpCmd::LanDownloadToDir {
                                            tab_id,
                                            addr,
                                            share_id,
                                            rel_path,
                                            file_names,
                                            dest_dir,
                                            pin,
                                        }),
                                        Some(hwnd),
                                    );
                                }
                            }
                        }
                        PopupMenuAction::EnterSharePin => {
                            if let Location::LanShare {
                                addr,
                                host_name,
                                share_id,
                                share_name,
                                ..
                            } = m.active_tab().location.clone()
                            {
                                let tab_id = m.active_extra().tab_id;
                                m.shared.borrow().push_cmd(
                                    ControllerCmd::PromptLanPin {
                                        hwnd,
                                        tab_id,
                                        addr,
                                        host_name,
                                        share_id,
                                        share_name,
                                        invalid_previous: false,
                                    },
                                    Some(hwnd),
                                );
                            }
                        }
                        PopupMenuAction::Custom(code) => match code {
                            1 => m.trigger_command_action(CommandId::Restore),
                            2 => m.trigger_command_action(CommandId::EmptyRecycleBin),
                            _ => {}
                        },
                    }
                    m.invalidate();
                }
                if need_network_refresh {
                    self.refresh_network_tabs();
                }
            }
            ControllerCmd::OpenShellContextMenu {
                hwnd,
                paths,
                screen_pt,
            } => {
                if let Some(win) = self.windows.get(&hwnd_key(hwnd)) {
                    let menu_host = Rc::clone(&win.menu_host);
                    let _ = menu_host.popup_for_paths(hwnd, &paths, screen_pt);
                    if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                        if let Some(win) = self.windows.get(&hwnd_key(hwnd)) {
                            win.model.borrow_mut().refresh_active_tab();
                        }
                    }
                }
            }
            ControllerCmd::OpenRecycleContextMenu {
                hwnd,
                screen_pt,
                has_selection,
                item_count,
            } => {
                use rust_explorer::ui::controls::popup_menu::PopupMenuItem;
                let items = vec![
                    PopupMenuItem {
                        id: 1,
                        label: "Restore".to_string(),
                        glyph: Some("\u{E777}"),
                        shortcut: None,
                        checked: false,
                        enabled: has_selection,
                        separator_before: false,
                        action: PopupMenuAction::Custom(1),
                    },
                    PopupMenuItem {
                        id: 2,
                        label: "Empty Recycle Bin".to_string(),
                        glyph: Some("\u{E74D}"),
                        shortcut: None,
                        checked: false,
                        enabled: item_count > 0,
                        separator_before: true,
                        action: PopupMenuAction::Custom(2),
                    },
                ];
                self.open_popup_for_window(
                    hwnd,
                    PopupKind::History,
                    screen_pt.x,
                    screen_pt.y,
                    items,
                    None,
                );
            }
            ControllerCmd::StartDragDrop { hwnd, paths } => {
                release_mouse_capture_if_owned(hwnd);
                let _ = start_drag_drop(&paths);
                if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    if let Some(win) = self.windows.get(&hwnd_key(hwnd)) {
                        win.model.borrow_mut().refresh_active_tab();
                    }
                }
            }
            ControllerCmd::TearOffTab {
                source_hwnd,
                tab_idx,
                screen_pt,
            } => {
                let _ = self.tear_off_tab(source_hwnd, tab_idx, screen_pt);
            }
            ControllerCmd::FinishTabDrag {
                source_hwnd,
                tab_idx,
                screen_pt,
            } => {
                if let Some(target_hwnd) = self.find_window_tab_strip_at(screen_pt, source_hwnd) {
                    let _ = self.merge_tab(source_hwnd, tab_idx, target_hwnd);
                }
            }
            ControllerCmd::CloseWindow(hwnd) => {
                if self.windows.contains_key(&hwnd_key(hwnd)) {
                    self.remove_and_destroy_window(hwnd);
                } else {
                    self.remove_window_record(hwnd);
                }
            }
            ControllerCmd::SyncPaneWidths {
                hwnd,
                nav_width_dip,
                details_width_dip,
                show_details_pane,
            } => {
                if let Some(win) = self.windows.get(&hwnd_key(hwnd)) {
                    win.host
                        .set_pane_widths(nav_width_dip, details_width_dip, show_details_pane);
                }
            }
            ControllerCmd::SetWindowTitle { hwnd, title } => {
                if let Some(win) = self.windows.get(&hwnd_key(hwnd)) {
                    win.host.set_title(&title);
                }
            }
            ControllerCmd::NewWindow(loc) => {
                let _ = self.open_window(loc, true, None);
            }
            ControllerCmd::PromptConnectLanPeer { hwnd, tab_id } => {
                if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    return;
                }
                if let Some(raw_addr) = prompt_text_dialog(
                    hwnd,
                    "Connect to Rust Explorer on LAN",
                    "Enter the other PC's IP or IP:port (e.g. 192.168.1.42:45778):",
                    "",
                    false,
                ) {
                    let trimmed = raw_addr.trim().to_string();
                    if !trimmed.is_empty() {
                        let (lan_service, mailbox, tab_routes) = {
                            let s = self.shared.borrow();
                            (
                                Arc::clone(&s.lan_service),
                                Arc::clone(&s.mailbox),
                                Arc::clone(&s.tab_routes),
                            )
                        };
                        let _ = std::thread::Builder::new()
                            .name("lan-connect".to_string())
                            .spawn(move || {
                                let res = lan_service.connect_manual_peer(&trimmed);
                                if let Ok(mut mb) = mailbox.lock() {
                                    mb.lan_manual_connects.push_back((tab_id, res));
                                }
                                SharedAppContext::wake_tab(
                                    &tab_routes,
                                    tab_id,
                                    WM_APP_DRAIN_CMDS,
                                    WPARAM(0),
                                );
                            });
                    }
                }
            }
            ControllerCmd::PromptLanPin {
                hwnd,
                tab_id,
                addr,
                host_name,
                share_id,
                share_name,
                invalid_previous,
            } => {
                if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    return;
                }
                let prompt = if invalid_previous {
                    format!("Incorrect PIN for \"{share_name}\" on {host_name}.\nEnter 6-digit PIN:")
                } else {
                    format!("Enter 6-digit PIN to open \"{share_name}\" on {host_name}:")
                };
                if let Some(pin) = prompt_text_dialog(hwnd, "Enter Share PIN", &prompt, "", true) {
                    let cleaned = pin.trim().to_string();
                    if !cleaned.is_empty() {
                        self.shared
                            .borrow_mut()
                            .lan_pins
                            .insert((addr, share_id), cleaned);
                        if let Some((model_rc, tab_idx)) = self.find_window_and_tab(tab_id) {
                            let mut m = model_rc.borrow_mut();
                            m.start_load_for_tab(tab_idx, false);
                            m.invalidate();
                        }
                    }
                }
            }
            ControllerCmd::CheckForUpdates { hwnd, manual } => {
                self.spawn_update_check(hwnd, manual);
            }
            ControllerCmd::PromptInstallUpdate {
                hwnd,
                current,
                release,
            } => {
                if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    return;
                }
                let notes_preview = release
                    .body
                    .lines()
                    .filter(|l| !l.trim().is_empty())
                    .take(6)
                    .collect::<Vec<_>>()
                    .join("\n");
                let mut message = format!(
                    "A new version of Rust Explorer is available!\n\nCurrent version: v{current}\nLatest version: {}",
                    release.tag_name
                );
                if !notes_preview.is_empty() {
                    message.push_str("\n\nRelease notes:\n");
                    message.push_str(&notes_preview);
                }
                if release.setup_download_url.is_some() {
                    message.push_str("\n\nDownload, install, and restart now?");
                    if confirm_yes_no(hwnd, "Update available", &message) {
                        self.spawn_update_download(hwnd, release);
                    }
                } else {
                    message.push_str(&format!(
                        "\n\nNo installer asset was found on this release.\nOpen releases page:\n{}",
                        release.html_url
                    ));
                    show_info_dialog(hwnd, "Update available", &message, false);
                }
            }
            ControllerCmd::ShowUpdateMessage {
                hwnd,
                title,
                message,
                is_error,
            } => {
                if !unsafe { IsWindow(Some(hwnd)).as_bool() } {
                    return;
                }
                show_info_dialog(hwnd, &title, &message, is_error);
            }
            ControllerCmd::RefreshDrives => self.spawn_drives_refresh(),
            ControllerCmd::SaveConfig => self.shared.borrow().save_config(),
            ControllerCmd::ExecuteFileOp(op) => self.execute_file_op(op),
        }
    }

    fn execute_file_op(&mut self, op: FileOpCmd) {
        match op {
            FileOpCmd::CopyToClipboard {
                hwnd,
                paths,
                effect,
            } => {
                let _ = copy_paths_to_clipboard(&paths, effect);
                if let Some(win) = self.windows.get(&hwnd_key(hwnd)) {
                    let mut m = win.model.borrow_mut();
                    m.can_paste = has_clipboard_paths();
                    m.sync_ui_from_active_tab();
                    win.host.invalidate();
                }
            }
            FileOpCmd::Paste {
                hwnd,
                tab_id,
                dest_dir,
            } => {
                if let Some((paths, effect)) = read_paths_from_clipboard() {
                    let hwnd_raw = hwnd_key(hwnd);
                    self.spawn_file_op(tab_id, move || {
                        let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                        let res = match effect {
                            ClipboardEffect::Copy => op_copy_items(owner, &paths, &dest_dir, false),
                            ClipboardEffect::Move => op_move_items(owner, &paths, &dest_dir, false),
                        };
                        FileOpCompletion {
                            tab_id,
                            select_name: None,
                            start_rename: false,
                            clear_clipboard: res.is_ok() && matches!(effect, ClipboardEffect::Move),
                            preserve_scroll: true,
                            clear_selection: false,
                            error: res.err(),
                        }
                    });
                }
            }
            FileOpCmd::Delete {
                hwnd,
                tab_id,
                paths,
                permanent,
            } => {
                let hwnd_raw = hwnd_key(hwnd);
                self.spawn_file_op(tab_id, move || {
                    let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                    let res = op_delete_items(owner, &paths, permanent, false);
                    FileOpCompletion {
                        tab_id,
                        select_name: None,
                        start_rename: false,
                        clear_clipboard: false,
                        preserve_scroll: true,
                        clear_selection: false,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::Rename {
                hwnd,
                tab_id,
                item_path,
                new_name,
            } => {
                let hwnd_raw = hwnd_key(hwnd);
                self.spawn_file_op(tab_id, move || {
                    let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                    let res = op_rename_item(owner, &item_path, &new_name, false);
                    FileOpCompletion {
                        tab_id,
                        select_name: res.is_ok().then_some(new_name),
                        start_rename: false,
                        clear_clipboard: false,
                        preserve_scroll: true,
                        clear_selection: true,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::NewFolder {
                hwnd,
                tab_id,
                parent,
            } => {
                let hwnd_raw = hwnd_key(hwnd);
                self.spawn_file_op(tab_id, move || {
                    let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                    let name = generate_unique_name(&parent, "New folder", None);
                    let res = op_new_folder(owner, &parent, &name, false);
                    FileOpCompletion {
                        tab_id,
                        select_name: res.is_ok().then_some(name),
                        start_rename: true,
                        clear_clipboard: false,
                        preserve_scroll: true,
                        clear_selection: false,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::NewFile { tab_id, parent } => {
                self.spawn_file_op(tab_id, move || {
                    let name = generate_unique_name(&parent, "New Text Document", Some("txt"));
                    let res = op_new_file(&parent, &name);
                    FileOpCompletion {
                        tab_id,
                        select_name: res.is_ok().then_some(name),
                        start_rename: true,
                        clear_clipboard: false,
                        preserve_scroll: true,
                        clear_selection: false,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::RestoreRecycle {
                hwnd,
                tab_id,
                items,
            } => {
                let hwnd_raw = hwnd_key(hwnd);
                self.spawn_file_op(tab_id, move || {
                    let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                    let refs: Vec<&RecycleItem> = items.iter().collect();
                    let res = restore_recycle_items(owner, &refs);
                    FileOpCompletion {
                        tab_id,
                        select_name: None,
                        start_rename: false,
                        clear_clipboard: false,
                        preserve_scroll: false,
                        clear_selection: true,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::DeleteRecycle {
                hwnd,
                tab_id,
                items,
            } => {
                let hwnd_raw = hwnd_key(hwnd);
                self.spawn_file_op(tab_id, move || {
                    let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                    let refs: Vec<&RecycleItem> = items.iter().collect();
                    let res = delete_recycle_items(owner, &refs);
                    FileOpCompletion {
                        tab_id,
                        select_name: None,
                        start_rename: false,
                        clear_clipboard: false,
                        preserve_scroll: false,
                        clear_selection: true,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::EmptyRecycle { hwnd, tab_id } => {
                let hwnd_raw = hwnd_key(hwnd);
                self.spawn_file_op(tab_id, move || {
                    let owner = HWND(hwnd_raw as *mut std::ffi::c_void);
                    let res = empty_recycle_bin(owner);
                    FileOpCompletion {
                        tab_id,
                        select_name: None,
                        start_rename: false,
                        clear_clipboard: false,
                        preserve_scroll: false,
                        clear_selection: true,
                        error: res.err(),
                    }
                });
            }
            FileOpCmd::OpenPath { hwnd, path, verb } => {
                let _ = shell_open_path(hwnd, &path, verb.as_deref());
            }
            FileOpCmd::OpenNetwork(hwnd) => {
                let _ = shell_open_network(hwnd);
            }
            FileOpCmd::RequestBreadcrumbSubdirs {
                hwnd,
                parent_path,
                current_child,
                anchor_x_px,
                anchor_y_px,
            } => {
                let Some(alive) = self
                    .windows
                    .get(&hwnd_key(hwnd))
                    .map(|w| Arc::clone(&w.model.borrow().alive))
                else {
                    return;
                };
                let mailbox = Arc::clone(&self.shared.borrow().mailbox);
                let hwnd_raw = hwnd_key(hwnd);
                let _ = std::thread::Builder::new()
                    .name("breadcrumb-subdirs".to_string())
                    .spawn(move || {
                        let result = list_subdirs(&parent_path);
                        if let Ok(mut mb) = mailbox.lock() {
                            mb.breadcrumb_subdirs.push_back(BreadcrumbSubdirsCompletion {
                                hwnd_raw,
                                anchor_x_px,
                                anchor_y_px,
                                current_child,
                                result,
                            });
                        }
                        SharedAppContext::wake_window_if_alive(
                            hwnd_raw,
                            &alive,
                            WM_APP_DRAIN_CMDS,
                            WPARAM(0),
                        );
                    });
            }
            FileOpCmd::LanCopyToClipboard {
                tab_id,
                addr,
                share_id,
                rel_path,
                file_names,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    let cache_dir = std::env::temp_dir()
                        .join("rust-explorer-lan-cache")
                        .join(&share_id);
                    let mut downloaded = Vec::with_capacity(file_names.len());
                    for name in file_names {
                        let remote_rel = join_rel_path(&rel_path, &name);
                        let dest = cache_dir.join(&name);
                        if let Err(e) =
                            lan_download_file(&addr, &share_id, &remote_rel, pin.as_deref(), &dest)
                        {
                            return LanOpCompletion {
                                tab_id,
                                copied_local_paths: None,
                                open_after_download: None,
                                refresh_tab: false,
                                error: Some(e.to_string()),
                            };
                        }
                        downloaded.push(dest);
                    }
                    LanOpCompletion {
                        tab_id,
                        copied_local_paths: Some(downloaded),
                        open_after_download: None,
                        refresh_tab: false,
                        error: None,
                    }
                });
            }
            FileOpCmd::LanDownloadToDir {
                tab_id,
                addr,
                share_id,
                rel_path,
                file_names,
                dest_dir,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    for name in file_names {
                        let remote_rel = join_rel_path(&rel_path, &name);
                        let dest = dest_dir.join(&name);
                        if let Err(e) =
                            lan_download_file(&addr, &share_id, &remote_rel, pin.as_deref(), &dest)
                        {
                            return LanOpCompletion {
                                tab_id,
                                copied_local_paths: None,
                                open_after_download: None,
                                refresh_tab: false,
                                error: Some(e.to_string()),
                            };
                        }
                    }
                    LanOpCompletion {
                        tab_id,
                        copied_local_paths: None,
                        open_after_download: None,
                        refresh_tab: false,
                        error: None,
                    }
                });
            }
            FileOpCmd::LanOpenFile {
                tab_id,
                addr,
                share_id,
                rel_path,
                file_name,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    let remote_rel = join_rel_path(&rel_path, &file_name);
                    let dest = std::env::temp_dir()
                        .join("rust-explorer-lan-cache")
                        .join(&share_id)
                        .join(&file_name);
                    match lan_download_file(&addr, &share_id, &remote_rel, pin.as_deref(), &dest) {
                        Ok(_) => LanOpCompletion {
                            tab_id,
                            copied_local_paths: None,
                            open_after_download: Some(dest),
                            refresh_tab: false,
                            error: None,
                        },
                        Err(e) => LanOpCompletion {
                            tab_id,
                            copied_local_paths: None,
                            open_after_download: None,
                            refresh_tab: false,
                            error: Some(e.to_string()),
                        },
                    }
                });
            }
            FileOpCmd::LanUploadPaths {
                tab_id,
                addr,
                share_id,
                rel_path,
                paths,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    let mut first_err = None;
                    for p in &paths {
                        if let Err(e) = lan_upload_path_recursive(
                            &addr,
                            &share_id,
                            &rel_path,
                            pin.as_deref(),
                            p,
                        ) {
                            first_err = Some(e.to_string());
                            break;
                        }
                    }
                    LanOpCompletion {
                        tab_id,
                        copied_local_paths: None,
                        open_after_download: None,
                        refresh_tab: true,
                        error: first_err,
                    }
                });
            }
            FileOpCmd::LanCreateDir {
                tab_id,
                addr,
                share_id,
                rel_path,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    let err = lan_create_dir(&addr, &share_id, &rel_path, pin.as_deref())
                        .err()
                        .map(|e| e.to_string());
                    LanOpCompletion {
                        tab_id,
                        copied_local_paths: None,
                        open_after_download: None,
                        refresh_tab: err.is_none(),
                        error: err,
                    }
                });
            }
            FileOpCmd::LanRename {
                tab_id,
                addr,
                share_id,
                rel_path,
                new_name,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    let err = lan_rename(&addr, &share_id, &rel_path, &new_name, pin.as_deref())
                        .err()
                        .map(|e| e.to_string());
                    LanOpCompletion {
                        tab_id,
                        copied_local_paths: None,
                        open_after_download: None,
                        refresh_tab: err.is_none(),
                        error: err,
                    }
                });
            }
            FileOpCmd::LanDelete {
                tab_id,
                addr,
                share_id,
                rel_paths,
                pin,
            } => {
                self.spawn_lan_op(tab_id, move || {
                    let mut first_err = None;
                    for rp in &rel_paths {
                        if let Err(e) = lan_delete(&addr, &share_id, rp, pin.as_deref()) {
                            first_err = Some(e.to_string());
                            break;
                        }
                    }
                    LanOpCompletion {
                        tab_id,
                        copied_local_paths: None,
                        open_after_download: None,
                        refresh_tab: true,
                        error: first_err,
                    }
                });
            }
        }
    }

    fn start_ipc(&self) -> IpcServerHandle {
        let mailbox = Arc::clone(&self.shared.borrow().mailbox);
        let active_hwnd = Arc::clone(&self.shared.borrow().active_hwnd);
        start_ipc_server_on(
            DEFAULT_IPC_PIPE_NAME,
            Box::new(move |incoming| {
                if let Ok(mut mb) = mailbox.lock() {
                    mb.ipc_opens.push_back(incoming);
                }
                let raw = active_hwnd.load(Ordering::Acquire);
                if raw != 0 {
                    let hwnd = HWND(raw as *mut std::ffi::c_void);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_APP_DRAIN_CMDS, WPARAM(0), LPARAM(0));
                    }
                }
            }),
        )
    }
}

struct MutexHandleGuard(HANDLE);

impl Drop for MutexHandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

fn main() {
    let startup_arg = std::env::args_os().nth(1);
    let startup_path = parse_startup_path_arg(startup_arg.as_deref());

    let mutex =
        unsafe { CreateMutexW(None, false, w!("Local\\rust-explorer-single-instance-v1")) };
    let _instance_guard = match mutex {
        Ok(h) => {
            let already_exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            if already_exists {
                for attempt in 0..20 {
                    if try_send_ipc_open(startup_path.as_deref()) {
                        unsafe {
                            let _ = CloseHandle(h);
                        }
                        return;
                    }
                    if attempt < 19 {
                        std::thread::sleep(Duration::from_millis(25));
                    }
                }
            }
            Some(MutexHandleGuard(h))
        }
        Err(_) => {
            if try_send_ipc_open(startup_path.as_deref()) {
                return;
            }
            None
        }
    };

    let _ole = match OleGuard::init() {
        Ok(g) => g,
        Err(_) => return,
    };

    ExplorerWindowHost::enable_per_monitor_v2_dpi_awareness();

    let mut controller = match AppController::new(true) {
        Ok(c) => c,
        Err(_) => return,
    };

    let initial_location = match startup_path {
        Some(p) if is_unc_path(&p) || p.is_dir() => Location::Path(p),
        Some(p) => resolve_fallback_location(&p),
        None => Location::Home,
    };

    let first_hwnd = match controller.open_window(initial_location, true, None) {
        Ok(h) => h,
        Err(_) => return,
    };

    if controller.shared.borrow().config.check_updates_on_startup {
        controller.spawn_update_check(first_hwnd, false);
    }

    let _ipc = controller.start_ipc();
    controller.process_pending_commands();

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        controller.process_pending_commands();
    }

    controller.shared.borrow().save_config();
}

#[cfg(test)]
mod tests {
    use super::*;
    use rust_explorer::core::snapshot::EntryFlags;

    #[test]
    fn test_address_input_and_startup_arg_parsing() {
        assert_eq!(parse_address_input("  Home "), Some(Location::Home));
        assert_eq!(parse_address_input("this pc"), Some(Location::ThisPc));
        assert_eq!(
            parse_address_input("Recycle Bin"),
            Some(Location::RecycleBin)
        );
        assert_eq!(
            parse_address_input(r#"  "C:\Windows\System32"  "#),
            Some(Location::Path(PathBuf::from(r"C:\Windows\System32")))
        );
        assert_eq!(parse_address_input("   "), None);

        let tmp = tempfile::tempdir().expect("tempdir");
        let fpath = tmp.path().join("sample.txt");
        std::fs::write(&fpath, b"hi").expect("write");
        assert_eq!(
            parse_startup_path_arg(Some(fpath.as_os_str())),
            Some(tmp.path().to_path_buf())
        );
        assert_eq!(
            parse_startup_path_arg(Some(tmp.path().as_os_str())),
            Some(tmp.path().to_path_buf())
        );
        assert_eq!(parse_startup_path_arg(None), None);
    }

    #[test]
    fn test_restore_selection_and_unique_names() {
        let mut snap = DirSnapshot::new();
        snap.push_entry("alpha.txt", "", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        snap.push_entry("beta.txt", "", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        snap.push_entry("gamma.txt", "", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        let view = vec![2, 0, 1];
        let names = HashSet::from(["alpha.txt".to_string(), "missing.txt".to_string()]);
        let restored = restore_selection_by_names(&snap, &view, &names);
        assert_eq!(restored, HashSet::from([1]));

        let tmp = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            generate_unique_name(tmp.path(), "New folder", None),
            "New folder"
        );
        std::fs::create_dir(tmp.path().join("New folder")).unwrap();
        assert_eq!(
            generate_unique_name(tmp.path(), "New folder", None),
            "New folder (2)"
        );
        std::fs::write(tmp.path().join("New Text Document.txt"), b"").unwrap();
        assert_eq!(
            generate_unique_name(tmp.path(), "New Text Document", Some("txt")),
            "New Text Document (2).txt"
        );
    }

    #[test]
    fn test_app_controller_multi_window_tear_off_and_merge() {
        let _ole = OleGuard::init().expect("OLE init");
        let mut ctrl = AppController::new(false).expect("AppController::new");

        let hwnd1 = ctrl
            .open_window(Location::Home, false, None)
            .expect("open window 1");
        assert_eq!(ctrl.window_count(), 1);

        {
            let win1 = &ctrl.windows[&hwnd_key(hwnd1)];
            win1.model.borrow_mut().add_and_activate_tab(Location::ThisPc);
            assert_eq!(win1.model.borrow().tab_bar.tabs.len(), 2);
        }

        // Tear off tab 1 (ThisPc) into a second window
        let hwnd2 = ctrl
            .tear_off_tab(hwnd1, 1, POINT { x: 400, y: 200 })
            .expect("tear off tab");
        assert_ne!(hwnd1, hwnd2);
        assert_eq!(ctrl.window_count(), 2);
        assert_eq!(
            ctrl.windows[&hwnd_key(hwnd1)].model.borrow().tab_bar.tabs.len(),
            1
        );
        assert_eq!(
            ctrl.windows[&hwnd_key(hwnd2)]
                .model
                .borrow()
                .active_tab()
                .location,
            Location::ThisPc
        );

        // Merge window 2's sole tab back into window 1 -> closes window 2
        assert!(ctrl.merge_tab(hwnd2, 0, hwnd1));
        assert_eq!(ctrl.window_count(), 1);
        assert_eq!(
            ctrl.windows[&hwnd_key(hwnd1)].model.borrow().tab_bar.tabs.len(),
            2
        );

        ctrl.remove_and_destroy_window(hwnd1);
        assert_eq!(ctrl.window_count(), 0);
    }

    #[test]
    fn test_scroll_preserved_across_sync_ui_and_file_op_reload() {
        let _ole = OleGuard::init().expect("OLE init");
        let tmp = tempfile::tempdir().expect("tempdir");
        for i in 0..80 {
            std::fs::write(tmp.path().join(format!("item_{i:03}.txt")), b"x").unwrap();
        }
        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::Path(tmp.path().to_path_buf()), false, None)
            .expect("open window");

        let win = &ctrl.windows[&hwnd_key(hwnd)];
        {
            let mut m = win.model.borrow_mut();
            let snap = scan_directory(tmp.path(), None).expect("scan");
            m.tab_bar.tabs[0].snapshot = snap;
            m.rebuild_tab_view_indices(0);
            m.sync_ui_from_active_tab();
        }

        let mut handler = ExplorerWindowHandler {
            model: Rc::clone(&win.model),
        };
        let vp_rect = win.model.borrow().layout.viewport;
        assert!(handler.on_mouse_wheel(-5.0, 0.0, vp_rect.x + 20.0, vp_rect.y + 40.0, 0));
        let scrolled = win.model.borrow().viewport.scroll_offset;
        assert!(scrolled > 0.0);

        // sync_ui_from_active_tab (triggered by clicks/keys/marquee) must NOT reset scroll_offset
        {
            let mut m = win.model.borrow_mut();
            m.sync_ui_from_active_tab();
            assert!((m.viewport.scroll_offset - scrolled).abs() < 0.01);
            assert!((m.active_tab().scroll_offset - scrolled).abs() < 0.01);
        }

        // Navigating via End key + sync_ui_from_active_tab must keep scroll_offset at bottom
        assert!(handler.on_key_down(VK_END.0, LPARAM(0)));
        let end_scroll = win.model.borrow().viewport.scroll_offset;
        assert!(end_scroll > scrolled);
        assert!((win.model.borrow().active_tab().scroll_offset - end_scroll).abs() < 0.01);

        // Simulated Rename/NewFolder/NewFile reload preserves pending_scroll
        {
            let mut m = win.model.borrow_mut();
            m.start_load_for_tab_with_scroll(0, false, true);
            assert_eq!(m.tab_extras[0].pending_scroll, Some(end_scroll));
            assert!((m.viewport.scroll_offset - end_scroll).abs() < 0.01);
        }

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_watcher_rescan_preserves_active_inline_rename() {
        let _ole = OleGuard::init().expect("OLE init");
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(tmp.path().join("New folder")).unwrap();
        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::Path(tmp.path().to_path_buf()), false, None)
            .expect("open window");

        let tab_id = {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let mut m = win.model.borrow_mut();
            let snap = scan_directory(tmp.path(), None).expect("scan");
            m.tab_bar.tabs[0].snapshot = snap;
            m.rebuild_tab_view_indices(0);
            m.tab_bar.tabs[0].selection.insert(0);
            m.sync_ui_from_active_tab();
            m.open_rename_edit();
            assert!(m.inline_edit.is_open());
            m.tab_extras[0].tab_id
        };

        // Simulate DirWatcher WM_APP_DIR_CHANGED firing while inline rename is open
        let token = ctrl.windows[&hwnd_key(hwnd)].model.borrow().tab_extras[0].watch_token;
        let mut handler = ExplorerWindowHandler {
            model: Rc::clone(&ctrl.windows[&hwnd_key(hwnd)].model),
        };
        let _ = handler.on_app_message(hwnd, WM_APP_DIR_CHANGED, WPARAM(token as usize), LPARAM(0));

        assert!(
            ctrl.windows[&hwnd_key(hwnd)]
                .model
                .borrow()
                .inline_edit
                .is_open(),
            "WM_APP_DIR_CHANGED must not close active inline rename"
        );

        // Simulate watcher scan finishing with another folder sorted before "New folder"
        std::fs::create_dir(tmp.path().join("AAA_before")).unwrap();
        let new_snap = scan_directory(tmp.path(), None).expect("rescan");
        let gen = ctrl.windows[&hwnd_key(hwnd)]
            .model
            .borrow()
            .active_tab()
            .generation;
        ctrl.shared.borrow().mailbox.lock().unwrap().scans.push_back(ScanCompletion {
            tab_id,
            generation: gen,
            path: tmp.path().to_path_buf(),
            path_still_exists: true,
            result: Ok(new_snap),
        });
        ctrl.process_pending_commands();

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let m = win.model.borrow();
            assert!(m.inline_edit.is_open());
            assert_eq!(
                m.inline_edit.mode(),
                Some(InlineEditMode::Rename {
                    target_idx: 1,
                    is_dir: true,
                })
            );
        }

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_drag_capture_cleanup_and_clipboard_cache() {
        let _ole = OleGuard::init().expect("OLE init");
        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::Home, false, None)
            .expect("open window");

        let win = &ctrl.windows[&hwnd_key(hwnd)];
        let mut handler = ExplorerWindowHandler {
            model: Rc::clone(&win.model),
        };

        // Start nav splitter drag -> acquires capture; mouse_up releases capture & clears drag
        let splitter = win.model.borrow().layout.nav_splitter;
        assert!(handler.on_mouse_down(
            MouseButton::Left,
            splitter.x + 1.0,
            splitter.y + 10.0,
            0,
            1
        ));
        assert!(win.model.borrow().dragging_nav_splitter);
        assert_eq!(unsafe { GetCapture() }, hwnd);
        assert!(handler.on_mouse_up(
            MouseButton::Left,
            splitter.x + 1.0,
            splitter.y + 10.0,
            0
        ));
        assert!(!win.model.borrow().dragging_nav_splitter);
        assert_ne!(unsafe { GetCapture() }, hwnd);

        // Start another drag and lose capture via ReleaseCapture() -> WM_CAPTURECHANGED cleans up
        assert!(handler.on_mouse_down(
            MouseButton::Left,
            splitter.x + 1.0,
            splitter.y + 10.0,
            0,
            1
        ));
        assert!(win.model.borrow().dragging_nav_splitter);
        unsafe {
            let _ = ReleaseCapture();
        }
        assert!(!win.model.borrow().dragging_nav_splitter);

        // Hover details pane scrollbar then leave -> hovered and uncaptured drag cleared
        {
            let mut m = win.model.borrow_mut();
            m.details_pane.scrollbar.hovered = true;
            m.dragging_tab = true;
        }
        handler.on_mouse_leave();
        {
            let m = win.model.borrow();
            assert!(!m.details_pane.scrollbar.hovered);
            assert!(!m.dragging_tab);
        }

        // Fast clipboard check API compiles and updates cached can_paste on WM_CLIPBOARDUPDATE
        let _ = rust_explorer::shell::clipboard::has_clipboard_paths();
        let _ = handler.on_app_message(hwnd, WM_CLIPBOARDUPDATE_MSG, WPARAM(0), LPARAM(0));

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_deleted_active_dir_access_denied_falls_back_and_drops_watcher() {
        let _ole = OleGuard::init().expect("OLE init");
        let tmp = tempfile::tempdir().expect("tempdir");
        let parent = tmp.path().join("parent");
        let sub = parent.join("sub");
        std::fs::create_dir_all(&sub).expect("create sub");

        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::Path(sub.clone()), false, None)
            .expect("open window");

        let (tab_id, gen, old_token) = {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let m = win.model.borrow();
            assert!(
                m.tab_bar.tabs[0].watcher.is_some(),
                "watcher should be active on opened directory"
            );
            (
                m.tab_extras[0].tab_id,
                m.tab_bar.tabs[0].generation,
                m.tab_extras[0].watch_token,
            )
        };

        // Delete `sub` externally; while watcher handle was open, Windows may report
        // AccessDenied (delete-pending) on scan or NotFound once unlinked.
        std::fs::remove_dir(&sub).expect("remove sub");

        ctrl.shared.borrow().mailbox.lock().unwrap().scans.push_back(ScanCompletion {
            tab_id,
            generation: gen,
            path: sub.clone(),
            path_still_exists: false,
            result: Err(ScanError::AccessDenied),
        });
        ctrl.process_pending_commands();

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let m = win.model.borrow();
            assert_eq!(
                m.tab_bar.tabs[0].location,
                Location::Path(parent.clone()),
                "AccessDenied on a deleted directory must fall back to nearest existing ancestor"
            );
            assert_ne!(
                m.tab_extras[0].watch_token, old_token,
                "watcher must be replaced/dropped on fallback"
            );
        }

        // Now verify falling back all the way to ThisPc leaves watcher == None.
        let missing_root_sub = PathBuf::from(r"Q:\rust_explorer_missing_drive_xyz\sub");
        if !Path::new(r"Q:\").exists() {
            let next_gen = {
                let win = &ctrl.windows[&hwnd_key(hwnd)];
                let mut m = win.model.borrow_mut();
                m.tab_bar.tabs[0].location = Location::Path(missing_root_sub.clone());
                m.tab_bar.tabs[0].generation
            };
            ctrl.shared.borrow().mailbox.lock().unwrap().scans.push_back(ScanCompletion {
                tab_id,
                generation: next_gen,
                path: missing_root_sub,
                path_still_exists: false,
                result: Err(ScanError::NotFound),
            });
            ctrl.process_pending_commands();
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let m = win.model.borrow();
            assert_eq!(m.tab_bar.tabs[0].location, Location::ThisPc);
            assert!(
                m.tab_bar.tabs[0].watcher.is_none(),
                "falling back to ThisPc must leave tab.watcher as None"
            );
        }

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_recycle_bin_trigger_delete_queues_command() {
        let _ole = OleGuard::init().expect("OLE init");
        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::RecycleBin, false, None)
            .expect("open window");

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let mut m = win.model.borrow_mut();
            m.tab_extras[0].recycle_items.push(RecycleItem {
                name: "deleted.txt".to_string(),
                original_location: r"C:\Temp\deleted.txt".to_string(),
                date_deleted_ft: 100,
                size: 12,
                is_dir: false,
                pidl_bytes: vec![2, 0, 0, 0],
            });
            m.tab_bar.tabs[0].snapshot.push_entry(
                "deleted.txt",
                r"C:\Temp\deleted.txt",
                12,
                100,
                0,
                0,
                -1,
                EntryFlags::NONE,
            );
            m.rebuild_tab_view_indices(0);
            m.tab_bar.tabs[0].selection.insert(0);
            m.sync_ui_from_active_tab();
            assert!(m.command_bar.is_enabled(CommandId::Delete));

            m.shared.borrow().pending_cmds.borrow_mut().clear();
            m.trigger_delete(false);
        }

        let shared = ctrl.shared.borrow();
        let cmds = shared.pending_cmds.borrow();
        assert_eq!(
            cmds.len(),
            1,
            "trigger_delete in Recycle Bin with selection must queue a DeleteRecycle command"
        );
        assert!(matches!(
            cmds.front(),
            Some(ControllerCmd::ExecuteFileOp(FileOpCmd::DeleteRecycle { items, .. })) if items.len() == 1
        ));
        drop(cmds);
        drop(shared);

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_pending_rename_after_scan_isolated_per_tab() {
        let _ole = OleGuard::init().expect("OLE init");
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(tmp.path().join("New folder")).unwrap();
        let snap = scan_directory(tmp.path(), None).expect("scan");

        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::Path(tmp.path().to_path_buf()), false, None)
            .expect("open window");

        let (tab0_id, tab0_gen, tab1_id, tab1_gen) = {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let mut m = win.model.borrow_mut();
            let next_gen0 = m.tab_bar.tabs[0].next_generation();
            m.tab_extras[0].pending_rename_after_scan = Some("New folder".to_string());
            let t0 = (m.tab_extras[0].tab_id, next_gen0);
            m.add_and_activate_tab(Location::Home);
            let t1 = (m.tab_extras[1].tab_id, m.tab_bar.tabs[1].generation);
            assert!(m.tab_extras[1].pending_rename_after_scan.is_none());
            (t0.0, t0.1, t1.0, t1.1)
        };

        // Scan completing on tab 1 must NOT consume tab 0's pending_rename_after_scan.
        ctrl.shared.borrow().mailbox.lock().unwrap().scans.push_back(ScanCompletion {
            tab_id: tab1_id,
            generation: tab1_gen,
            path: tmp.path().to_path_buf(),
            path_still_exists: true,
            result: Ok(snap.clone()),
        });
        ctrl.process_pending_commands();

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let m = win.model.borrow();
            assert_eq!(
                m.tab_extras[0].pending_rename_after_scan.as_deref(),
                Some("New folder")
            );
            assert!(!m.inline_edit.is_open());
        }

        // Now complete tab 0's scan while tab 1 is active -> selects item on tab 0 without
        // stealing inline edit onto inactive tab 1.
        ctrl.shared.borrow().mailbox.lock().unwrap().scans.push_back(ScanCompletion {
            tab_id: tab0_id,
            generation: tab0_gen,
            path: tmp.path().to_path_buf(),
            path_still_exists: true,
            result: Ok(snap),
        });
        ctrl.process_pending_commands();

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let m = win.model.borrow();
            assert!(m.tab_extras[0].pending_rename_after_scan.is_none());
            assert_eq!(m.tab_bar.tabs[0].selection, HashSet::from([0]));
            assert!(!m.inline_edit.is_open());
        }

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_tab_route_updates_on_tear_off_and_merge() {
        let _ole = OleGuard::init().expect("OLE init");
        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd1 = ctrl
            .open_window(Location::Home, false, None)
            .expect("open window 1");

        let tab1_id = {
            let win1 = &ctrl.windows[&hwnd_key(hwnd1)];
            let mut m = win1.model.borrow_mut();
            m.add_and_activate_tab(Location::ThisPc);
            m.tab_extras[1].tab_id
        };

        let route_raw = |ctrl: &AppController, id: u64| -> Option<(isize, bool)> {
            ctrl.shared
                .borrow()
                .tab_routes
                .lock()
                .unwrap()
                .get(&id)
                .map(|(raw, alive)| (*raw, alive.load(Ordering::Acquire)))
        };

        assert_eq!(route_raw(&ctrl, tab1_id), Some((hwnd1.0 as isize, true)));

        let hwnd2 = ctrl
            .tear_off_tab(hwnd1, 1, POINT { x: 400, y: 200 })
            .expect("tear off");
        assert_eq!(route_raw(&ctrl, tab1_id), Some((hwnd2.0 as isize, true)));

        assert!(ctrl.merge_tab(hwnd2, 0, hwnd1));
        assert_eq!(
            route_raw(&ctrl, tab1_id),
            Some((hwnd1.0 as isize, true)),
            "merged tab route must point to surviving target window even after source HWND destruction"
        );

        ctrl.remove_and_destroy_window(hwnd1);
        ctrl.process_pending_commands();
    }

    #[test]
    fn test_shortcuts_ctrl_n_and_alt_enter() {
        let _ole = OleGuard::init().expect("OLE init");
        let tmp = tempfile::tempdir().expect("tempdir");
        std::fs::write(tmp.path().join("doc.txt"), b"hello").unwrap();

        let mut ctrl = AppController::new(false).expect("AppController::new");
        let hwnd = ctrl
            .open_window(Location::Path(tmp.path().to_path_buf()), false, None)
            .expect("open window");

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let mut m = win.model.borrow_mut();
            let snap = scan_directory(tmp.path(), None).expect("scan");
            m.tab_bar.tabs[0].snapshot = snap;
            m.rebuild_tab_view_indices(0);
            m.tab_bar.tabs[0].selection.insert(0);
            m.shared.borrow().pending_cmds.borrow_mut().clear();

            assert!(m.handle_key_shortcut(b'N' as u16, true, false, false));
            assert!(m.handle_key_shortcut(VK_RETURN.0, false, false, true));
        }

        let shared = ctrl.shared.borrow();
        let cmds = shared.pending_cmds.borrow();
        assert_eq!(cmds.len(), 2);
        assert!(matches!(
            cmds.front(),
            Some(ControllerCmd::NewWindow(Location::Path(p))) if p == tmp.path()
        ));
        assert!(matches!(
            cmds.get(1),
            Some(ControllerCmd::ExecuteFileOp(FileOpCmd::OpenPath { path, verb: Some(v), .. }))
                if path == &tmp.path().join("doc.txt") && v == "properties"
        ));
        drop(cmds);
        drop(shared);

        ctrl.remove_and_destroy_window(hwnd);
    }

    #[test]
    fn test_unc_startup_arg_does_not_probe_network() {
        let unc = std::ffi::OsStr::new(r"\\192.0.2.1\nonexistent_share\file.txt");
        assert_eq!(
            parse_startup_path_arg(Some(unc)),
            Some(PathBuf::from(r"\\192.0.2.1\nonexistent_share\file.txt"))
        );
    }

    #[test]
    fn test_parse_network_and_lan_address_inputs() {
        assert_eq!(parse_address_input("  network "), Some(Location::Network));
        assert_eq!(
            parse_address_input("lan://192.168.1.42:45778/abc123/sub/folder"),
            Some(Location::LanShare {
                addr: "192.168.1.42:45778".to_string(),
                host_name: "192.168.1.42:45778".to_string(),
                share_id: "abc123".to_string(),
                share_name: "abc123".to_string(),
                rel_path: "sub/folder".to_string(),
            })
        );
    }

    #[test]
    fn test_share_command_bar_gating_for_lan_share_readonly_vs_writable() {
        let _ole = OleGuard::init().expect("OLE init");
        let mut ctrl = AppController::new(false).expect("AppController::new");
        let loc = Location::LanShare {
            addr: "127.0.0.1:45778".to_string(),
            host_name: "PEER".to_string(),
            share_id: "s1".to_string(),
            share_name: "Docs".to_string(),
            rel_path: String::new(),
        };
        let hwnd = ctrl.open_window(loc, false, None).expect("open window");

        {
            let win = &ctrl.windows[&hwnd_key(hwnd)];
            let mut m = win.model.borrow_mut();
            m.tab_bar.tabs[0].snapshot.push_entry(
                "file.txt",
                "",
                10,
                0,
                0,
                0x20,
                -1,
                EntryFlags::NONE,
            );
            m.rebuild_tab_view_indices(0);
            m.tab_bar.tabs[0].selection.insert(0);
            m.tab_extras[0].lan_writable = false;
            m.sync_ui_from_active_tab();
            assert!(m.command_bar.is_enabled(CommandId::Share));
            assert!(m.command_bar.is_enabled(CommandId::Copy));
            assert!(!m.command_bar.is_enabled(CommandId::New));
            assert!(!m.command_bar.is_enabled(CommandId::Rename));
            assert!(!m.command_bar.is_enabled(CommandId::Delete));

            m.tab_extras[0].lan_writable = true;
            m.sync_ui_from_active_tab();
            assert!(m.command_bar.is_enabled(CommandId::New));
            assert!(m.command_bar.is_enabled(CommandId::Rename));
            assert!(m.command_bar.is_enabled(CommandId::Delete));
        }

        ctrl.remove_and_destroy_window(hwnd);
    }
}
