use std::cell::RefCell;
use std::collections::VecDeque;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Gdi::{
    CreateFontW, CreateSolidBrush, DeleteObject, InvalidateRect, SetBkColor, SetTextColor,
    CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DEFAULT_PITCH, DEFAULT_QUALITY, FF_DONTCARE, HBRUSH,
    HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{EM_GETSEL, EM_SETSEL};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SetFocus, VK_BACK, VK_DELETE, VK_ESCAPE, VK_RETURN, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW,
    GetWindowTextLengthW, GetWindowTextW, IsWindow, PostMessageW, SendMessageW,
    SetWindowLongPtrW, SetWindowPos, SetWindowTextW, EN_CHANGE, GWLP_USERDATA, GWLP_WNDPROC,
    SWP_NOACTIVATE, SWP_NOZORDER, WM_APP, WM_CHAR, WM_CLEAR, WM_COMMAND, WM_CTLCOLOREDIT, WM_CUT,
    WM_IME_ENDCOMPOSITION, WM_IME_STARTCOMPOSITION, WM_KEYDOWN, WM_KILLFOCUS, WM_NCDESTROY,
    WM_PASTE, WM_SETFONT, WNDPROC, WS_CHILD, WS_VISIBLE,
};

use crate::core::snapshot::{split_stem_ext, validate_filename};
use crate::core::sort::cmp_natural;
use crate::shell::to_wide_null;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::{argb_to_color_f, ThemeTokens};

const ES_AUTOHSCROLL_STYLE: u32 = 0x0080;

/// Custom window message posted to the parent HWND when an inline edit event is ready.
pub const WM_INLINE_EDIT_EVENT: u32 = WM_APP + 0x41;

/// Custom window message posted back to the subclassed `EDIT` HWND when async
/// address-bar path autocomplete completes on a worker thread.
pub const WM_AUTOCOMPLETE_RESULT: u32 = WM_APP + 0x42;

/// Operating mode for [`InlineEditOverlay`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineEditMode {
    Rename { target_idx: usize, is_dir: bool },
    AddressBar,
    SearchBox,
}

/// Asynchronous result produced by [`InlineEditOverlay`] interaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InlineEditEvent {
    CommitRename { target_idx: usize, new_name: String },
    CommitAddress(String),
    CommitSearch(String),
    SearchTextChanged(String),
    ValidationFailed(String),
    Cancelled,
}

/// Converts a UTF-8 byte-range stem from [`split_stem_ext`] into UTF-16 code-unit indices
/// suitable for Win32 `EM_SETSEL`.
pub fn compute_stem_selection_utf16(name: &str, is_dir: bool) -> (u32, u32) {
    let (start_b, end_b) = split_stem_ext(name, is_dir);
    let start_u16 = name[..start_b].encode_utf16().count() as u32;
    let end_u16 = name[..end_b].encode_utf16().count() as u32;
    (start_u16, end_u16)
}

/// Attempts filesystem prefix autocomplete for `Tab` in `InlineEditMode::AddressBar`.
pub fn autocomplete_path(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    let sep_idx = trimmed.rfind(['\\', '/'])?;
    let parent_dir = PathBuf::from(&trimmed[..=sep_idx]);
    let prefix = &trimmed[sep_idx + 1..];

    let entries = std::fs::read_dir(&parent_dir).ok()?;
    let prefix_lower = prefix.to_lowercase();
    let mut candidates: Vec<(String, bool)> = Vec::new();

    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if prefix.is_empty() || name.to_lowercase().starts_with(&prefix_lower) {
            let is_dir = entry.file_type().map(|t| t.is_dir()).unwrap_or(false);
            candidates.push((name, is_dir));
        }
    }

    if candidates.is_empty() {
        return None;
    }

    candidates.sort_by(|(a_name, a_dir), (b_name, b_dir)| {
        b_dir.cmp(a_dir).then_with(|| cmp_natural(a_name, b_name))
    });

    let (best, is_dir) = &candidates[0];
    let mut completed = parent_dir.join(best).to_string_lossy().into_owned();
    if *is_dir && !completed.ends_with('\\') {
        completed.push('\\');
    }
    Some(completed)
}

fn color_f_to_colorref(c: D2D1_COLOR_F) -> COLORREF {
    let r = (c.r.clamp(0.0, 1.0) * 255.0).round() as u32;
    let g = (c.g.clamp(0.0, 1.0) * 255.0).round() as u32;
    let b = (c.b.clamp(0.0, 1.0) * 255.0).round() as u32;
    COLORREF((b << 16) | (g << 8) | r)
}

fn dip_rect_to_px(rect: Rect, dpi: u32) -> (i32, i32, i32, i32) {
    let scale = dpi.max(96) as f32 / 96.0;
    let x = (rect.x * scale).round() as i32;
    let y = (rect.y * scale).round() as i32;
    let w = (rect.width * scale).round().max(1.0) as i32;
    let h = (rect.height * scale).round().max(1.0) as i32;
    (x, y, w, h)
}

fn create_dpi_edit_font(dpi: u32) -> HFONT {
    let height_px = -((13.5 * dpi.max(96) as f32 / 96.0).round() as i32).max(11);
    let face = w!("Segoe UI Variable Text");
    unsafe {
        CreateFontW(
            height_px,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            DEFAULT_QUALITY,
            (DEFAULT_PITCH.0 | FF_DONTCARE.0) as u32,
            face,
        )
    }
}

