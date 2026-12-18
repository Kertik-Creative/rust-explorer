use std::cell::{Cell, RefCell};
use std::ffi::OsStr;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_TABBEDWINDOW,
    DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_SYSTEMBACKDROP_TYPE, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromWindow, ScreenToClient,
    HBRUSH, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{MARGINS, WM_MOUSELEAVE};
use windows::Win32::UI::HiDpi::{
    GetDpiForSystem, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TME_NONCLIENT, TRACKMOUSEEVENT,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, ABE_BOTTOM, ABE_LEFT, ABE_RIGHT, ABE_TOP, ABM_GETAUTOHIDEBAREX, ABM_GETSTATE,
    ABS_AUTOHIDE, APPBARDATA,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetMessageW,
    GetWindowLongPtrW, IsZoomed, LoadCursorW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, TranslateMessage, CS_DBLCLKS,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HTCLOSE, HTMAXBUTTON, HTMINBUTTON, IDC_ARROW,
    MINMAXINFO, MSG, NCCALCSIZE_PARAMS, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
    SWP_NOZORDER, SW_MAXIMIZE, SW_MINIMIZE, SW_RESTORE, SW_SHOW, WM_CHAR, WM_CLOSE, WM_CREATE,
    WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_GETMINMAXINFO, WM_KEYDOWN, WM_LBUTTONDBLCLK,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEHWHEEL, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCACTIVATE, WM_NCCALCSIZE, WM_NCCREATE, WM_NCDESTROY, WM_NCHITTEST,
    WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSELEAVE, WM_NCMOUSEMOVE, WM_NCPAINT, WM_PAINT,
    WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETTINGCHANGE, WM_SIZE, WNDCLASSEXW, WS_EX_APPWINDOW,
    WS_OVERLAPPEDWINDOW, WM_CAPTURECHANGED,
};
use windows_core::BOOL;

use crate::shell::context_menu::ContextMenuHost;
use crate::shell::to_wide_null;
use crate::ui::layout::{classify_hit_test, LayoutMetrics, Rect};
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::{query_system_theme, ThemeTokens};

const WINDOW_CLASS_NAME: PCWSTR = w!("RustExplorerMainWindow");
const MIN_WINDOW_WIDTH_DIP: f32 = 400.0;
const MIN_WINDOW_HEIGHT_DIP: f32 = 300.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CaptionButton {
    Minimize,
    Maximize,
    Close,
}

/// Initial geometry and pane visibility options for creating an `ExplorerWindowHost`.
#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width_dip: f32,
    pub height_dip: f32,
    pub nav_width_dip: f32,
    pub details_width_dip: f32,
    pub show_details_pane: bool,
    pub visible: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "File Explorer".to_string(),
            width_dip: 1280.0,
            height_dip: 800.0,
            nav_width_dip: 220.0,
            details_width_dip: 280.0,
            show_details_pane: false,
            visible: true,
        }
    }
}

/// Read/render context passed to `WindowEventHandler::on_paint`.
pub struct PaintContext<'a> {
    pub hwnd: HWND,
    pub graphics: &'a SharedGraphics,
    pub rt: &'a mut WindowRenderTarget,
    pub layout: &'a LayoutMetrics,
    pub theme: &'a ThemeTokens,
    pub dpi: u32,
    pub maximized: bool,
}

