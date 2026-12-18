use std::cell::RefCell;
use std::ffi::OsStr;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint, HBRUSH, MONITORINFO,
    MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_UP,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, IsWindow, LoadCursorW,
    PostMessageW, RegisterClassExW, SetWindowLongPtrW, ShowWindow, CS_HREDRAW, CS_VREDRAW,
    GWLP_USERDATA, IDC_ARROW, SW_SHOW, WA_INACTIVE, WM_ACTIVATE, WM_CLOSE, WM_CREATE,
    WM_ERASEBKGND, WM_KEYDOWN, WM_LBUTTONUP, WM_MOUSEMOVE, WM_NCCREATE, WM_NCDESTROY, WM_PAINT,
    WNDCLASSEXW, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows_core::BOOL;

use crate::core::config::SharedFolderConfig;
use crate::core::snapshot::{Location, SortColumn, SortOrder, ViewMode};
use crate::shell::to_wide_null;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::{argb_to_color_f, ThemeTokens};

const POPUP_CLASS_NAME: PCWSTR = w!("RustExplorerFluentPopupMenu");
const MENU_PAD_X_DIP: f32 = 4.0;
const MENU_PAD_Y_DIP: f32 = 6.0;
const MENU_ITEM_HEIGHT_DIP: f32 = 32.0;
const MENU_SEP_HEIGHT_DIP: f32 = 9.0;
const MENU_MIN_WIDTH_DIP: f32 = 196.0;
const MENU_MAX_WIDTH_DIP: f32 = 320.0;

/// Semantic action dispatched by a [`FluentPopupMenu`] item selection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PopupMenuAction {
    NewFolder,
    NewTextDocument,
    SortColumn(SortColumn),
    SortOrder(SortOrder),
    ViewMode(ViewMode),
    ToggleShowHidden,
    ToggleShowExtensions,
    ToggleDetailsPane,
    CheckForUpdates,
    ToggleCheckUpdatesOnStartup,
    NavigateHistory(Location),
    NavigateSibling(Location),
    SelectAll,
    Refresh,
    ShareFolder { writable: bool, with_pin: bool },
    ToggleShareWritable,
    RotateSharePin,
    ClearSharePin,
    CopyShareAddress,
    StopSharingFolder,
    ConnectLanPeer,
    OpenWindowsNetwork,
    DownloadRemoteSelected,
    EnterSharePin,
    Custom(u32),
}

/// Single entry inside a [`FluentPopupMenu`].
#[derive(Debug, Clone)]
pub struct PopupMenuItem {
    pub id: usize,
    pub label: String,
    pub glyph: Option<&'static str>,
    pub shortcut: Option<String>,
    pub checked: bool,
    pub enabled: bool,
    pub separator_before: bool,
    pub action: PopupMenuAction,
}

#[derive(Debug, Clone)]
pub(crate) struct PopupLayout {
    pub width_dip: f32,
    pub height_dip: f32,
    pub item_rects: Vec<Rect>,
    pub separator_ys: Vec<f32>,
}

pub(crate) fn compute_menu_layout(items: &[PopupMenuItem]) -> PopupLayout {
    let max_label_chars = items
        .iter()
        .map(|it| {
            let sc = it.shortcut.as_ref().map_or(0, |s| s.chars().count() + 4);
            it.label.chars().count() + sc
        })
        .max()
        .unwrap_or(10);
    let width_dip = (68.0 + max_label_chars as f32 * 7.2).clamp(MENU_MIN_WIDTH_DIP, MENU_MAX_WIDTH_DIP);

    let mut y = MENU_PAD_Y_DIP;
    let mut item_rects = Vec::with_capacity(items.len());
    let mut separator_ys = Vec::new();

    for (idx, item) in items.iter().enumerate() {
        if item.separator_before && idx > 0 {
            separator_ys.push(y + MENU_SEP_HEIGHT_DIP * 0.5);
            y += MENU_SEP_HEIGHT_DIP;
        }
        let rect = Rect::new(
            MENU_PAD_X_DIP,
            y,
            (width_dip - MENU_PAD_X_DIP * 2.0).max(0.0),
            MENU_ITEM_HEIGHT_DIP,
        );
        item_rects.push(rect);
        y += MENU_ITEM_HEIGHT_DIP;
    }

    let height_dip = (y + MENU_PAD_Y_DIP).max(MENU_ITEM_HEIGHT_DIP + MENU_PAD_Y_DIP * 2.0);
    PopupLayout {
        width_dip,
        height_dip,
        item_rects,
        separator_ys,
    }
}