fn read_hwnd_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; len as usize + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..copied as usize])
}

fn set_hwnd_text_and_sel(hwnd: HWND, text: &str, sel_start: u32, sel_end: u32) {
    let wide = to_wide_null(OsStr::new(text));
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
        let _ = SendMessageW(
            hwnd,
            EM_SETSEL,
            Some(WPARAM(sel_start as usize)),
            Some(LPARAM(sel_end as isize)),
        );
    }
}

fn apply_autocomplete_to_hwnd(hwnd: HWND, text: &str) {
    let end = text.encode_utf16().count() as u32;
    set_hwnd_text_and_sel(hwnd, text, end, end);
}

#[derive(Debug)]
struct AutocompleteShared {
    generation: AtomicU64,
    latest: Mutex<Option<(u64, String)>>,
}

impl AutocompleteShared {
    fn new() -> Self {
        Self {
            generation: AtomicU64::new(0),
            latest: Mutex::new(None),
        }
    }

    fn current_generation(&self) -> u64 {
        self.generation.load(Ordering::SeqCst)
    }

    fn bump_generation(&self) -> u64 {
        if let Ok(mut guard) = self.latest.lock() {
            *guard = None;
        }
        self.generation.fetch_add(1, Ordering::SeqCst).wrapping_add(1)
    }

    fn store_if_current(&self, generation: u64, completed: String) -> bool {
        if self.generation.load(Ordering::SeqCst) != generation {
            return false;
        }
        if let Ok(mut guard) = self.latest.lock() {
            if self.generation.load(Ordering::SeqCst) != generation {
                return false;
            }
            *guard = Some((generation, completed));
            true
        } else {
            false
        }
    }

    fn take_if_current(&self, expected_generation: u64) -> Option<String> {
        if self.generation.load(Ordering::SeqCst) != expected_generation {
            return None;
        }
        let mut guard = self.latest.lock().ok()?;
        match guard.take() {
            Some((generation, path))
                if generation == expected_generation
                    && self.generation.load(Ordering::SeqCst) == expected_generation =>
            {
                Some(path)
            }
            _ => None,
        }
    }
}

fn spawn_autocomplete_worker(
    edit_hwnd: HWND,
    input: String,
    generation: u64,
    shared: Arc<AutocompleteShared>,
    hwnd_alive: Arc<AtomicBool>,
) {
    let hwnd_raw = edit_hwnd.0 as usize;
    let _ = std::thread::Builder::new()
        .name("inline-edit-autocomplete".to_string())
        .spawn(move || {
            if !hwnd_alive.load(Ordering::Acquire) || shared.current_generation() != generation {
                return;
            }
            let Some(completed) = autocomplete_path(&input) else {
                return;
            };
            if !hwnd_alive.load(Ordering::Acquire) || !shared.store_if_current(generation, completed)
            {
                return;
            }
            let target_hwnd = HWND(hwnd_raw as *mut std::ffi::c_void);
            unsafe {
                let _ = PostMessageW(
                    Some(target_hwnd),
                    WM_AUTOCOMPLETE_RESULT,
                    WPARAM(generation as usize),
                    LPARAM(0),
                );
            }
        });
}

struct OverlayInner {
    parent: HWND,
    edit_hwnd: HWND,
    orig_proc: WNDPROC,
    mode: InlineEditMode,
    rect_dip: Rect,
    dpi: u32,
    theme: ThemeTokens,
    bg_brush: HBRUSH,
    bg_colorref: COLORREF,
    text_colorref: COLORREF,
    font: HFONT,
    validation_error: Option<String>,
    events: VecDeque<InlineEditEvent>,
    autocomplete: Arc<AutocompleteShared>,
    hwnd_alive: Arc<AtomicBool>,
    in_ime_composition: bool,
    closing: bool,
}

impl OverlayInner {
    fn invalidate_autocomplete(&self) {
        self.autocomplete.bump_generation();
    }

    fn free_gdi(&mut self) {
        if !self.bg_brush.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.bg_brush.0));
            }
            self.bg_brush = HBRUSH::default();
        }
        if !self.font.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.font.0));
            }
            self.font = HFONT::default();
        }
    }

    fn push_event(&mut self, ev: InlineEditEvent) {
        self.events.push_back(ev);
        if !self.parent.is_invalid() {
            unsafe {
                let _ = PostMessageW(Some(self.parent), WM_INLINE_EDIT_EVENT, WPARAM(0), LPARAM(0));
            }
        }
    }
}

impl Drop for OverlayInner {
    fn drop(&mut self) {
        self.free_gdi();
    }
}

/// Borderless DPI-scaled Win32 `EDIT` child HWND overlay for inline item rename (`F2`),
/// address-bar text editing with `Tab` path autocomplete, and search input.
pub struct InlineEditOverlay {
    inner: Option<Rc<RefCell<OverlayInner>>>,
}

impl Default for InlineEditOverlay {
    fn default() -> Self {
        Self::new()
    }
}

impl InlineEditOverlay {
    pub fn new() -> Self {
        Self { inner: None }
    }