/// Delegate trait allowing Tasks 7 & 8 to wire chrome controls, panes, and app messages cleanly
/// without mutating `window.rs`.
pub trait WindowEventHandler {
    fn on_paint(&mut self, _ctx: &mut PaintContext<'_>) {}
    fn on_resize(&mut self, _layout: &LayoutMetrics, _dpi: u32) {}
    fn on_dpi_changed(&mut self, _dpi: u32, _layout: &LayoutMetrics) {}
    fn on_theme_changed(&mut self, _theme: &ThemeTokens) {}
    fn interactive_tab_rects(&self) -> Vec<Rect> {
        Vec::new()
    }
    fn on_mouse_move(&mut self, _x_dip: f32, _y_dip: f32, _modifiers: u32) -> bool {
        false
    }
    fn on_mouse_leave(&mut self) {}
    fn on_capture_changed(&mut self) {}
    fn on_mouse_down(
        &mut self,
        _button: MouseButton,
        _x_dip: f32,
        _y_dip: f32,
        _modifiers: u32,
        _click_count: u32,
    ) -> bool {
        false
    }
    fn on_mouse_up(&mut self, _button: MouseButton, _x_dip: f32, _y_dip: f32, _modifiers: u32) -> bool {
        false
    }
    fn on_mouse_wheel(
        &mut self,
        _delta_y: f32,
        _delta_x: f32,
        _x_dip: f32,
        _y_dip: f32,
        _modifiers: u32,
    ) -> bool {
        false
    }
    fn on_key_down(&mut self, _vk: u16, _lparam: LPARAM) -> bool {
        false
    }
    fn on_char(&mut self, _ch: char) -> bool {
        false
    }
    fn on_app_message(
        &mut self,
        _hwnd: HWND,
        _msg: u32,
        _wparam: WPARAM,
        _lparam: LPARAM,
    ) -> Option<LRESULT> {
        None
    }
    fn on_close(&mut self) -> bool {
        true
    }
    fn on_destroy(&mut self, _hwnd: HWND) {}
}

/// Default no-op handler for standalone host smoke tests.
pub struct NoopWindowHandler;
impl WindowEventHandler for NoopWindowHandler {}

struct WindowInner {
    hwnd: HWND,
    graphics: Rc<SharedGraphics>,
    rt: WindowRenderTarget,
    theme: ThemeTokens,
    dpi: u32,
    nav_width_dip: f32,
    details_width_dip: f32,
    show_details_pane: bool,
    layout: LayoutMetrics,
    cached_snapshot: Rc<Cell<(LayoutMetrics, ThemeTokens, u32)>>,
    hovered_caption: Option<CaptionButton>,
    pressed_caption: Option<CaptionButton>,
    tracking_client_leave: bool,
    tracking_nc_leave: bool,
    handler: Box<dyn WindowEventHandler>,
}

struct ThunkBox<T> {
    payload: T,
    released: Arc<AtomicBool>,
}

/// Ownership guard for a raw `ThunkBox` pointer passed into `CreateWindowExW`.
/// Ensures the allocation is freed exactly once even if `CreateWindowExW` fails after
/// `WM_NCCREATE`/`WM_NCDESTROY` have already run.
struct ThunkGuard<T> {
    ptr: *mut ThunkBox<T>,
    released: Arc<AtomicBool>,
    disarmed: bool,
}

impl<T> ThunkGuard<T> {
    fn new(payload: T) -> (Self, *mut ThunkBox<T>) {
        let released = Arc::new(AtomicBool::new(false));
        let ptr = Box::into_raw(Box::new(ThunkBox {
            payload,
            released: Arc::clone(&released),
        }));
        (
            Self {
                ptr,
                released,
                disarmed: false,
            },
            ptr,
        )
    }

    fn disarm(&mut self) {
        self.disarmed = true;
    }
}

impl<T> Drop for ThunkGuard<T> {
    fn drop(&mut self) {
        if !self.disarmed && !self.released.swap(true, Ordering::AcqRel) {
            unsafe {
                drop(Box::from_raw(self.ptr));
            }
        }
    }
}

unsafe fn reclaim_thunk_box<T>(ptr: *mut ThunkBox<T>) -> bool {
    if ptr.is_null() {
        return false;
    }
    let already_released = unsafe { (*ptr).released.swap(true, Ordering::AcqRel) };
    if !already_released {
        unsafe {
            drop(Box::from_raw(ptr));
        }
        true
    } else {
        false
    }
}

fn compute_initial_window_size_px(width_dip: f32, height_dip: f32, dpi: u32) -> (i32, i32) {
    let scale = dpi.max(96) as f32 / 96.0;
    let width_px = (width_dip.max(MIN_WINDOW_WIDTH_DIP) * scale).round() as i32;
    let height_px = (height_dip.max(MIN_WINDOW_HEIGHT_DIP) * scale).round() as i32;
    (width_px.max(1), height_px.max(1))
}

/// Stored in `GWLP_USERDATA` for `WndProc` dispatch. `menu_host` is kept outside `WindowInner`'s
/// `RefCell` so modal `TrackPopupMenuEx` re-entrancy (`WM_INITMENUPOPUP`, `WM_DRAWITEM`, etc.)
/// never conflicts with an active handler borrow.
struct WindowThunk {
    inner: Rc<RefCell<WindowInner>>,
    menu_host: Rc<RefCell<Option<Rc<ContextMenuHost>>>>,
}

/// Native Windows 11 Explorer window frame with DWM Mica Alt (`DWMSBT_TABBEDWINDOW`),
/// rounded corners (`DWMWCP_ROUND`), Snap Layout `HTMAXBUTTON` support, Per-Monitor V2 DPI,
/// and Direct2D premultiplied rendering.
pub struct ExplorerWindowHost {
    hwnd: HWND,
    inner: Rc<RefCell<WindowInner>>,
    menu_host: Rc<RefCell<Option<Rc<ContextMenuHost>>>>,
    cached_snapshot: Rc<Cell<(LayoutMetrics, ThemeTokens, u32)>>,
}

impl ExplorerWindowHost {
    /// Enables Per-Monitor V2 DPI awareness for the current process (idempotent).
    pub fn enable_per_monitor_v2_dpi_awareness() {
        static INIT: OnceLock<()> = OnceLock::new();
        INIT.get_or_init(|| unsafe {
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        });
    }