pub(crate) fn clamp_popup_origin_px(
    anchor_x: i32,
    anchor_y: i32,
    width_px: i32,
    height_px: i32,
    work_area: RECT,
) -> (i32, i32) {
    let max_x = (work_area.right - width_px).max(work_area.left);
    let max_y = (work_area.bottom - height_px).max(work_area.top);
    let x = anchor_x.clamp(work_area.left, max_x);
    let y = if anchor_y + height_px > work_area.bottom && anchor_y - height_px >= work_area.top {
        anchor_y - height_px
    } else {
        anchor_y.clamp(work_area.top, max_y)
    };
    (x, y)
}

struct PopupInner {
    hwnd: HWND,
    graphics: Rc<SharedGraphics>,
    rt: WindowRenderTarget,
    theme: ThemeTokens,
    dpi: u32,
    items: Vec<PopupMenuItem>,
    layout: PopupLayout,
    hovered_idx: Option<usize>,
    tracking_leave: bool,
    on_select: Option<Box<dyn FnOnce(PopupMenuAction)>>,
    closed: bool,
}

/// Windows 11 Fluent rounded Direct2D popup menu (`WS_POPUP | WS_EX_TOOLWINDOW` + `DWMWCP_ROUND`)
/// used for `+ New`, `Sort`, `View`, `...`, `History`, and breadcrumb sibling-folder dropdowns.
pub struct FluentPopupMenu {
    hwnd: HWND,
    inner: Rc<RefCell<PopupInner>>,
}

