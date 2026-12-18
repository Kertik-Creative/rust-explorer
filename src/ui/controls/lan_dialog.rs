use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStringExt;
use std::rc::Rc;
use std::sync::OnceLock;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE, DWMWA_WINDOW_CORNER_PREFERENCE,
    DWMWCP_ROUND, DWM_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{
    CreateFontW, DeleteObject, GetStockObject, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HFONT, WHITE_BRUSH,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus, VK_ESCAPE, VK_RETURN};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, GetWindowRect, GetWindowTextLengthW, GetWindowTextW, LoadCursorW,
    MessageBoxW, PostQuitMessage, RegisterClassExW, SendMessageW, SetForegroundWindow,
    SetWindowLongPtrW, ShowWindow, TranslateMessage, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW,
    CS_VREDRAW, ES_AUTOHSCROLL, ES_PASSWORD, GWLP_USERDATA, HMENU, IDC_ARROW, IDYES, MB_ICONERROR,
    MB_ICONINFORMATION, MB_OK, MB_YESNO, MSG, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CREATE,
    WM_KEYDOWN, WM_NCCREATE, WM_NCDESTROY, WM_SETFONT, WNDCLASSEXW, WS_BORDER, WS_CAPTION,
    WS_CHILD, WS_EX_DLGMODALFRAME, WS_POPUP, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows_core::BOOL;

use crate::shell::to_wide_null;

const DIALOG_CLASS_NAME: PCWSTR = w!("RustExplorerLanPromptDialog");
const ID_EDIT: usize = 1001;
const ID_OK: usize = 1;
const ID_CANCEL: usize = 2;

struct DialogState {
    edit_hwnd: HWND,
    font: HFONT,
    accepted: bool,
    result_text: Option<String>,
    closed: bool,
}

fn register_dialog_class() -> Result<HINSTANCE, String> {
    static CLASS: OnceLock<Result<usize, String>> = OnceLock::new();
    let res = CLASS.get_or_init(|| {
        let hmod = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW failed: {e}"))?;
        let hinst = HINSTANCE(hmod.0);
        let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }
            .map_err(|e| format!("LoadCursorW failed: {e}"))?;
        let bg = HBRUSH(unsafe { GetStockObject(WHITE_BRUSH) }.0);
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(dialog_wnd_proc),
            hInstance: hinst,
            hCursor: cursor,
            hbrBackground: bg,
            lpszClassName: DIALOG_CLASS_NAME,
            ..Default::default()
        };
        if unsafe { RegisterClassExW(&wc) } == 0 {
            return Err("RegisterClassExW(LanPromptDialog) failed".to_string());
        }
        Ok(hinst.0 as usize)
    });
    match res {
        Ok(raw) => Ok(HINSTANCE(*raw as *mut std::ffi::c_void)),
        Err(e) => Err(e.clone()),
    }
}