    /// Creates a new top-level Win32 Explorer window backed by `SharedGraphics`.
    pub fn create(
        graphics: Rc<SharedGraphics>,
        config: WindowConfig,
        handler: Box<dyn WindowEventHandler>,
    ) -> Result<Self, String> {
        Self::enable_per_monitor_v2_dpi_awareness();
        let hinstance = register_window_class()?;

        let (is_dark, accent_argb) = query_system_theme();
        let theme = ThemeTokens::from_system(is_dark, accent_argb);

        let initial_dpi = unsafe { GetDpiForSystem() }.max(96);
        let (width_px, height_px) =
            compute_initial_window_size_px(config.width_dip, config.height_dip, initial_dpi);
        let layout = LayoutMetrics::compute(
            config.width_dip.max(MIN_WINDOW_WIDTH_DIP),
            config.height_dip.max(MIN_WINDOW_HEIGHT_DIP),
            config.nav_width_dip,
            config.details_width_dip,
            config.show_details_pane,
        );

        let cached_snapshot = Rc::new(Cell::new((layout, theme, initial_dpi)));
        let inner = Rc::new(RefCell::new(WindowInner {
            hwnd: HWND::default(),
            graphics: Rc::clone(&graphics),
            rt: WindowRenderTarget::new(
                HWND::default(),
                graphics.d2d_factory.clone(),
                width_px as u32,
                height_px as u32,
                initial_dpi,
            ),
            theme,
            dpi: initial_dpi,
            nav_width_dip: config.nav_width_dip,
            details_width_dip: config.details_width_dip,
            show_details_pane: config.show_details_pane,
            layout,
            cached_snapshot: Rc::clone(&cached_snapshot),
            hovered_caption: None,
            pressed_caption: None,
            tracking_client_leave: false,
            tracking_nc_leave: false,
            handler,
        }));
        let menu_host = Rc::new(RefCell::new(None));

        let (mut thunk_guard, thunk_ptr) = ThunkGuard::new(WindowThunk {
            inner: Rc::clone(&inner),
            menu_host: Rc::clone(&menu_host),
        });

        let title_wide = to_wide_null(OsStr::new(&config.title));
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                WINDOW_CLASS_NAME,
                PCWSTR(title_wide.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                100,
                100,
                width_px,
                height_px,
                None,
                None,
                Some(hinstance),
                Some(thunk_ptr.cast()),
            )
        }
        .map_err(|e| format!("CreateWindowExW failed: {e}"))?;
        thunk_guard.disarm();