    pub fn is_open(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|rc| unsafe { IsWindow(Some(rc.borrow().edit_hwnd)).as_bool() })
    }

    pub fn hwnd(&self) -> Option<HWND> {
        self.inner.as_ref().map(|rc| rc.borrow().edit_hwnd)
    }

    pub fn mode(&self) -> Option<InlineEditMode> {
        self.inner.as_ref().map(|rc| rc.borrow().mode.clone())
    }

    pub fn set_rename_target(&mut self, next_target_idx: usize) {
        if let Some(rc) = &self.inner {
            let mut state = rc.borrow_mut();
            if let InlineEditMode::Rename {
                ref mut target_idx, ..
            } = state.mode
            {
                *target_idx = next_target_idx;
            }
        }
    }

    pub fn validation_error(&self) -> Option<String> {
        self.inner
            .as_ref()
            .and_then(|rc| rc.borrow().validation_error.clone())
    }

    pub fn rect_dip(&self) -> Option<Rect> {
        self.inner.as_ref().map(|rc| rc.borrow().rect_dip)
    }

    pub fn text(&self) -> String {
        match &self.inner {
            Some(rc) => read_hwnd_text(rc.borrow().edit_hwnd),
            None => String::new(),
        }
    }

    /// Pops the next queued [`InlineEditEvent`] produced by Enter/Esc/Tab/Focus loss.
    pub fn pop_event(&mut self) -> Option<InlineEditEvent> {
        self.inner
            .as_ref()
            .and_then(|rc| rc.borrow_mut().events.pop_front())
    }

    /// Opens the borderless Win32 `EDIT` child HWND over `rect_dip` on `parent`.
    pub fn open(
        &mut self,
        parent: HWND,
        rect_dip: Rect,
        dpi: u32,
        theme: ThemeTokens,
        mode: InlineEditMode,
        initial_text: &str,
    ) -> Result<(), String> {
        self.close();

        let hmodule = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
        let hinstance = HINSTANCE(hmodule.0);

        let dpi_safe = dpi.max(96);
        let (x, y, w, h) = dip_rect_to_px(rect_dip, dpi_safe);
        let edit_class = w!("EDIT");
        let wide_init = to_wide_null(OsStr::new(initial_text));
        let style = WS_CHILD | WS_VISIBLE | windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(ES_AUTOHSCROLL_STYLE);

        let edit_hwnd = unsafe {
            CreateWindowExW(
                Default::default(),
                edit_class,
                PCWSTR(wide_init.as_ptr()),
                style,
                x,
                y,
                w,
                h,
                Some(parent),
                None,
                Some(hinstance),
                None,
            )
        }
        .map_err(|e| format!("CreateWindowExW(EDIT) failed: {e}"))?;

        let bg_color = theme.address_pill;
        let bg_colorref = color_f_to_colorref(bg_color);
        let text_colorref = color_f_to_colorref(theme.text_primary);
        let bg_brush = unsafe { CreateSolidBrush(bg_colorref) };
        let font = create_dpi_edit_font(dpi_safe);

        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_SETFONT,
                Some(WPARAM(font.0 as usize)),
                Some(LPARAM(1)),
            );
        }

        let (sel_start, sel_end) = match &mode {
            InlineEditMode::Rename { is_dir, .. } => {
                compute_stem_selection_utf16(initial_text, *is_dir)
            }
            InlineEditMode::AddressBar => (0, u32::MAX),
            InlineEditMode::SearchBox => {
                let len = initial_text.encode_utf16().count() as u32;
                (len, len)
            }
        };
        set_hwnd_text_and_sel(edit_hwnd, initial_text, sel_start, sel_end);

        let inner = Rc::new(RefCell::new(OverlayInner {
            parent,
            edit_hwnd,
            orig_proc: None,
            mode,
            rect_dip,
            dpi: dpi_safe,
            theme,
            bg_brush,
            bg_colorref,
            text_colorref,
            font,
            validation_error: None,
            events: VecDeque::new(),
            autocomplete: Arc::new(AutocompleteShared::new()),
            hwnd_alive: Arc::new(AtomicBool::new(true)),
            in_ime_composition: false,
            closing: false,
        }));

        let raw_ptr = Rc::into_raw(Rc::clone(&inner));
        unsafe {
            SetWindowLongPtrW(edit_hwnd, GWLP_USERDATA, raw_ptr as isize);
            let prev = SetWindowLongPtrW(edit_hwnd, GWLP_WNDPROC, edit_subclass_proc as *const () as isize);
            inner.borrow_mut().orig_proc = std::mem::transmute::<isize, WNDPROC>(prev);
            let _ = SetFocus(Some(edit_hwnd));
        }

        self.inner = Some(inner);
        Ok(())
    }

    /// Repositions and rescales the `EDIT` control font on layout or DPI changes.
    pub fn reposition(&mut self, rect_dip: Rect, dpi: u32) {
        let Some(rc) = &self.inner else {
            return;
        };
        let dpi_safe = dpi.max(96);
        let (edit_hwnd, new_font, old_font) = {
            let mut state = rc.borrow_mut();
            state.rect_dip = rect_dip;
            let dpi_changed = state.dpi != dpi_safe;
            state.dpi = dpi_safe;
            if dpi_changed {
                let nf = create_dpi_edit_font(dpi_safe);
                let of = std::mem::replace(&mut state.font, nf);
                (state.edit_hwnd, Some(nf), Some(of))
            } else {
                (state.edit_hwnd, None, None)
            }
        };

        let (x, y, w, h) = dip_rect_to_px(rect_dip, dpi_safe);
        unsafe {
            let _ = SetWindowPos(
                edit_hwnd,
                None,
                x,
                y,
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }

        if let Some(nf) = new_font {
            unsafe {
                let _ = SendMessageW(
                    edit_hwnd,
                    WM_SETFONT,
                    Some(WPARAM(nf.0 as usize)),
                    Some(LPARAM(1)),
                );
            }
        }
        if let Some(of) = old_font {
            if !of.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(of.0));
                }
            }
        }
    }

    /// Updates cached Win32 GDI brush/colors when the system Light/Dark theme changes.
    pub fn apply_theme(&mut self, theme: ThemeTokens) {
        let Some(rc) = &self.inner else {
            return;
        };
        let edit_hwnd = {
            let mut state = rc.borrow_mut();
            state.theme = theme;
            state.bg_colorref = color_f_to_colorref(theme.address_pill);
            state.text_colorref = color_f_to_colorref(theme.text_primary);
            let new_brush = unsafe { CreateSolidBrush(state.bg_colorref) };
            let old_brush = std::mem::replace(&mut state.bg_brush, new_brush);
            if !old_brush.is_invalid() {
                unsafe {
                    let _ = DeleteObject(HGDIOBJ(old_brush.0));
                }
            }
            state.edit_hwnd
        };
        unsafe {
            let _ = InvalidateRect(Some(edit_hwnd), None, true);
        }
    }

    /// Handles `WM_CTLCOLOREDIT` and `WM_COMMAND` forwarded from the parent `WndProc`.
    pub fn handle_parent_message(
        &mut self,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        let rc = self.inner.as_ref()?;
        if msg == WM_CTLCOLOREDIT {
            let state = rc.borrow();
            if HWND(lparam.0 as *mut std::ffi::c_void) == state.edit_hwnd {
                let hdc = HDC(wparam.0 as *mut std::ffi::c_void);
                unsafe {
                    SetTextColor(hdc, state.text_colorref);
                    SetBkColor(hdc, state.bg_colorref);
                }
                return Some(LRESULT(state.bg_brush.0 as isize));
            }
        }

        if msg == WM_COMMAND {
            let edit_hwnd = rc.borrow().edit_hwnd;
            if HWND(lparam.0 as *mut std::ffi::c_void) == edit_hwnd {
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if code == EN_CHANGE {
                    let current = read_hwnd_text(edit_hwnd);
                    let mut invalidate_parent = None;
                    {
                        let mut state = rc.borrow_mut();
                        match state.mode {
                            InlineEditMode::Rename { .. } => {
                                if state.validation_error.is_some() {
                                    state.validation_error =
                                        validate_filename(&current).err().map(|e| e.to_string());
                                    invalidate_parent = Some(state.parent);
                                }
                            }
                            InlineEditMode::SearchBox => {
                                state.push_event(InlineEditEvent::SearchTextChanged(current));
                            }
                            InlineEditMode::AddressBar => {
                                state.invalidate_autocomplete();
                            }
                        }
                    }
                    if let Some(parent) = invalidate_parent {
                        unsafe {
                            let _ = InvalidateRect(Some(parent), None, false);
                        }
                    }
                }
            }
        }
        None
    }

    /// Queries the current UTF-16 selection `(start, end)` from the live `EDIT` HWND.
    pub fn selection_utf16(&self) -> Option<(u32, u32)> {
        let rc = self.inner.as_ref()?;
        let edit_hwnd = rc.borrow().edit_hwnd;
        let mut start: u32 = 0;
        let mut end: u32 = 0;
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                EM_GETSEL,
                Some(WPARAM((&mut start as *mut u32) as usize)),
                Some(LPARAM((&mut end as *mut u32) as isize)),
            );
        }
        Some((start, end))
    }

    /// Renders a Windows 11 Fluent validation banner below the active `EDIT` box when
    /// `validate_filename` rejects an illegal rename input.
    pub fn render_validation_tooltip(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
    ) {
        let Some(rc) = &self.inner else {
            return;
        };
        let state = rc.borrow();
        let Some(ref err) = state.validation_error else {
            return;
        };
        let tip_rect = Rect::new(
            state.rect_dip.x,
            state.rect_dip.bottom() + 4.0,
            state.rect_dip.width.max(320.0),
            32.0,
        );
        let bg = if theme.is_dark {
            argb_to_color_f(0xFF44_2726)
        } else {
            argb_to_color_f(0xFFFD_E7E9)
        };
        let border = argb_to_color_f(0xFFC4_2B1C);
        rt.fill_rounded_rect(tip_rect, 6.0, 6.0, bg);
        rt.draw_rounded_rect(tip_rect, 6.0, 6.0, border, 1.0);
        rt.draw_text(
            err,
            &graphics.text_small,
            tip_rect.inset(10.0, 2.0),
            theme.text_primary,
        );
    }

    /// Returns the current monotonic autocomplete generation token when the overlay is open.
    pub fn autocomplete_generation(&self) -> Option<u64> {
        self.inner.as_ref().and_then(|rc| {
            let state = rc.borrow();
            if state.closing {
                None
            } else {
                Some(state.autocomplete.current_generation())
            }
        })
    }

    /// Applies `completed` to the `EDIT` control only if the overlay is still open in
    /// `AddressBar` mode and `generation` matches the active autocomplete generation token.
    pub fn apply_autocomplete_if_current(&mut self, generation: u64, completed: &str) -> bool {
        let Some(rc) = &self.inner else {
            return false;
        };
        let apply_hwnd = {
            let state = rc.borrow();
            if state.closing
                || !matches!(state.mode, InlineEditMode::AddressBar)
                || state.autocomplete.current_generation() != generation
            {
                return false;
            }
            state.invalidate_autocomplete();
            state.edit_hwnd
        };
        apply_autocomplete_to_hwnd(apply_hwnd, completed);
        true
    }

    pub fn close(&mut self) {
        if let Some(rc) = self.inner.take() {
            let hwnd = {
                let mut state = rc.borrow_mut();
                state.closing = true;
                state.hwnd_alive.store(false, Ordering::Release);
                state.invalidate_autocomplete();
                state.edit_hwnd
            };
            if unsafe { IsWindow(Some(hwnd)).as_bool() } {
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
            }
        }
    }
}