unsafe extern "system" fn dialog_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_NCCREATE {
        let cs = unsafe { &*(lparam.0 as *const windows::Win32::UI::WindowsAndMessaging::CREATESTRUCTW) };
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
        }
        return LRESULT(1);
    }

    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const RefCell<DialogState>;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state_rc = unsafe { Rc::from_raw(ptr) };
    let keep_rc = Rc::clone(&state_rc);
    std::mem::forget(state_rc);

    match msg {
        WM_CREATE => LRESULT(0),
        WM_COMMAND => {
            let cmd_id = wparam.0 & 0xFFFF;
            if cmd_id == ID_OK {
                if let Ok(mut st) = keep_rc.try_borrow_mut() {
                    let edit = st.edit_hwnd;
                    st.accepted = true;
                    st.result_text = Some(read_edit_text(edit));
                    st.closed = true;
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            } else if cmd_id == ID_CANCEL {
                if let Ok(mut st) = keep_rc.try_borrow_mut() {
                    st.accepted = false;
                    st.result_text = None;
                    st.closed = true;
                }
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
        }
        WM_CLOSE => {
            if let Ok(mut st) = keep_rc.try_borrow_mut() {
                st.accepted = false;
                st.result_text = None;
                st.closed = true;
            }
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            if let Ok(mut st) = keep_rc.try_borrow_mut() {
                if !st.font.0.is_null() {
                    unsafe {
                        let _ = DeleteObject(st.font.into());
                    }
                    st.font = HFONT::default();
                }
                st.closed = true;
            }
            unsafe {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Rc::from_raw(ptr));
                PostQuitMessage(0);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn read_edit_text(hwnd: HWND) -> String {
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let mut buf = vec![0u16; (len as usize) + 1];
    let copied = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if copied <= 0 {
        return String::new();
    }
    std::ffi::OsString::from_wide(&buf[..copied as usize])
        .to_string_lossy()
        .into_owned()
}

/// Displays a centered Win32 modal text-prompt dialog owned by `parent` and returns the trimmed
/// input when confirmed with OK/Enter, or `None` when cancelled with Cancel/Escape.
pub fn prompt_text_dialog(
    parent: HWND,
    title: &str,
    prompt: &str,
    initial: &str,
    masked: bool,
) -> Option<String> {
    let hinst = register_dialog_class().ok()?;
    let width = 440i32;
    let height = 185i32;

    let mut parent_rc = RECT::default();
    let (x, y) = if !parent.is_invalid() && unsafe { GetWindowRect(parent, &mut parent_rc) }.is_ok() {
        let px = parent_rc.left + ((parent_rc.right - parent_rc.left) - width) / 2;
        let py = parent_rc.top + ((parent_rc.bottom - parent_rc.top) - height) / 2;
        (px.max(40), py.max(40))
    } else {
        (240, 200)
    };

    let state = Rc::new(RefCell::new(DialogState {
        edit_hwnd: HWND::default(),
        font: HFONT::default(),
        accepted: false,
        result_text: None,
        closed: false,
    }));
    let raw_ptr = Rc::into_raw(Rc::clone(&state));

    let title_w = to_wide_null(OsStr::new(title));
    let hwnd = match unsafe {
        CreateWindowExW(
            WS_EX_DLGMODALFRAME,
            DIALOG_CLASS_NAME,
            PCWSTR(title_w.as_ptr()),
            WS_POPUP | WS_CAPTION | WS_SYSMENU,
            x,
            y,
            width,
            height,
            if parent.is_invalid() { None } else { Some(parent) },
            None,
            Some(hinst),
            Some(raw_ptr.cast()),
        )
    } {
        Ok(h) => h,
        Err(_) => {
            unsafe {
                drop(Rc::from_raw(raw_ptr));
            }
            return None;
        }
    };

    unsafe {
        let corners: DWM_WINDOW_CORNER_PREFERENCE = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            (&corners as *const DWM_WINDOW_CORNER_PREFERENCE).cast(),
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        );
        let dark = BOOL::from(false);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            (&dark as *const BOOL).cast(),
            std::mem::size_of::<BOOL>() as u32,
        );
    }

    let font_face = to_wide_null(OsStr::new("Segoe UI"));
    let font = unsafe {
        CreateFontW(
            -14,
            0,
            0,
            0,
            400,
            0,
            0,
            0,
            FONT_CHARSET(1),
            FONT_OUTPUT_PRECISION(0),
            FONT_CLIP_PRECISION(0),
            FONT_QUALITY(5),
            0,
            PCWSTR(font_face.as_ptr()),
        )
    };

    let prompt_w = to_wide_null(OsStr::new(prompt));
    let static_hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("STATIC"),
            PCWSTR(prompt_w.as_ptr()),
            WS_CHILD | WS_VISIBLE,
            18,
            16,
            390,
            36,
            Some(hwnd),
            None,
            Some(hinst),
            None,
        )
    }
    .ok();

    let mut edit_style = WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP;
    edit_style.0 |= ES_AUTOHSCROLL as u32;
    if masked {
        edit_style.0 |= ES_PASSWORD as u32;
    }
    let init_w = to_wide_null(OsStr::new(initial));
    let edit_hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("EDIT"),
            PCWSTR(init_w.as_ptr()),
            edit_style,
            18,
            58,
            390,
            26,
            Some(hwnd),
            Some(HMENU(ID_EDIT as *mut std::ffi::c_void)),
            Some(hinst),
            None,
        )
    }
    .ok();

    let ok_style = windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0 | BS_DEFPUSHBUTTON as u32,
    );
    let ok_hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("OK"),
            ok_style,
            234,
            102,
            82,
            30,
            Some(hwnd),
            Some(HMENU(ID_OK as *mut std::ffi::c_void)),
            Some(hinst),
            None,
        )
    }
    .ok();

    let cancel_style = windows::Win32::UI::WindowsAndMessaging::WINDOW_STYLE(
        (WS_CHILD | WS_VISIBLE | WS_TABSTOP).0 | BS_PUSHBUTTON as u32,
    );
    let cancel_hwnd = unsafe {
        CreateWindowExW(
            Default::default(),
            w!("BUTTON"),
            w!("Cancel"),
            cancel_style,
            326,
            102,
            82,
            30,
            Some(hwnd),
            Some(HMENU(ID_CANCEL as *mut std::ffi::c_void)),
            Some(hinst),
            None,
        )
    }
    .ok();

    for ctl in [static_hwnd, edit_hwnd, ok_hwnd, cancel_hwnd]
        .into_iter()
        .flatten()
    {
        unsafe {
            let _ = SendMessageW(ctl, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
        }
    }

    if let Ok(mut st) = state.try_borrow_mut() {
        st.edit_hwnd = edit_hwnd.unwrap_or_default();
        st.font = font;
    }

    let parent_was_enabled = if !parent.is_invalid() {
        unsafe { EnableWindow(parent, false).as_bool() }
    } else {
        false
    };
    let _ = parent_was_enabled;

    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        if let Some(eh) = edit_hwnd {
            let _ = SetFocus(Some(eh));
        }
    }

    let mut msg = MSG::default();
    while unsafe { GetMessageW(&mut msg, None, 0, 0) }.as_bool() {
        if msg.message == WM_KEYDOWN {
            if msg.wParam.0 == VK_RETURN.0 as usize {
                unsafe {
                    let _ = SendMessageW(
                        hwnd,
                        WM_COMMAND,
                        Some(WPARAM(ID_OK)),
                        Some(LPARAM(0)),
                    );
                }
                continue;
            } else if msg.wParam.0 == VK_ESCAPE.0 as usize {
                unsafe {
                    let _ = SendMessageW(
                        hwnd,
                        WM_COMMAND,
                        Some(WPARAM(ID_CANCEL)),
                        Some(LPARAM(0)),
                    );
                }
                continue;
            }
        }
        unsafe {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    if !parent.is_invalid() {
        unsafe {
            let _ = EnableWindow(parent, true);
            let _ = SetForegroundWindow(parent);
        }
    }

    let st = state.borrow();
    if st.accepted {
        st.result_text.clone()
    } else {
        None
    }
}

/// Shows a modal Yes/No confirmation dialog anchored to `parent`.
pub fn confirm_yes_no(parent: HWND, title: &str, message: &str) -> bool {
    let title_w = to_wide_null(OsStr::new(title));
    let message_w = to_wide_null(OsStr::new(message));
    let owner = if parent.is_invalid() {
        None
    } else {
        Some(parent)
    };
    let result = unsafe {
        MessageBoxW(
            owner,
            PCWSTR(message_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            MB_YESNO | MB_ICONINFORMATION,
        )
    };
    result == IDYES
}

/// Shows a modal OK informational or error dialog anchored to `parent`.
pub fn show_info_dialog(parent: HWND, title: &str, message: &str, is_error: bool) {
    let title_w = to_wide_null(OsStr::new(title));
    let message_w = to_wide_null(OsStr::new(message));
    let owner = if parent.is_invalid() {
        None
    } else {
        Some(parent)
    };
    let flags = MB_OK | if is_error {
        MB_ICONERROR
    } else {
        MB_ICONINFORMATION
    };
    unsafe {
        let _ = MessageBoxW(
            owner,
            PCWSTR(message_w.as_ptr()),
            PCWSTR(title_w.as_ptr()),
            flags,
        );
    }
}