        // Recompute actual DPI & resize if the target monitor DPI differs from GetDpiForSystem.
        let actual_dpi = unsafe { GetDpiForWindow(hwnd) }.max(96);
        if actual_dpi != initial_dpi {
            let (target_w_px, target_h_px) =
                compute_initial_window_size_px(config.width_dip, config.height_dip, actual_dpi);
            {
                inner.borrow_mut().dpi = actual_dpi;
            }
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    target_w_px,
                    target_h_px,
                    SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
        {
            let mut state = inner.borrow_mut();
            state.hwnd = hwnd;
            state.dpi = actual_dpi;
            let mut rc = RECT::default();
            let _ = unsafe { GetClientRect(hwnd, &mut rc) };
            let cw = (rc.right - rc.left).max(1) as u32;
            let ch = (rc.bottom - rc.top).max(1) as u32;
            let mut rt = WindowRenderTarget::new(
                hwnd,
                graphics.d2d_factory.clone(),
                cw,
                ch,
                actual_dpi,
            );
            rt.set_dwrite_factory(graphics.dwrite_factory.clone());
            state.rt = rt;
            let scale = 96.0 / actual_dpi as f32;
            state.layout = LayoutMetrics::compute(
                cw as f32 * scale,
                ch as f32 * scale,
                state.nav_width_dip,
                state.details_width_dip,
                state.show_details_pane,
            );
            state
                .cached_snapshot
                .set((state.layout, state.theme, state.dpi));
        }

        if config.visible {
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        }

        Ok(Self {
            hwnd,
            inner,
            menu_host,
            cached_snapshot,
        })
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    /// Attaches a `ContextMenuHost` for forwarding `WM_INITMENUPOPUP`, `WM_DRAWITEM`,
    /// `WM_MEASUREITEM`, and `WM_MENUCHAR` without touching the main handler borrow.
    pub fn set_context_menu_host(&self, host: Rc<ContextMenuHost>) {
        *self.menu_host.borrow_mut() = Some(host);
    }

    pub fn set_handler(&self, handler: Box<dyn WindowEventHandler>) {
        if let Ok(mut state) = self.inner.try_borrow_mut() {
            state.handler = handler;
        }
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn layout(&self) -> LayoutMetrics {
        if let Ok(state) = self.inner.try_borrow() {
            state.layout
        } else {
            self.cached_snapshot.get().0
        }
    }

    pub fn theme(&self) -> ThemeTokens {
        if let Ok(state) = self.inner.try_borrow() {
            state.theme
        } else {
            self.cached_snapshot.get().1
        }
    }

    pub fn dpi(&self) -> u32 {
        if let Ok(state) = self.inner.try_borrow() {
            state.dpi
        } else {
            self.cached_snapshot.get().2
        }
    }

    pub fn set_pane_widths(
        &self,
        nav_width_dip: f32,
        details_width_dip: f32,
        show_details_pane: bool,
    ) {
        if let Ok(mut state) = self.inner.try_borrow_mut() {
            state.nav_width_dip = nav_width_dip;
            state.details_width_dip = details_width_dip;
            state.show_details_pane = show_details_pane;
            let width_dip = state.layout.width_dip;
            let height_dip = state.layout.height_dip;
            state.layout = LayoutMetrics::compute(
                width_dip,
                height_dip,
                nav_width_dip,
                details_width_dip,
                show_details_pane,
            );
            state
                .cached_snapshot
                .set((state.layout, state.theme, state.dpi));
            self.invalidate();
        }
    }

    pub fn set_title(&self, title: &str) {
        let wide = to_wide_null(OsStr::new(title));
        unsafe {
            let _ = SetWindowTextW(self.hwnd, PCWSTR(wide.as_ptr()));
        }
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
        }
    }

    pub fn close(&self) {
        unsafe {
            let _ = PostMessageW(Some(self.hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }

    /// Standard Win32 UI message loop. Exits when `WM_QUIT` is posted.
    pub fn run_message_loop() {
        let mut msg = MSG::default();
        unsafe {
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    /// Posts `WM_QUIT` to terminate `run_message_loop`.
    pub fn post_quit(exit_code: i32) {
        unsafe { PostQuitMessage(exit_code) };
    }
}

fn register_window_class() -> Result<HINSTANCE, String> {
    static REGISTERED: OnceLock<Result<usize, String>> = OnceLock::new();
    let res = REGISTERED.get_or_init(|| {
        let hmodule = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
        let hinstance = HINSTANCE(hmodule.0);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|e| format!("LoadCursorW failed: {e}"))?;

        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: Default::default(),
            hCursor: cursor,
            // Null brush prevents GDI background flashes over DWM Mica Alt.
            hbrBackground: HBRUSH::default(),
            lpszMenuName: PCWSTR::null(),
            lpszClassName: WINDOW_CLASS_NAME,
            hIconSm: Default::default(),
        };

        let atom = unsafe { RegisterClassExW(&wc) };
        if atom == 0 {
            return Err("RegisterClassExW failed".to_string());
        }
        Ok(hinstance.0 as usize)
    });

    match res {
        Ok(raw) => Ok(HINSTANCE(*raw as *mut std::ffi::c_void)),
        Err(e) => Err(e.clone()),
    }
}

fn apply_dwm_frame_and_theme(hwnd: HWND, is_dark: bool) {
    let margins = MARGINS {
        cxLeftWidth: -1,
        cxRightWidth: -1,
        cyTopHeight: -1,
        cyBottomHeight: -1,
    };
    unsafe {
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);

        let backdrop: DWM_SYSTEMBACKDROP_TYPE = DWMSBT_TABBEDWINDOW;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            (&backdrop as *const DWM_SYSTEMBACKDROP_TYPE).cast(),
            std::mem::size_of::<DWM_SYSTEMBACKDROP_TYPE>() as u32,
        );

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

fn paint_default_chrome_and_panes(ctx: &mut PaintContext<'_>, hovered: Option<CaptionButton>, pressed: Option<CaptionButton>) {
    let layout = ctx.layout;
    let theme = ctx.theme;

    // Tier 1: Tab strip stays transparent (`alpha = 0`) so DWM Mica Alt shines through.
    // Draw the 3 Windows 11 caption buttons on the right of the tab strip.
    draw_caption_button(
        ctx.rt,
        ctx.graphics,
        layout.caption_buttons.minimize,
        "\u{E921}",
        CaptionButton::Minimize,
        hovered,
        pressed,
        theme,
    );
    let max_glyph = if ctx.maximized { "\u{E923}" } else { "\u{E922}" };
    draw_caption_button(
        ctx.rt,
        ctx.graphics,
        layout.caption_buttons.maximize,
        max_glyph,
        CaptionButton::Maximize,
        hovered,
        pressed,
        theme,
    );
    draw_caption_button(
        ctx.rt,
        ctx.graphics,
        layout.caption_buttons.close,
        "\u{E8BB}",
        CaptionButton::Close,
        hovered,
        pressed,
        theme,
    );

    // Tier 2 & 3: Nav bar and Command bar
    ctx.rt.fill_rect(layout.nav_bar, theme.nav_bar);
    ctx.rt.fill_rect(layout.command_bar, theme.command_bar);
    ctx.rt.fill_rounded_rect(layout.address_bar, 6.0, 6.0, theme.address_pill);
    ctx.rt.draw_rounded_rect(layout.address_bar, 6.0, 6.0, theme.border_hairline, 1.0);
    ctx.rt.fill_rounded_rect(layout.search_box, 6.0, 6.0, theme.address_pill);
    ctx.rt.draw_rounded_rect(layout.search_box, 6.0, 6.0, theme.border_hairline, 1.0);

    // Tier 4 & Panes
    ctx.rt.fill_rect(layout.nav_pane, theme.surface_secondary);
    ctx.rt.fill_rect(layout.nav_splitter, theme.surface_secondary);
    ctx.rt.fill_rect(layout.viewport, theme.surface_base);
    if layout.details_pane.width > 0.0 {
        ctx.rt.fill_rect(layout.details_splitter, theme.surface_secondary);
        ctx.rt.fill_rect(layout.details_pane, theme.surface_secondary);
    }
    ctx.rt.fill_rect(layout.status_bar, theme.surface_secondary);

    // Crisp 1px Fluent hairline separators
    ctx.rt.draw_line(
        0.0,
        layout.command_bar.bottom(),
        layout.width_dip,
        layout.command_bar.bottom(),
        theme.border_hairline,
        1.0,
    );
    ctx.rt.draw_line(
        layout.nav_splitter.x,
        layout.nav_splitter.y,
        layout.nav_splitter.x,
        layout.nav_splitter.bottom(),
        theme.border_hairline,
        1.0,
    );
    if layout.details_pane.width > 0.0 {
        ctx.rt.draw_line(
            layout.details_splitter.x,
            layout.details_splitter.y,
            layout.details_splitter.x,
            layout.details_splitter.bottom(),
            theme.border_hairline,
            1.0,
        );
    }
    ctx.rt.draw_line(
        0.0,
        layout.status_bar.y,
        layout.width_dip,
        layout.status_bar.y,
        theme.border_hairline,
        1.0,
    );
}

#[allow(clippy::too_many_arguments)]
fn draw_caption_button(
    rt: &WindowRenderTarget,
    graphics: &SharedGraphics,
    rect: Rect,
    glyph: &str,
    kind: CaptionButton,
    hovered: Option<CaptionButton>,
    pressed: Option<CaptionButton>,
    theme: &ThemeTokens,
) {
    let is_pressed = pressed == Some(kind);
    let is_hovered = hovered == Some(kind);
    let mut glyph_color = theme.text_primary;

    if kind == CaptionButton::Close {
        if is_pressed {
            rt.fill_rect(rect, theme.close_button_pressed);
            glyph_color = windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
        } else if is_hovered {
            rt.fill_rect(rect, theme.close_button_hover);
            glyph_color = windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F {
                r: 1.0,
                g: 1.0,
                b: 1.0,
                a: 1.0,
            };
        }
    } else if is_pressed || is_hovered {
        rt.fill_rect(rect, theme.control_hover);
    }

    rt.draw_text(glyph, &graphics.icon_glyph_small, rect, glyph_color);
}

fn lparam_to_signed_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn lparam_to_dip_xy(lparam: LPARAM, dpi: u32) -> (f32, f32) {
    let (x, y) = lparam_to_signed_xy(lparam);
    let inv_scale = 96.0 / dpi.max(96) as f32;
    (x as f32 * inv_scale, y as f32 * inv_scale)
}

unsafe extern "system" fn wnd_proc(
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

    let user_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut ThunkBox<WindowThunk>;
    if user_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let thunk = unsafe { &(*user_ptr).payload };

    // Forward shell context-menu messages without touching WindowInner's RefCell.
    if let Some(menu_host) = thunk.menu_host.borrow().as_ref() {
        if let Some(res) = menu_host.handle_menu_message(hwnd, msg, wparam, lparam) {
            return res;
        }
    }

    let result = dispatch_window_message(hwnd, msg, wparam, lparam, &thunk.inner);

    if msg == WM_NCDESTROY {
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let _ = reclaim_thunk_box(user_ptr);
        }
    }

    result
}

fn dispatch_window_message(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
    inner_rc: &Rc<RefCell<WindowInner>>,
) -> LRESULT {
    match msg {
        WM_CREATE => {
            if let Ok(state) = inner_rc.try_borrow() {
                apply_dwm_frame_and_theme(hwnd, state.theme.is_dark);
            }
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED | SWP_NOACTIVATE,
                );
            }
            LRESULT(0)
        }

        WM_NCCALCSIZE => {
            if wparam.0 != 0 {
                if unsafe { IsZoomed(hwnd) }.as_bool() {
                    // Clamp maximized client rect to the monitor work area so the top tab strip
                    // is never clipped off-screen or pushed behind the taskbar.
                    let params = unsafe { &mut *(lparam.0 as *mut NCCALCSIZE_PARAMS) };
                    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
                    let mut mi = MONITORINFO {
                        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                        ..Default::default()
                    };
                    if unsafe { GetMonitorInfoW(hmon, &mut mi) }.as_bool() {
                        let mut rc = mi.rcWork;
                        if rc == mi.rcMonitor {
                            let mut abd = APPBARDATA {
                                cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                                ..Default::default()
                            };
                            let tb_state = unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) };
                            if (tb_state & ABS_AUTOHIDE as usize) != 0 {
                                for (edge, inset) in [
                                    (ABE_BOTTOM, 0i32),
                                    (ABE_TOP, 1),
                                    (ABE_LEFT, 2),
                                    (ABE_RIGHT, 3),
                                ] {
                                    let mut edge_abd = APPBARDATA {
                                        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
                                        uEdge: edge,
                                        rc: mi.rcMonitor,
                                        ..Default::default()
                                    };
                                    if unsafe { SHAppBarMessage(ABM_GETAUTOHIDEBAREX, &mut edge_abd) }
                                        != 0
                                    {
                                        match inset {
                                            0 => rc.bottom -= 2,
                                            1 => rc.top += 2,
                                            2 => rc.left += 2,
                                            _ => rc.right -= 2,
                                        }
                                        break;
                                    }
                                }
                            }
                        }
                        params.rgrc[0] = rc;
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_NCPAINT => LRESULT(0),

        WM_NCACTIVATE => {
            // Suppress DefWindowProcW's non-client caption/button painting over our transparent
            // D2D tab strip while still allowing window activation state transitions.
            LRESULT(1)
        }

        // Undocumented Win32 NC theme messages (WM_NCUAHDRAWCAPTION / WM_NCUAHDRAWFRAME)
        0x00AE | 0x00AF => LRESULT(0),

        WM_GETMINMAXINFO => {
            let mmi = unsafe { &mut *(lparam.0 as *mut MINMAXINFO) };
            let dpi = inner_rc.try_borrow().map(|s| s.dpi).unwrap_or(96);
            let scale = dpi.max(96) as f32 / 96.0;
            mmi.ptMinTrackSize.x = (MIN_WINDOW_WIDTH_DIP * scale).round() as i32;
            mmi.ptMinTrackSize.y = (MIN_WINDOW_HEIGHT_DIP * scale).round() as i32;
            LRESULT(0)
        }

        WM_NCHITTEST => {
            let Ok(state) = inner_rc.try_borrow() else {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            };
            let (sx, sy) = lparam_to_signed_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            let mut client_rc = RECT::default();
            if !unsafe { ScreenToClient(hwnd, &mut pt) }.as_bool()
                || unsafe { GetClientRect(hwnd, &mut client_rc) }.is_err()
            {
                return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
            }
            let width = client_rc.right - client_rc.left;
            let height = client_rc.bottom - client_rc.top;
            let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
            let interactive_tabs = state.handler.interactive_tab_rects();
            let hit = classify_hit_test(
                pt.x,
                pt.y,
                width,
                height,
                state.dpi,
                maximized,
                &state.layout.caption_buttons,
                &interactive_tabs,
            );
            LRESULT(hit)
        }

        WM_NCMOUSEMOVE => {
            let hit = wparam.0 as i32;
            let next = match hit {
                x if x == HTMINBUTTON as i32 => Some(CaptionButton::Minimize),
                x if x == HTMAXBUTTON as i32 => Some(CaptionButton::Maximize),
                x if x == HTCLOSE as i32 => Some(CaptionButton::Close),
                _ => None,
            };
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                if !state.tracking_nc_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_NONCLIENT | TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                        state.tracking_nc_leave = true;
                    }
                }
                if state.hovered_caption != next {
                    state.hovered_caption = next;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_NCMOUSELEAVE => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.tracking_nc_leave = false;
                if state.hovered_caption.is_some() || state.pressed_caption.is_some() {
                    state.hovered_caption = None;
                    state.pressed_caption = None;
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }

        WM_NCLBUTTONDOWN => {
            let hit = wparam.0 as i32;
            let btn = match hit {
                x if x == HTMINBUTTON as i32 => Some(CaptionButton::Minimize),
                x if x == HTMAXBUTTON as i32 => Some(CaptionButton::Maximize),
                x if x == HTCLOSE as i32 => Some(CaptionButton::Close),
                _ => None,
            };
            if let Some(btn) = btn {
                if let Ok(mut state) = inner_rc.try_borrow_mut() {
                    state.pressed_caption = Some(btn);
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_NCLBUTTONUP => {
            let hit = wparam.0 as i32;
            let btn = match hit {
                x if x == HTMINBUTTON as i32 => Some(CaptionButton::Minimize),
                x if x == HTMAXBUTTON as i32 => Some(CaptionButton::Maximize),
                x if x == HTCLOSE as i32 => Some(CaptionButton::Close),
                _ => None,
            };
            if let Some(btn) = btn {
                let was_pressed = if let Ok(mut state) = inner_rc.try_borrow_mut() {
                    let prev = state.pressed_caption.take();
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    prev == Some(btn)
                } else {
                    false
                };
                if was_pressed {
                    match btn {
                        CaptionButton::Minimize => unsafe {
                            let _ = ShowWindow(hwnd, SW_MINIMIZE);
                        },
                        CaptionButton::Maximize => unsafe {
                            let cmd = if IsZoomed(hwnd).as_bool() {
                                SW_RESTORE
                            } else {
                                SW_MAXIMIZE
                            };
                            let _ = ShowWindow(hwnd, cmd);
                        },
                        CaptionButton::Close => unsafe {
                            let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                        },
                    }
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }

        WM_ERASEBKGND => LRESULT(1),

        WM_SIZE => {
            let cw = (lparam.0 & 0xFFFF) as u32;
            let ch = ((lparam.0 >> 16) & 0xFFFF) as u32;
            if cw > 0 && ch > 0 {
                if let Ok(mut state) = inner_rc.try_borrow_mut() {
                    state.rt.resize(cw, ch);
                    let scale = 96.0 / state.dpi.max(96) as f32;
                    let new_layout = LayoutMetrics::compute(
                        cw as f32 * scale,
                        ch as f32 * scale,
                        state.nav_width_dip,
                        state.details_width_dip,
                        state.show_details_pane,
                    );
                    state.layout = new_layout;
                    state
                        .cached_snapshot
                        .set((state.layout, state.theme, state.dpi));
                    let dpi = state.dpi;
                    state.handler.on_resize(&new_layout, dpi);
                }
            }
            LRESULT(0)
        }

        WM_DPICHANGED => {
            let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96);
            let suggested = unsafe { &*(lparam.0 as *const RECT) };
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.dpi = new_dpi;
                state.rt.set_dpi(new_dpi);
                state
                    .cached_snapshot
                    .set((state.layout, state.theme, new_dpi));
            }
            unsafe {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                let mut rc = RECT::default();
                let _ = unsafe { GetClientRect(hwnd, &mut rc) };
                let cw = (rc.right - rc.left).max(1) as u32;
                let ch = (rc.bottom - rc.top).max(1) as u32;
                state.rt.resize(cw, ch);
                let scale = 96.0 / new_dpi as f32;
                let new_layout = LayoutMetrics::compute(
                    cw as f32 * scale,
                    ch as f32 * scale,
                    state.nav_width_dip,
                    state.details_width_dip,
                    state.show_details_pane,
                );
                state.layout = new_layout;
                state
                    .cached_snapshot
                    .set((state.layout, state.theme, new_dpi));
                state.handler.on_dpi_changed(new_dpi, &new_layout);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }

        WM_SETTINGCHANGE => {
            let (is_dark, accent_argb) = query_system_theme();
            let new_theme = ThemeTokens::from_system(is_dark, accent_argb);
            apply_dwm_frame_and_theme(hwnd, new_theme.is_dark);
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.theme = new_theme;
                state
                    .cached_snapshot
                    .set((state.layout, state.theme, state.dpi));
                state.handler.on_theme_changed(&new_theme);
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }

        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let _hdc = unsafe { BeginPaint(hwnd, &mut ps) };
            let mut needs_redraw = false;

            if let Ok(mut state_guard) = inner_rc.try_borrow_mut() {
                let state = &mut *state_guard;
                let maximized = unsafe { IsZoomed(hwnd) }.as_bool();
                if state.rt.begin_draw().is_ok() {
                    let mut ctx = PaintContext {
                        hwnd,
                        graphics: &state.graphics,
                        rt: &mut state.rt,
                        layout: &state.layout,
                        theme: &state.theme,
                        dpi: state.dpi,
                        maximized,
                    };
                    paint_default_chrome_and_panes(
                        &mut ctx,
                        state.hovered_caption,
                        state.pressed_caption,
                    );
                    state.handler.on_paint(&mut ctx);

                    if matches!(state.rt.end_draw(), Ok(false)) {
                        needs_redraw = true;
                    }
                }
            }

            unsafe {
                let _ = EndPaint(hwnd, &ps);
            }
            if needs_redraw {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_MOUSEMOVE => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                if !state.tracking_client_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    if unsafe { TrackMouseEvent(&mut tme) }.is_ok() {
                        state.tracking_client_leave = true;
                    }
                }
                let (x_dip, y_dip) = lparam_to_dip_xy(lparam, state.dpi);
                if state.handler.on_mouse_move(x_dip, y_dip, wparam.0 as u32) {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }

        WM_MOUSELEAVE => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.tracking_client_leave = false;
                state.handler.on_mouse_leave();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_CAPTURECHANGED => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.handler.on_capture_changed();
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
            let (button, click_count) = match msg {
                WM_LBUTTONDOWN => (MouseButton::Left, 1),
                WM_LBUTTONDBLCLK => (MouseButton::Left, 2),
                WM_RBUTTONDOWN => (MouseButton::Right, 1),
                _ => (MouseButton::Middle, 1),
            };
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                let (x_dip, y_dip) = lparam_to_dip_xy(lparam, state.dpi);
                if state
                    .handler
                    .on_mouse_down(button, x_dip, y_dip, wparam.0 as u32, click_count)
                {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }

        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            let button = match msg {
                WM_LBUTTONUP => MouseButton::Left,
                WM_RBUTTONUP => MouseButton::Right,
                _ => MouseButton::Middle,
            };
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                let (x_dip, y_dip) = lparam_to_dip_xy(lparam, state.dpi);
                if state
                    .handler
                    .on_mouse_up(button, x_dip, y_dip, wparam.0 as u32)
                {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }

        WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
            let raw_delta = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32 / 120.0;
            let (delta_y, delta_x) = if msg == WM_MOUSEWHEEL {
                (raw_delta, 0.0)
            } else {
                (0.0, raw_delta)
            };
            let (sx, sy) = lparam_to_signed_xy(lparam);
            let mut pt = POINT { x: sx, y: sy };
            unsafe {
                let _ = ScreenToClient(hwnd, &mut pt);
            }
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                let inv_scale = 96.0 / state.dpi.max(96) as f32;
                let x_dip = pt.x as f32 * inv_scale;
                let y_dip = pt.y as f32 * inv_scale;
                let mods = (wparam.0 & 0xFFFF) as u32;
                if state
                    .handler
                    .on_mouse_wheel(delta_y, delta_x, x_dip, y_dip, mods)
                {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
            LRESULT(0)
        }

        WM_KEYDOWN => {
            let handled = if let Ok(mut state) = inner_rc.try_borrow_mut() {
                let handled = state.handler.on_key_down(wparam.0 as u16, lparam);
                if handled {
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
                handled
            } else {
                false
            };
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }

        WM_CHAR => {
            let handled = if let Some(ch) = char::from_u32(wparam.0 as u32) {
                if let Ok(mut state) = inner_rc.try_borrow_mut() {
                    let handled = state.handler.on_char(ch);
                    if handled {
                        unsafe {
                            let _ = InvalidateRect(Some(hwnd), None, false);
                        }
                    }
                    handled
                } else {
                    false
                }
            } else {
                false
            };
            if handled {
                LRESULT(0)
            } else {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            }
        }

        WM_CLOSE => {
            let allow_close = if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.handler.on_close()
            } else {
                true
            };
            if allow_close {
                unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
            } else {
                LRESULT(0)
            }
        }

        WM_DESTROY => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.handler.on_destroy(hwnd);
            }
            LRESULT(0)
        }

        _ => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                if let Some(res) = state.handler.on_app_message(hwnd, msg, wparam, lparam) {
                    return res;
                }
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;
    use windows::Win32::Graphics::Gdi::UpdateWindow;
    use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;

    #[test]
    fn test_compute_initial_window_size_px_scales_with_dpi_and_clamps_minimum() {
        assert_eq!(compute_initial_window_size_px(1280.0, 800.0, 96), (1280, 800));
        assert_eq!(compute_initial_window_size_px(1280.0, 800.0, 144), (1920, 1200));
        assert_eq!(compute_initial_window_size_px(1280.0, 800.0, 192), (2560, 1600));
        // Below minimum DIP dimensions must clamp to MIN_WINDOW_* before scaling.
        assert_eq!(compute_initial_window_size_px(200.0, 150.0, 144), (600, 450));
        // Invalid/zero DPI clamps to 96 DPI.
        assert_eq!(compute_initial_window_size_px(400.0, 300.0, 0), (400, 300));
    }

    #[test]
    fn test_thunk_guard_prevents_double_free_on_ncdestroy_before_create_error() {
        struct DropCounter(Arc<AtomicUsize>);
        impl Drop for DropCounter {
            fn drop(&mut self) {
                self.0.fetch_add(1, Ordering::SeqCst);
            }
        }

        // Case 1: CreateWindowExW fails before WM_NCCREATE -> guard frees exactly once.
        let drops_a = Arc::new(AtomicUsize::new(0));
        {
            let (guard, _ptr) = ThunkGuard::new(DropCounter(Arc::clone(&drops_a)));
            drop(guard);
        }
        assert_eq!(drops_a.load(Ordering::SeqCst), 1);

        // Case 2: WM_NCDESTROY runs before CreateWindowExW returns Err -> freed once, guard does not double-free.
        let drops_b = Arc::new(AtomicUsize::new(0));
        {
            let (guard, ptr) = ThunkGuard::new(DropCounter(Arc::clone(&drops_b)));
            assert!(unsafe { reclaim_thunk_box(ptr) });
            assert_eq!(drops_b.load(Ordering::SeqCst), 1);
            // Null pointer is a safe no-op, and dropping guard must not dereference or double-free ptr.
            assert!(!unsafe { reclaim_thunk_box(std::ptr::null_mut::<ThunkBox<DropCounter>>()) });
            drop(guard);
        }
        assert_eq!(drops_b.load(Ordering::SeqCst), 1);

        // Case 3: CreateWindowExW succeeds -> guard disarms, WM_NCDESTROY frees once later.
        let drops_c = Arc::new(AtomicUsize::new(0));
        let ptr_c = {
            let (mut guard, ptr) = ThunkGuard::new(DropCounter(Arc::clone(&drops_c)));
            guard.disarm();
            ptr
        };
        assert_eq!(drops_c.load(Ordering::SeqCst), 0);
        assert!(unsafe { reclaim_thunk_box(ptr_c) });
        assert_eq!(drops_c.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn test_window_host_dwm_mica_and_d2d_paint_smoke() {
        let _com = crate::shell::StaComGuard::init().expect("STA COM init should succeed");

        let graphics = Rc::new(SharedGraphics::new().expect("SharedGraphics::new should succeed"));
        let config = WindowConfig {
            title: "Smoke Test".to_string(),
            width_dip: 640.0,
            height_dip: 480.0,
            visible: false,
            ..Default::default()
        };
        let host = ExplorerWindowHost::create(graphics, config, Box::new(NoopWindowHandler))
            .expect("ExplorerWindowHost::create should succeed");

        assert!(!host.hwnd().is_invalid());
        assert_eq!(host.layout().tab_strip.height, 40.0);
        assert_eq!(host.layout().status_bar.height, 26.0);
        assert!(host.dpi() >= 96);
        assert!(
            (host.layout().width_dip - 640.0).abs() <= 2.0,
            "expected ~640.0 DIP width at {} DPI, got {}",
            host.dpi(),
            host.layout().width_dip
        );
        assert!(
            (host.layout().height_dip - 480.0).abs() <= 2.0,
            "expected ~480.0 DIP height at {} DPI, got {}",
            host.dpi(),
            host.layout().height_dip
        );

        host.invalidate();
        unsafe {
            let _ = UpdateWindow(host.hwnd());
            let _ = DestroyWindow(host.hwnd());
        }
    }
}