impl Drop for InlineEditOverlay {
    fn drop(&mut self) {
        self.close();
    }
}

unsafe extern "system" fn edit_subclass_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let user_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<OverlayInner>;
    if user_ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let inner_rc = unsafe { &*user_ptr };
    let orig_proc = inner_rc.borrow().orig_proc;

    match msg {
        WM_IME_STARTCOMPOSITION => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.in_ime_composition = true;
            }
        }
        WM_IME_ENDCOMPOSITION => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.in_ime_composition = false;
            }
        }
        WM_KEYDOWN => {
            let in_ime = inner_rc.try_borrow().is_ok_and(|s| s.in_ime_composition);
            let vk = wparam.0 as u16;
            if in_ime && matches!(vk, x if x == VK_RETURN.0 || x == VK_ESCAPE.0 || x == VK_TAB.0) {
                return unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) };
            }
            if vk == VK_RETURN.0 {
                let text = read_hwnd_text(hwnd);
                let invalidate_parent = {
                    let mut state = inner_rc.borrow_mut();
                    state.invalidate_autocomplete();
                    let mode = state.mode.clone();
                    match mode {
                        InlineEditMode::Rename { target_idx, .. } => match validate_filename(&text) {
                            Ok(()) => {
                                state.validation_error = None;
                                state.push_event(InlineEditEvent::CommitRename {
                                    target_idx,
                                    new_name: text,
                                });
                                None
                            }
                            Err(err) => {
                                let msg_str = err.to_string();
                                state.validation_error = Some(msg_str.clone());
                                state.push_event(InlineEditEvent::ValidationFailed(msg_str));
                                Some(state.parent)
                            }
                        },
                        InlineEditMode::AddressBar => {
                            state.push_event(InlineEditEvent::CommitAddress(text));
                            None
                        }
                        InlineEditMode::SearchBox => {
                            state.push_event(InlineEditEvent::CommitSearch(text));
                            None
                        }
                    }
                };
                if let Some(parent) = invalidate_parent {
                    unsafe {
                        let _ = InvalidateRect(Some(parent), None, false);
                    }
                }
                return LRESULT(0);
            } else if vk == VK_ESCAPE.0 {
                let mut state = inner_rc.borrow_mut();
                state.invalidate_autocomplete();
                state.push_event(InlineEditEvent::Cancelled);
                return LRESULT(0);
            } else if vk == VK_TAB.0 {
                let task = {
                    let state = inner_rc.borrow();
                    if matches!(state.mode, InlineEditMode::AddressBar) && !state.closing {
                        let generation = state.autocomplete.bump_generation();
                        Some((
                            generation,
                            Arc::clone(&state.autocomplete),
                            Arc::clone(&state.hwnd_alive),
                        ))
                    } else {
                        None
                    }
                };
                if let Some((generation, shared, alive)) = task {
                    let current = read_hwnd_text(hwnd);
                    spawn_autocomplete_worker(hwnd, current, generation, shared, alive);
                    return LRESULT(0);
                }
            } else if vk == VK_BACK.0 || vk == VK_DELETE.0 {
                inner_rc.borrow().invalidate_autocomplete();
            }
        }
        WM_CHAR => {
            let in_ime = inner_rc.try_borrow().is_ok_and(|s| s.in_ime_composition);
            let ch = wparam.0 as u32;
            if !in_ime && (ch == b'\r' as u32 || ch == b'\n' as u32 || ch == 0x1B || ch == b'\t' as u32) {
                return LRESULT(0);
            }
            inner_rc.borrow().invalidate_autocomplete();
        }
        WM_PASTE | WM_CUT | WM_CLEAR => {
            inner_rc.borrow().invalidate_autocomplete();
        }
        WM_AUTOCOMPLETE_RESULT => {
            let msg_gen = wparam.0 as u64;
            let completed = {
                let state = inner_rc.borrow();
                if !state.closing && matches!(state.mode, InlineEditMode::AddressBar) {
                    let result = state.autocomplete.take_if_current(msg_gen);
                    if result.is_some() {
                        state.invalidate_autocomplete();
                    }
                    result
                } else {
                    None
                }
            };
            if let Some(text) = completed {
                apply_autocomplete_to_hwnd(hwnd, &text);
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS => {
            if let Ok(mut state) = inner_rc.try_borrow_mut() {
                state.invalidate_autocomplete();
                if !state.closing {
                    state.push_event(InlineEditEvent::Cancelled);
                }
            }
        }
        WM_NCDESTROY => {
            if let Ok(state) = inner_rc.try_borrow() {
                state.hwnd_alive.store(false, Ordering::Release);
                state.invalidate_autocomplete();
            }
            unsafe {
                if let Some(proc_fn) = orig_proc {
                    SetWindowLongPtrW(hwnd, GWLP_WNDPROC, proc_fn as usize as isize);
                }
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            let res = unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) };
            unsafe {
                drop(Rc::from_raw(user_ptr));
            }
            return res;
        }
        _ => {}
    }

    unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) }
}