impl FluentPopupMenu {
    /// Builds items for the `+ New` command-bar dropdown.
    pub fn build_new_menu() -> Vec<PopupMenuItem> {
        vec![
            PopupMenuItem {
                id: 1,
                label: "Folder".to_string(),
                glyph: Some("\u{E8B7}"),
                shortcut: Some("Ctrl+Shift+N".to_string()),
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::NewFolder,
            },
            PopupMenuItem {
                id: 2,
                label: "Text Document".to_string(),
                glyph: Some("\u{E8A5}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::NewTextDocument,
            },
        ]
    }

    /// Builds items for the `Sort` command-bar dropdown.
    pub fn build_sort_menu(
        current_col: SortColumn,
        current_order: SortOrder,
        is_recycle_bin: bool,
    ) -> Vec<PopupMenuItem> {
        let mut items = vec![
            PopupMenuItem {
                id: 10,
                label: "Name".to_string(),
                glyph: None,
                shortcut: None,
                checked: current_col == SortColumn::Name,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SortColumn(SortColumn::Name),
            },
            PopupMenuItem {
                id: 11,
                label: "Date modified".to_string(),
                glyph: None,
                shortcut: None,
                checked: current_col == SortColumn::DateModified,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SortColumn(SortColumn::DateModified),
            },
            PopupMenuItem {
                id: 12,
                label: "Type".to_string(),
                glyph: None,
                shortcut: None,
                checked: current_col == SortColumn::ItemType,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SortColumn(SortColumn::ItemType),
            },
            PopupMenuItem {
                id: 13,
                label: "Size".to_string(),
                glyph: None,
                shortcut: None,
                checked: current_col == SortColumn::Size,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SortColumn(SortColumn::Size),
            },
        ];

        if is_recycle_bin {
            items.push(PopupMenuItem {
                id: 14,
                label: "Original location".to_string(),
                glyph: None,
                shortcut: None,
                checked: current_col == SortColumn::OriginalLocation,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SortColumn(SortColumn::OriginalLocation),
            });
            items.push(PopupMenuItem {
                id: 15,
                label: "Date deleted".to_string(),
                glyph: None,
                shortcut: None,
                checked: current_col == SortColumn::DateDeleted,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SortColumn(SortColumn::DateDeleted),
            });
        }

        items.push(PopupMenuItem {
            id: 16,
            label: "Ascending".to_string(),
            glyph: None,
            shortcut: None,
            checked: current_order == SortOrder::Ascending,
            enabled: true,
            separator_before: true,
            action: PopupMenuAction::SortOrder(SortOrder::Ascending),
        });
        items.push(PopupMenuItem {
            id: 17,
            label: "Descending".to_string(),
            glyph: None,
            shortcut: None,
            checked: current_order == SortOrder::Descending,
            enabled: true,
            separator_before: false,
            action: PopupMenuAction::SortOrder(SortOrder::Descending),
        });
        items
    }

    /// Builds items for the `View` command-bar dropdown.
    pub fn build_view_menu(current: ViewMode, details_open: bool) -> Vec<PopupMenuItem> {
        vec![
            PopupMenuItem {
                id: 20,
                label: "Extra large icons".to_string(),
                glyph: Some("\u{E8FD}"),
                shortcut: None,
                checked: current == ViewMode::ExtraLargeIcons,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::ExtraLargeIcons),
            },
            PopupMenuItem {
                id: 21,
                label: "Large icons".to_string(),
                glyph: Some("\u{E8FD}"),
                shortcut: None,
                checked: current == ViewMode::LargeIcons,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::LargeIcons),
            },
            PopupMenuItem {
                id: 22,
                label: "Medium icons".to_string(),
                glyph: Some("\u{E8FD}"),
                shortcut: None,
                checked: current == ViewMode::MediumIcons,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::MediumIcons),
            },
            PopupMenuItem {
                id: 23,
                label: "Small icons".to_string(),
                glyph: Some("\u{E8FD}"),
                shortcut: None,
                checked: current == ViewMode::SmallIcons,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::SmallIcons),
            },
            PopupMenuItem {
                id: 24,
                label: "List".to_string(),
                glyph: Some("\u{EA37}"),
                shortcut: None,
                checked: current == ViewMode::List,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::List),
            },
            PopupMenuItem {
                id: 25,
                label: "Details".to_string(),
                glyph: Some("\u{E8FD}"),
                shortcut: None,
                checked: current == ViewMode::Details,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::Details),
            },
            PopupMenuItem {
                id: 26,
                label: "Tiles".to_string(),
                glyph: Some("\u{ECA5}"),
                shortcut: None,
                checked: current == ViewMode::Tiles,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ViewMode(ViewMode::Tiles),
            },
            PopupMenuItem {
                id: 27,
                label: "Details pane".to_string(),
                glyph: Some("\u{E8A0}"),
                shortcut: Some("Alt+Shift+P".to_string()),
                checked: details_open,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::ToggleDetailsPane,
            },
        ]
    }

    /// Builds items for the `...` (`More`) command-bar dropdown.
    pub fn build_more_menu(
        show_hidden: bool,
        show_extensions: bool,
        check_updates_on_startup: bool,
    ) -> Vec<PopupMenuItem> {
        vec![
            PopupMenuItem {
                id: 30,
                label: "Select all".to_string(),
                glyph: Some("\u{E8B3}"),
                shortcut: Some("Ctrl+A".to_string()),
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::SelectAll,
            },
            PopupMenuItem {
                id: 31,
                label: "Refresh".to_string(),
                glyph: Some("\u{E72C}"),
                shortcut: Some("F5".to_string()),
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::Refresh,
            },
            PopupMenuItem {
                id: 32,
                label: "Hidden items".to_string(),
                glyph: None,
                shortcut: None,
                checked: show_hidden,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::ToggleShowHidden,
            },
            PopupMenuItem {
                id: 33,
                label: "File name extensions".to_string(),
                glyph: None,
                shortcut: None,
                checked: show_extensions,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ToggleShowExtensions,
            },
            PopupMenuItem {
                id: 34,
                label: "Check for updates...".to_string(),
                glyph: Some("\u{E777}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::CheckForUpdates,
            },
            PopupMenuItem {
                id: 35,
                label: "Auto-check for updates".to_string(),
                glyph: None,
                shortcut: None,
                checked: check_updates_on_startup,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ToggleCheckUpdatesOnStartup,
            },
        ]
    }

    /// Builds items for Back/Forward/Overflow history dropdowns.
    pub fn build_history_menu(entries: &[(String, Location)]) -> Vec<PopupMenuItem> {
        entries
            .iter()
            .enumerate()
            .map(|(i, (label, loc))| PopupMenuItem {
                id: 100 + i,
                label: label.clone(),
                glyph: Some("\u{E81C}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::NavigateHistory(loc.clone()),
            })
            .collect()
    }

    /// Builds items for breadcrumb sibling-folder chevron dropdowns.
    pub fn build_sibling_menu(siblings: &[(String, Location, bool)]) -> Vec<PopupMenuItem> {
        siblings
            .iter()
            .enumerate()
            .map(|(i, (label, loc, is_current))| PopupMenuItem {
                id: 200 + i,
                label: label.clone(),
                glyph: Some("\u{E8B7}"),
                shortcut: None,
                checked: *is_current,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::NavigateSibling(loc.clone()),
            })
            .collect()
    }

    /// Builds items for the `Share` dropdown when browsing a local filesystem folder.
    pub fn build_share_menu_local(
        existing: Option<&SharedFolderConfig>,
        _local_addr: &str,
    ) -> Vec<PopupMenuItem> {
        if let Some(cfg) = existing {
            let pin_label = cfg
                .pin
                .as_deref()
                .filter(|p| !p.is_empty())
                .map(|p| format!("PIN: {p} (Rotate PIN)"))
                .unwrap_or_else(|| "Set 6-digit PIN".to_string());
            let has_pin = cfg.pin.as_deref().is_some_and(|p| !p.is_empty());
            let mut items = vec![
                PopupMenuItem {
                    id: 300,
                    label: "Copy share address".to_string(),
                    glyph: Some("\u{E8C8}"),
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::CopyShareAddress,
                },
                PopupMenuItem {
                    id: 301,
                    label: "Allow editing (Read-Write)".to_string(),
                    glyph: None,
                    shortcut: None,
                    checked: cfg.writable,
                    enabled: true,
                    separator_before: true,
                    action: PopupMenuAction::ToggleShareWritable,
                },
                PopupMenuItem {
                    id: 302,
                    label: pin_label,
                    glyph: Some("\u{E72E}"),
                    shortcut: None,
                    checked: has_pin,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::RotateSharePin,
                },
            ];
            if has_pin {
                items.push(PopupMenuItem {
                    id: 303,
                    label: "Remove PIN".to_string(),
                    glyph: None,
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::ClearSharePin,
                });
            }
            items.push(PopupMenuItem {
                id: 304,
                label: "Stop sharing folder".to_string(),
                glyph: Some("\u{E711}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::StopSharingFolder,
            });
            items.push(PopupMenuItem {
                id: 305,
                label: "Connect to PC by IP...".to_string(),
                glyph: Some("\u{E968}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::ConnectLanPeer,
            });
            items
        } else {
            vec![
                PopupMenuItem {
                    id: 310,
                    label: "Share folder (Read-only)".to_string(),
                    glyph: Some("\u{E72D}"),
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::ShareFolder {
                        writable: false,
                        with_pin: false,
                    },
                },
                PopupMenuItem {
                    id: 311,
                    label: "Share folder (Read-Write)".to_string(),
                    glyph: Some("\u{E70F}"),
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::ShareFolder {
                        writable: true,
                        with_pin: false,
                    },
                },
                PopupMenuItem {
                    id: 312,
                    label: "Share with 6-digit PIN".to_string(),
                    glyph: Some("\u{E72E}"),
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::ShareFolder {
                        writable: true,
                        with_pin: true,
                    },
                },
                PopupMenuItem {
                    id: 313,
                    label: "Connect to PC by IP...".to_string(),
                    glyph: Some("\u{E968}"),
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: true,
                    action: PopupMenuAction::ConnectLanPeer,
                },
                PopupMenuItem {
                    id: 314,
                    label: "Open Network view".to_string(),
                    glyph: Some("\u{E839}"),
                    shortcut: None,
                    checked: false,
                    enabled: true,
                    separator_before: false,
                    action: PopupMenuAction::NavigateSibling(Location::Network),
                },
            ]
        }
    }

    /// Builds items for the `Share` dropdown in `Location::Network`, `Home`, or `ThisPc`.
    pub fn build_share_menu_network() -> Vec<PopupMenuItem> {
        vec![
            PopupMenuItem {
                id: 320,
                label: "Connect to PC by IP...".to_string(),
                glyph: Some("\u{E968}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::ConnectLanPeer,
            },
            PopupMenuItem {
                id: 321,
                label: "Open Network view".to_string(),
                glyph: Some("\u{E839}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::NavigateSibling(Location::Network),
            },
            PopupMenuItem {
                id: 322,
                label: "Open Windows Network".to_string(),
                glyph: Some("\u{E8A7}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::OpenWindowsNetwork,
            },
        ]
    }

    /// Builds items for the `Share` dropdown when browsing a remote `Location::LanShare`.
    pub fn build_share_menu_remote(writable: bool, has_sel: bool) -> Vec<PopupMenuItem> {
        vec![
            PopupMenuItem {
                id: 330,
                label: "Download to Downloads".to_string(),
                glyph: Some("\u{E896}"),
                shortcut: None,
                checked: false,
                enabled: has_sel,
                separator_before: false,
                action: PopupMenuAction::DownloadRemoteSelected,
            },
            PopupMenuItem {
                id: 331,
                label: "Copy share address".to_string(),
                glyph: Some("\u{E8C8}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: false,
                action: PopupMenuAction::CopyShareAddress,
            },
            PopupMenuItem {
                id: 332,
                label: "Enter / change PIN...".to_string(),
                glyph: Some("\u{E72E}"),
                shortcut: None,
                checked: false,
                enabled: true,
                separator_before: true,
                action: PopupMenuAction::EnterSharePin,
            },
            PopupMenuItem {
                id: 333,
                label: if writable {
                    "Mode: Read-Write".to_string()
                } else {
                    "Mode: Read-only".to_string()
                },
                glyph: None,
                shortcut: None,
                checked: writable,
                enabled: false,
                separator_before: true,
                action: PopupMenuAction::Refresh,
            },
        ]
    }

    /// Creates and displays a rounded Fluent Direct2D popup menu anchored at `(anchor_screen_x, anchor_screen_y)`.
    #[allow(clippy::too_many_arguments)]
    pub fn show(
        parent: HWND,
        graphics: Rc<SharedGraphics>,
        theme: ThemeTokens,
        dpi: u32,
        anchor_screen_x: i32,
        anchor_screen_y: i32,
        items: Vec<PopupMenuItem>,
        on_select: Box<dyn FnOnce(PopupMenuAction)>,
    ) -> Result<Self, String> {
        if items.is_empty() {
            return Err("Cannot display an empty FluentPopupMenu.".to_string());
        }

        let hinstance = register_popup_class()?;
        let layout = compute_menu_layout(&items);
        let dpi_safe = dpi.max(96);
        let scale = dpi_safe as f32 / 96.0;
        let width_px = (layout.width_dip * scale).round().max(1.0) as i32;
        let height_px = (layout.height_dip * scale).round().max(1.0) as i32;

        let anchor_pt = POINT {
            x: anchor_screen_x,
            y: anchor_screen_y,
        };
        let hmon = unsafe { MonitorFromPoint(anchor_pt, MONITOR_DEFAULTTONEAREST) };
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let (x_px, y_px) = if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
            clamp_popup_origin_px(anchor_screen_x, anchor_screen_y, width_px, height_px, mi.rcWork)
        } else {
            (anchor_screen_x, anchor_screen_y)
        };

        let inner = Rc::new(RefCell::new(PopupInner {
            hwnd: HWND::default(),
            graphics: Rc::clone(&graphics),
            rt: WindowRenderTarget::new(
                HWND::default(),
                graphics.d2d_factory.clone(),
                width_px as u32,
                height_px as u32,
                dpi_safe,
            ),
            theme,
            dpi: dpi_safe,
            items,
            layout,
            hovered_idx: None,
            tracking_leave: false,
            on_select: Some(on_select),
            closed: false,
        }));

        let raw_ptr = Rc::into_raw(Rc::clone(&inner));
        let title = to_wide_null(OsStr::new(""));
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                POPUP_CLASS_NAME,
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                x_px,
                y_px,
                width_px,
                height_px,
                Some(parent),
                None,
                Some(hinstance),
                Some(raw_ptr.cast()),
            )
        };

        let hwnd = match hwnd {
            Ok(h) => h,
            Err(e) => {
                unsafe { drop(Rc::from_raw(raw_ptr)) };
                return Err(format!("CreateWindowExW(FluentPopupMenu) failed: {e}"));
            }
        };

        {
            let mut state = inner.borrow_mut();
            state.hwnd = hwnd;
            state.rt = WindowRenderTarget::new(
                hwnd,
                graphics.d2d_factory.clone(),
                width_px as u32,
                height_px as u32,
                dpi_safe,
            );
        }

        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
        }

        Ok(Self { hwnd, inner })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_open(&self) -> bool {
        !self.inner.borrow().closed && unsafe { IsWindow(Some(self.hwnd)).as_bool() }
    }

    pub fn close(&self) {
        if let Ok(mut state) = self.inner.try_borrow_mut() {
            state.closed = true;
            state.on_select = None;
        }
        if unsafe { IsWindow(Some(self.hwnd)).as_bool() } {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

impl Drop for FluentPopupMenu {
    fn drop(&mut self) {
        self.close();
    }
}

fn register_popup_class() -> Result<HINSTANCE, String> {
    static REGISTERED: OnceLock<Result<usize, String>> = OnceLock::new();
    let res = REGISTERED.get_or_init(|| {
        let hmodule = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
        let hinstance = HINSTANCE(hmodule.0);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|e| format!("LoadCursorW failed: {e}"))?;

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(popup_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: POPUP_CLASS_NAME,
            hIconSm: Default::default(),
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(FluentPopupMenu) failed".to_string());
        }
        Ok(hinstance.0 as usize)
    });

    match res {
        Ok(raw) => Ok(HINSTANCE(*raw as *mut std::ffi::c_void)),
        Err(e) => Err(e.clone()),
    }
}

fn apply_popup_dwm_attrs(hwnd: HWND, is_dark: bool) {
    unsafe {
        let corners: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corners as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let dark_val = BOOL::from(is_dark);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark_val as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }
}

fn render_popup(state: &mut PopupInner) {
    if state.rt.begin_draw().is_err() {
        return;
    }

    let full_rect = Rect::new(0.0, 0.0, state.layout.width_dip, state.layout.height_dip);
    let bg = if state.theme.is_dark {
        argb_to_color_f(0xFF2C_2C2C)
    } else {
        argb_to_color_f(0xFFF9_F9F9)
    };
    state.rt.fill_rect(full_rect, bg);
    state
        .rt
        .draw_rounded_rect(full_rect.inset(0.5, 0.5), 7.0, 7.0, state.theme.border_hairline, 1.0);

    for &sep_y in &state.layout.separator_ys {
        state.rt.draw_line(
            8.0,
            sep_y,
            state.layout.width_dip - 8.0,
            sep_y,
            state.theme.border_hairline,
            1.0,
        );
    }

    for (idx, item) in state.items.iter().enumerate() {
        let Some(&rect) = state.layout.item_rects.get(idx) else {
            continue;
        };
        if item.enabled && state.hovered_idx == Some(idx) {
            state
                .rt
                .fill_rounded_rect(rect, 4.0, 4.0, state.theme.control_hover);
        }
        let fg = if item.enabled {
            state.theme.text_primary
        } else {
            state.theme.text_disabled
        };

        let left_slot = Rect::new(rect.x + 8.0, rect.y, 18.0, rect.height);
        if item.checked {
            state
                .rt
                .draw_text("\u{E73E}", &state.graphics.icon_glyph_small, left_slot, fg);
        } else if let Some(glyph) = item.glyph {
            state
                .rt
                .draw_text(glyph, &state.graphics.icon_glyph_small, left_slot, fg);
        }

        let shortcut_w = if item.shortcut.is_some() { 82.0 } else { 0.0 };
        let text_left = left_slot.right() + 8.0;
        let text_right = (rect.right() - 10.0 - shortcut_w).max(text_left);
        let label_rect = Rect::new(text_left, rect.y, text_right - text_left, rect.height);
        state
            .rt
            .draw_text(&item.label, &state.graphics.text_small, label_rect, fg);

        if let Some(ref sc) = item.shortcut {
            let sc_rect = Rect::new(rect.right() - shortcut_w - 8.0, rect.y, shortcut_w, rect.height);
            state.rt.draw_text(
                sc,
                &state.graphics.text_small,
                sc_rect,
                state.theme.text_secondary,
            );
        }
    }

    let _ = state.rt.end_draw();
}

unsafe extern "system" fn popup_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let res = unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
        if res.0 != 0 {
            let cs = unsafe {
                &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW)
            };
            if !cs.lpCreateParams.is_null() {
                unsafe {
                    SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
                }
            }
        }
        return res;
    }

    let user_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<PopupInner>;
    if user_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let inner_ref = unsafe { &*user_ptr };

    let result = match msg {
        WM_CREATE => {
            if let Ok(state) = inner_ref.try_borrow() {
                apply_popup_dwm_attrs(hwnd, state.theme.is_dark);
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _ = unsafe { BeginPaint(hwnd, &mut ps) };
            if let Ok(mut state) = inner_ref.try_borrow_mut() {
                render_popup(&mut state);
            }
            let _ = unsafe { EndPaint(hwnd, &ps) };
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Ok(mut state) = inner_ref.try_borrow_mut() {
                if !state.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                        state.tracking_leave = true;
                    }
                }
                let x = (lparam.0 & 0xFFFF) as i16 as f32 * 96.0 / state.dpi.max(96) as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 * 96.0 / state.dpi.max(96) as f32;
                let next_hover = state
                    .layout
                    .item_rects
                    .iter()
                    .position(|r| r.contains(x, y))
                    .filter(|&i| state.items[i].enabled);
                if state.hovered_idx != next_hover {
                    state.hovered_idx = next_hover;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSELEAVE => {
            if let Ok(mut state) = inner_ref.try_borrow_mut() {
                state.tracking_leave = false;
                if state.hovered_idx.take().is_some() {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let selected = if let Ok(mut state) = inner_ref.try_borrow_mut() {
                let x = (lparam.0 & 0xFFFF) as i16 as f32 * 96.0 / state.dpi.max(96) as f32;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 * 96.0 / state.dpi.max(96) as f32;
                let hit = state.layout.item_rects.iter().position(|r| r.contains(x, y));
                if let Some(idx) = hit {
                    if state.items[idx].enabled {
                        state.closed = true;
                        let action = state.items[idx].action.clone();
                        let cb = state.on_select.take();
                        Some((cb, action))
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };
            if let Some((Some(cb), action)) = selected {
                cb(action);
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u16;
            if vk == VK_ESCAPE.0 {
                if let Ok(mut state) = inner_ref.try_borrow_mut() {
                    state.closed = true;
                    state.on_select = None;
                }
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            } else if vk == VK_DOWN.0 || vk == VK_UP.0 {
                if let Ok(mut state) = inner_ref.try_borrow_mut() {
                    let len = state.items.len();
                    if len > 0 {
                        let step = if vk == VK_DOWN.0 { 1 } else { len - 1 };
                        let mut cur = state.hovered_idx.unwrap_or(if vk == VK_DOWN.0 { len - 1 } else { 0 });
                        for _ in 0..len {
                            cur = (cur + step) % len;
                            if state.items[cur].enabled {
                                state.hovered_idx = Some(cur);
                                unsafe {
                                    let _ = InvalidateRect(Some(hwnd), None, false);
                                }
                                break;
                            }
                        }
                    }
                }
            } else if vk == VK_RETURN.0 {
                let selected = if let Ok(mut state) = inner_ref.try_borrow_mut() {
                    if let Some(idx) = state.hovered_idx {
                        if state.items[idx].enabled {
                            state.closed = true;
                            let action = state.items[idx].action.clone();
                            let cb = state.on_select.take();
                            Some((cb, action))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some((Some(cb), action)) = selected {
                    cb(action);
                    unsafe {
                        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    }
                }
            }
            LRESULT(0)
        }
        WM_ACTIVATE => {
            if (wparam.0 & 0xFFFF) as u32 == WA_INACTIVE {
                if let Ok(mut state) = inner_ref.try_borrow_mut() {
                    state.closed = true;
                    state.on_select = None;
                }
                unsafe {
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    };

    if msg == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            drop(Rc::from_raw(user_ptr));
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::StaComGuard;
    use crate::ui::window::{ExplorerWindowHost, NoopWindowHandler, WindowConfig};

    #[test]
    fn test_popup_menu_builders_layout_and_clamp() {
        let new_items = FluentPopupMenu::build_new_menu();
        assert_eq!(new_items.len(), 2);
        assert_eq!(new_items[0].action, PopupMenuAction::NewFolder);

        let sort_items = FluentPopupMenu::build_sort_menu(SortColumn::Size, SortOrder::Descending, true);
        assert!(sort_items.iter().any(|i| i.action == PopupMenuAction::SortColumn(SortColumn::DateDeleted)));
        assert!(sort_items.iter().any(|i| i.checked && i.action == PopupMenuAction::SortColumn(SortColumn::Size)));
        assert!(sort_items.iter().any(|i| i.checked && i.action == PopupMenuAction::SortOrder(SortOrder::Descending)));

        let layout = compute_menu_layout(&sort_items);
        assert_eq!(layout.item_rects.len(), sort_items.len());
        assert_eq!(layout.separator_ys.len(), 1);
        assert!(layout.width_dip >= MENU_MIN_WIDTH_DIP);
        assert!(layout.height_dip > 0.0);

        let work = RECT {
            left: 0,
            top: 0,
            right: 800,
            bottom: 600,
        };
        assert_eq!(clamp_popup_origin_px(750, 550, 200, 150, work), (600, 400));

        let more_items = FluentPopupMenu::build_more_menu(false, true, true);
        assert!(more_items.iter().any(|i| i.action == PopupMenuAction::CheckForUpdates));
        assert!(more_items
            .iter()
            .any(|i| i.checked && i.action == PopupMenuAction::ToggleCheckUpdatesOnStartup));
        let more_items_off = FluentPopupMenu::build_more_menu(false, true, false);
        assert!(more_items_off
            .iter()
            .any(|i| !i.checked && i.action == PopupMenuAction::ToggleCheckUpdatesOnStartup));
    }

    #[test]
    fn test_popup_menu_hwnd_show_and_close_smoke() {
        let _com = StaComGuard::init().expect("STA COM");
        let graphics = Rc::new(SharedGraphics::new().expect("SharedGraphics"));
        let parent = ExplorerWindowHost::create(
            Rc::clone(&graphics),
            WindowConfig {
                visible: false,
                width_dip: 480.0,
                height_dip: 360.0,
                ..Default::default()
            },
            Box::new(NoopWindowHandler),
        )
        .expect("parent window");

        let popup = FluentPopupMenu::show(
            parent.hwnd(),
            graphics,
            parent.theme(),
            parent.dpi(),
            120,
            120,
            FluentPopupMenu::build_view_menu(ViewMode::Details, false),
            Box::new(|_| {}),
        )
        .expect("FluentPopupMenu::show should succeed");

        assert!(popup.is_open());
        assert!(!popup.hwnd().is_invalid());
        popup.close();
        assert!(!popup.is_open());
        unsafe {
            let _ = DestroyWindow(parent.hwnd());
        }
    }
}