/// Formats a [`Location`] as an editable address-bar string.
pub fn format_location_for_edit(loc: &crate::core::snapshot::Location) -> String {
    match loc {
        crate::core::snapshot::Location::Home => "Home".to_string(),
        crate::core::snapshot::Location::ThisPc => "This PC".to_string(),
        crate::core::snapshot::Location::RecycleBin => "Recycle Bin".to_string(),
        crate::core::snapshot::Location::Network => "Network".to_string(),
        crate::core::snapshot::Location::LanShare {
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
        crate::core::snapshot::Location::Path(p) => p.to_string_lossy().into_owned(),
    }
}

/// Parses an address-bar string into a [`Location`], supporting virtual names and existing/drive paths.
pub fn parse_address_input(raw: &str) -> Option<crate::core::snapshot::Location> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s
        .strip_prefix("lan://")
        .or_else(|| s.strip_prefix("LAN://"))
    {
        let mut parts = rest.trim_matches('/').splitn(3, '/');
        let addr = parts.next()?.trim();
        let share_id = parts.next()?.trim();
        if addr.is_empty() || share_id.is_empty() {
            return None;
        }
        let rel_path = parts.next().unwrap_or("").trim_matches('/').to_string();
        return Some(crate::core::snapshot::Location::LanShare {
            addr: addr.to_string(),
            host_name: addr.to_string(),
            share_id: share_id.to_string(),
            share_name: share_id.to_string(),
            rel_path,
        });
    }
    match s.to_ascii_lowercase().as_str() {
        "home" => Some(crate::core::snapshot::Location::Home),
        "this pc" => Some(crate::core::snapshot::Location::ThisPc),
        "recycle bin" => Some(crate::core::snapshot::Location::RecycleBin),
        "network" => Some(crate::core::snapshot::Location::Network),
        _ => {
            let mut p = PathBuf::from(s);
            if s.len() == 2 && s.as_bytes()[1] == b':' {
                p = PathBuf::from(format!("{s}\\"));
            }
            if Path::new(&p).is_absolute() {
                Some(crate::core::snapshot::Location::Path(p))
            } else {
                None
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::snapshot::{FilenameError, Location};
    use crate::shell::StaComGuard;
    use crate::ui::window::{ExplorerWindowHost, NoopWindowHandler, WindowConfig};

    #[test]
    fn test_inline_edit_stem_selection_and_validation() {
        assert_eq!(compute_stem_selection_utf16("report.pdf", false), (0, 6));
        assert_eq!(compute_stem_selection_utf16(".gitignore", false), (0, 10));
        assert_eq!(compute_stem_selection_utf16("my.folder", true), (0, 9));
        // Multi-byte UTF-8 vs UTF-16 code units ("é" is 2 UTF-8 bytes, 1 UTF-16 code unit).
        assert_eq!(compute_stem_selection_utf16("café.txt", false), (0, 4));

        assert!(validate_filename("valid_file.txt").is_ok());
        assert_eq!(
            validate_filename("bad:name.txt"),
            Err(FilenameError::IllegalChar(':'))
        );
        assert_eq!(
            validate_filename("CON.txt"),
            Err(FilenameError::ReservedName("CON".to_string()))
        );
    }

    #[test]
    fn test_inline_edit_address_autocomplete() {
        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("AlphaDir")).expect("mkdir");
        std::fs::create_dir(dir.path().join("AlphaTwo")).expect("mkdir");
        std::fs::write(dir.path().join("AlphaFile.txt"), b"x").expect("write");

        let partial = format!("{}\\alp", dir.path().display());
        let completed = autocomplete_path(&partial).expect("should autocomplete");
        assert!(
            completed.ends_with("AlphaDir\\"),
            "directories should sort first with trailing backslash, got {completed}"
        );

        assert_eq!(parse_address_input("This PC"), Some(Location::ThisPc));
        assert_eq!(
            parse_address_input("C:"),
            Some(Location::Path(PathBuf::from(r"C:\")))
        );
    }

    #[test]
    fn test_inline_edit_hwnd_lifecycle_and_reposition() {
        let _com = StaComGuard::init().expect("STA COM");
        let graphics = Rc::new(SharedGraphics::new().expect("SharedGraphics"));
        let host = ExplorerWindowHost::create(
            graphics,
            WindowConfig {
                visible: false,
                width_dip: 640.0,
                height_dip: 480.0,
                ..Default::default()
            },
            Box::new(NoopWindowHandler),
        )
        .expect("host");

        let mut overlay = InlineEditOverlay::new();
        overlay
            .open(
                host.hwnd(),
                Rect::new(24.0, 140.0, 220.0, 24.0),
                96,
                host.theme(),
                InlineEditMode::Rename {
                    target_idx: 3,
                    is_dir: false,
                },
                ".gitignore",
            )
            .expect("open dotfile rename");
        assert!(overlay.is_open());
        assert_eq!(overlay.text(), ".gitignore");
        assert_eq!(overlay.selection_utf16(), Some((0, 10)));

        overlay
            .open(
                host.hwnd(),
                Rect::new(24.0, 140.0, 220.0, 24.0),
                96,
                host.theme(),
                InlineEditMode::Rename {
                    target_idx: 4,
                    is_dir: false,
                },
                "report.pdf",
            )
            .expect("open normal file rename");
        assert_eq!(overlay.selection_utf16(), Some((0, 6)));

        overlay.reposition(Rect::new(40.0, 150.0, 240.0, 26.0), 144);
        assert_eq!(overlay.rect_dip(), Some(Rect::new(40.0, 150.0, 240.0, 26.0)));

        // Illegal rename on Enter emits ValidationFailed and stays open.
        let edit_hwnd = overlay.hwnd().expect("edit hwnd");
        set_hwnd_text_and_sel(edit_hwnd, "bad:name.txt", 0, 0);
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_RETURN.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        assert!(overlay.is_open());
        assert!(overlay.validation_error().is_some());
        assert!(matches!(
            overlay.pop_event(),
            Some(InlineEditEvent::ValidationFailed(_))
        ));

        // Valid rename on Enter emits CommitRename.
        set_hwnd_text_and_sel(edit_hwnd, "good_name.txt", 0, 0);
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_RETURN.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(
            overlay.pop_event(),
            Some(InlineEditEvent::CommitRename {
                target_idx: 4,
                new_name: "good_name.txt".to_string()
            })
        );

        // Escape emits Cancelled.
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_ESCAPE.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        assert_eq!(overlay.pop_event(), Some(InlineEditEvent::Cancelled));

        overlay.close();
        assert!(!overlay.is_open());
        unsafe {
            let _ = DestroyWindow(host.hwnd());
        }
    }

    #[test]
    fn test_inline_edit_async_autocomplete_generation_gating() {
        let _com = StaComGuard::init().expect("STA COM");
        let graphics = Rc::new(SharedGraphics::new().expect("SharedGraphics"));
        let host = ExplorerWindowHost::create(
            graphics,
            WindowConfig {
                visible: false,
                width_dip: 640.0,
                height_dip: 480.0,
                ..Default::default()
            },
            Box::new(NoopWindowHandler),
        )
        .expect("host");

        let mut overlay = InlineEditOverlay::new();
        overlay
            .open(
                host.hwnd(),
                Rect::new(24.0, 48.0, 320.0, 28.0),
                96,
                host.theme(),
                InlineEditMode::AddressBar,
                r"C:\temp\alp",
            )
            .expect("open address bar");

        let edit_hwnd = overlay.hwnd().expect("edit hwnd");
        let gen0 = overlay.autocomplete_generation().expect("gen0");

        // Wrong future generation must be rejected.
        assert!(!overlay.apply_autocomplete_if_current(gen0 + 99, r"C:\temp\Wrong\"));
        assert_eq!(overlay.text(), r"C:\temp\alp");

        // EN_CHANGE invalidates prior generation.
        let _ = overlay.handle_parent_message(
            WM_COMMAND,
            WPARAM((EN_CHANGE as usize) << 16),
            LPARAM(edit_hwnd.0 as isize),
        );
        let gen1 = overlay.autocomplete_generation().expect("gen1");
        assert!(gen1 > gen0);
        assert!(!overlay.apply_autocomplete_if_current(gen0, r"C:\temp\Stale\"));
        assert_eq!(overlay.text(), r"C:\temp\alp");

        // Current generation applies and places caret at end.
        assert!(overlay.apply_autocomplete_if_current(gen1, r"C:\temp\AlphaDir\"));
        assert_eq!(overlay.text(), r"C:\temp\AlphaDir\");
        let len_u16 = r"C:\temp\AlphaDir\".encode_utf16().count() as u32;
        assert_eq!(overlay.selection_utf16(), Some((len_u16, len_u16)));

        // Applying the same generation twice is rejected (consumed).
        assert!(!overlay.apply_autocomplete_if_current(gen1, r"C:\temp\Again\"));

        // Escape (cancel) invalidates active generation.
        let gen_before_esc = overlay.autocomplete_generation().expect("gen_before_esc");
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_ESCAPE.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        assert!(!overlay.apply_autocomplete_if_current(gen_before_esc, r"C:\temp\AfterEsc\"));

        // Closing overlay rejects any completion.
        overlay.close();
        assert!(!overlay.apply_autocomplete_if_current(gen_before_esc + 1, r"C:\temp\Closed\"));

        unsafe {
            let _ = DestroyWindow(host.hwnd());
        }
    }

    #[test]
    fn test_inline_edit_tab_async_worker_posts_completion_and_rejects_stale() {
        use std::time::{Duration, Instant};
        use windows::Win32::UI::WindowsAndMessaging::{
            DispatchMessageW, PeekMessageW, TranslateMessage, MSG, PM_REMOVE,
        };

        let dir = tempfile::tempdir().expect("tempdir");
        std::fs::create_dir(dir.path().join("AlphaDir")).expect("mkdir");

        let _com = StaComGuard::init().expect("STA COM");
        let graphics = Rc::new(SharedGraphics::new().expect("SharedGraphics"));
        let host = ExplorerWindowHost::create(
            graphics,
            WindowConfig {
                visible: false,
                width_dip: 640.0,
                height_dip: 480.0,
                ..Default::default()
            },
            Box::new(NoopWindowHandler),
        )
        .expect("host");

        let partial = format!("{}\\alp", dir.path().display());
        let mut overlay = InlineEditOverlay::new();
        overlay
            .open(
                host.hwnd(),
                Rect::new(24.0, 48.0, 320.0, 28.0),
                96,
                host.theme(),
                InlineEditMode::AddressBar,
                &partial,
            )
            .expect("open address bar");

        let edit_hwnd = overlay.hwnd().expect("edit hwnd");

        // Trigger Tab: returns immediately and dispatches worker thread.
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_TAB.0 as usize)),
                Some(LPARAM(0)),
            );
        }

        // Pump UI messages until worker posts WM_AUTOCOMPLETE_RESULT back to edit_hwnd.
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut msg = MSG::default();
        while Instant::now() < deadline {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            if overlay.text().ends_with("AlphaDir\\") {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            overlay.text().ends_with("AlphaDir\\"),
            "async Tab autocomplete should complete via PostMessageW, got {:?}",
            overlay.text()
        );

        // Now verify stale worker completion is rejected if user edits before message arrives.
        set_hwnd_text_and_sel(edit_hwnd, &partial, 0, 0);
        unsafe {
            let _ = SendMessageW(
                edit_hwnd,
                WM_KEYDOWN,
                Some(WPARAM(VK_TAB.0 as usize)),
                Some(LPARAM(0)),
            );
        }
        set_hwnd_text_and_sel(edit_hwnd, r"C:\UserTyped", 0, 0);
        let _ = overlay.handle_parent_message(
            WM_COMMAND,
            WPARAM((EN_CHANGE as usize) << 16),
            LPARAM(edit_hwnd.0 as isize),
        );

        let settle_until = Instant::now() + Duration::from_millis(120);
        while Instant::now() < settle_until {
            while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE) }.as_bool() {
                unsafe {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(
            overlay.text(),
            r"C:\UserTyped",
            "stale async autocomplete completion must not overwrite newer user text"
        );

        overlay.close();
        unsafe {
            let _ = DestroyWindow(host.hwnd());
        }
    }

    #[test]
    fn test_inline_edit_ime_composition_and_alive_flag() {
        let _com = crate::shell::StaComGuard::init().expect("STA COM");
        let graphics = std::rc::Rc::new(crate::ui::renderer::SharedGraphics::new().expect("graphics"));
        let host = crate::ui::window::ExplorerWindowHost::create(
            graphics,
            crate::ui::window::WindowConfig {
                title: "IME Test".to_string(),
                visible: false,
                ..Default::default()
            },
            Box::new(crate::ui::window::NoopWindowHandler),
        )
        .expect("host");

        let mut overlay = InlineEditOverlay::new();
        overlay
            .open(
                host.hwnd(),
                Rect::new(20.0, 20.0, 240.0, 26.0),
                96,
                host.theme(),
                InlineEditMode::Rename {
                    target_idx: 0,
                    is_dir: false,
                },
                "test.txt",
            )
            .expect("open rename");

        let edit_hwnd = overlay.hwnd().expect("edit hwnd");
        let alive_ref = Arc::clone(&overlay.inner.as_ref().unwrap().borrow().hwnd_alive);
        assert!(alive_ref.load(Ordering::Acquire));

        unsafe {
            let _ = SendMessageW(edit_hwnd, WM_IME_STARTCOMPOSITION, Some(WPARAM(0)), Some(LPARAM(0)));
            let _ = SendMessageW(edit_hwnd, WM_KEYDOWN, Some(WPARAM(VK_RETURN.0 as usize)), Some(LPARAM(0)));
            let _ = SendMessageW(edit_hwnd, WM_KEYDOWN, Some(WPARAM(VK_ESCAPE.0 as usize)), Some(LPARAM(0)));
        }
        assert!(
            overlay.pop_event().is_none(),
            "Enter/Esc during IME composition must not emit Commit/Cancel"
        );

        unsafe {
            let _ = SendMessageW(edit_hwnd, WM_IME_ENDCOMPOSITION, Some(WPARAM(0)), Some(LPARAM(0)));
            let _ = SendMessageW(edit_hwnd, WM_KEYDOWN, Some(WPARAM(VK_ESCAPE.0 as usize)), Some(LPARAM(0)));
        }
        assert_eq!(overlay.pop_event(), Some(InlineEditEvent::Cancelled));

        overlay.close();
        assert!(!alive_ref.load(Ordering::Acquire));
        unsafe {
            let _ = DestroyWindow(host.hwnd());
        }
    }
}
