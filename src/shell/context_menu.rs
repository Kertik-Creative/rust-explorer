use std::cell::RefCell;
use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::{Interface, PCSTR, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_SHIFT};
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    BHID_SFUIObject, IContextMenu, IContextMenu2, IContextMenu3, IShellItemArray,
    SHCreateShellItemArrayFromIDLists, SHParseDisplayName, CMF_EXPLORE, CMF_EXTENDEDVERBS,
    CMF_NORMAL, CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, SEE_MASK_UNICODE,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreatePopupMenu, DestroyMenu, TrackPopupMenuEx, HMENU, SW_SHOWNORMAL, TPM_RETURNCMD,
    TPM_RIGHTBUTTON, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR,
};

use crate::core::snapshot::Location;
use crate::shell::{ensure_filesystem_path, location_filesystem_path, to_wide_null};

struct PidlGuard(*mut ITEMIDLIST);

impl Drop for PidlGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0.cast::<c_void>())) };
        }
    }
}

struct MenuGuard(HMENU);

impl Drop for MenuGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DestroyMenu(self.0);
            }
        }
    }
}

struct ActiveMenuReset<'a>(&'a ContextMenuHost);

impl Drop for ActiveMenuReset<'_> {
    fn drop(&mut self) {
        let mut active = self.0.active.borrow_mut();
        active.cm2 = None;
        active.cm3 = None;
    }
}

#[derive(Default)]
struct ActiveMenu {
    cm2: Option<IContextMenu2>,
    cm3: Option<IContextMenu3>,
}

/// Hosts native Windows Shell `IContextMenu` / `IContextMenu2` / `IContextMenu3` popups for
/// filesystem items, forwarding owner-draw and submenu messages during `TrackPopupMenuEx`.
#[derive(Default)]
pub struct ContextMenuHost {
    active: RefCell<ActiveMenu>,
}

impl ContextMenuHost {
    pub fn new() -> Self {
        Self::default()
    }

    /// Guards virtual locations (`Home`, `ThisPc`, `RecycleBin`) before opening a path context menu.
    pub fn popup_for_location(
        &self,
        hwnd: HWND,
        location: &Location,
        paths: &[PathBuf],
        screen_pt: POINT,
    ) -> Result<(), String> {
        location_filesystem_path(location)?;
        self.popup_for_paths(hwnd, paths, screen_pt)
    }

    /// Displays the Windows Shell context menu for `paths` at `screen_pt` and invokes the selected verb.
    pub fn popup_for_paths(
        &self,
        hwnd: HWND,
        paths: &[PathBuf],
        screen_pt: POINT,
    ) -> Result<(), String> {
        if paths.is_empty() {
            return Err("Cannot open context menu for an empty path list.".to_string());
        }
        for path in paths {
            ensure_filesystem_path(path)?;
        }

        let mut pidl_guards = Vec::with_capacity(paths.len());
        let mut raw_pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
        for path in paths {
            let wide = to_wide_null(path.as_os_str());
            let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            unsafe { SHParseDisplayName(PCWSTR(wide.as_ptr()), None, &mut pidl, 0, None) }
                .map_err(|e| format!("SHParseDisplayName({}) failed: {e}", path.display()))?;
            if pidl.is_null() {
                return Err(format!("SHParseDisplayName({}) returned null PIDL.", path.display()));
            }
            raw_pidls.push(pidl.cast_const());
            pidl_guards.push(PidlGuard(pidl));
        }

        let item_array: IShellItemArray =
            unsafe { SHCreateShellItemArrayFromIDLists(&raw_pidls) }
                .map_err(|e| format!("SHCreateShellItemArrayFromIDLists failed: {e}"))?;

        let cm: IContextMenu = unsafe { item_array.BindToHandler(None, &BHID_SFUIObject) }
            .map_err(|e| format!("BindToHandler(IContextMenu) failed: {e}"))?;

        let hmenu = unsafe { CreatePopupMenu() }
            .map_err(|e| format!("CreatePopupMenu failed: {e}"))?;
        let _menu_guard = MenuGuard(hmenu);

        let mut cmf = CMF_NORMAL | CMF_EXPLORE;
        if unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0 {
            cmf |= CMF_EXTENDEDVERBS;
        }

        const ID_CMD_FIRST: u32 = 1;
        const ID_CMD_LAST: u32 = 0x7FFF;

        unsafe { cm.QueryContextMenu(hmenu, 0, ID_CMD_FIRST, ID_CMD_LAST, cmf) }
            .ok()
            .map_err(|e| format!("IContextMenu::QueryContextMenu failed: {e}"))?;

        {
            let mut active = self.active.borrow_mut();
            active.cm3 = cm.cast::<IContextMenu3>().ok();
            active.cm2 = cm.cast::<IContextMenu2>().ok();
        }

        let cmd = {
            let _reset = ActiveMenuReset(self);
            unsafe {
                TrackPopupMenuEx(
                    hmenu,
                    (TPM_RETURNCMD | TPM_RIGHTBUTTON).0,
                    screen_pt.x,
                    screen_pt.y,
                    hwnd,
                    None,
                )
            }
        };

        if cmd.0 > 0 {
            let offset = (cmd.0 as u32).saturating_sub(ID_CMD_FIRST) as usize;
            let info = CMINVOKECOMMANDINFOEX {
                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                hwnd,
                lpVerb: PCSTR(offset as *const u8),
                lpVerbW: PCWSTR(offset as *const u16),
                nShow: SW_SHOWNORMAL.0,
                ptInvoke: screen_pt,
                ..Default::default()
            };
            unsafe { cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO) }
                .map_err(|e| format!("IContextMenu::InvokeCommand failed: {e}"))?;
        }

        Ok(())
    }

    /// Forwards menu lifecycle/owner-draw messages (`WM_INITMENUPOPUP`, `WM_DRAWITEM`,
    /// `WM_MEASUREITEM`, `WM_MENUCHAR`) to the active `IContextMenu3`/`IContextMenu2` instance.
    pub fn handle_menu_message(
        &self,
        _hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<LRESULT> {
        if !matches!(
            msg,
            WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR
        ) {
            return None;
        }

        let (cm3, cm2) = {
            let active = self.active.borrow();
            (active.cm3.clone(), active.cm2.clone())
        };

        if let Some(cm3) = cm3 {
            let mut result = LRESULT(0);
            if unsafe { cm3.HandleMenuMsg2(msg, wparam, lparam, Some(&mut result)) }.is_ok() {
                return Some(result);
            }
        }
        if let Some(cm2) = cm2 {
            if msg != WM_MENUCHAR && unsafe { cm2.HandleMenuMsg(msg, wparam, lparam) }.is_ok() {
                return Some(LRESULT(0));
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_context_menu_rejects_virtual_locations() {
        let host = ContextMenuHost::new();
        let pt = POINT { x: 0, y: 0 };
        let err_home = host
            .popup_for_location(HWND::default(), &Location::Home, &[], pt)
            .unwrap_err();
        assert!(err_home.contains("Home"));

        let err_thispc = host
            .popup_for_location(HWND::default(), &Location::ThisPc, &[], pt)
            .unwrap_err();
        assert!(err_thispc.contains("This PC"));

        let err_empty = host.popup_for_paths(HWND::default(), &[], pt).unwrap_err();
        assert!(err_empty.contains("empty"));
    }

    #[test]
    fn test_context_menu_host_allows_shared_ref_for_reentrant_wndproc() {
        use std::rc::Rc;
        use windows::core::{implement, HRESULT, PSTR};
        use windows::Win32::Foundation::E_NOTIMPL;
        use windows::Win32::UI::Shell::{IContextMenu2_Impl, IContextMenu3_Impl, IContextMenu_Impl};

        #[implement(IContextMenu3)]
        struct MockReentrantMenu {
            host: Rc<ContextMenuHost>,
        }

        impl IContextMenu_Impl for MockReentrantMenu_Impl {
            fn QueryContextMenu(
                &self,
                _hmenu: HMENU,
                _indexmenu: u32,
                _idcmdfirst: u32,
                _idcmdlast: u32,
                _uflags: u32,
            ) -> HRESULT {
                E_NOTIMPL
            }

            fn InvokeCommand(&self, _pici: *const CMINVOKECOMMANDINFO) -> windows::core::Result<()> {
                Err(E_NOTIMPL.into())
            }

            fn GetCommandString(
                &self,
                _idcmd: usize,
                _utype: u32,
                _preserved: *const u32,
                _pszname: PSTR,
                _cchmax: u32,
            ) -> windows::core::Result<()> {
                Err(E_NOTIMPL.into())
            }
        }

        impl IContextMenu2_Impl for MockReentrantMenu_Impl {
            fn HandleMenuMsg(
                &self,
                _umsg: u32,
                _wparam: WPARAM,
                _lparam: LPARAM,
            ) -> windows::core::Result<()> {
                Ok(())
            }
        }

        impl IContextMenu3_Impl for MockReentrantMenu_Impl {
            fn HandleMenuMsg2(
                &self,
                umsg: u32,
                _wparam: WPARAM,
                _lparam: LPARAM,
                presult: *mut LRESULT,
            ) -> windows::core::Result<()> {
                assert!(
                    self.host.active.try_borrow_mut().is_ok(),
                    "RefCell borrow must not be held across COM HandleMenuMsg2"
                );
                if umsg == WM_INITMENUPOPUP {
                    let nested = self.host.handle_menu_message(
                        HWND::default(),
                        WM_MENUCHAR,
                        WPARAM(1),
                        LPARAM(2),
                    );
                    assert_eq!(nested, Some(LRESULT(77)));
                    if !presult.is_null() {
                        unsafe { *presult = LRESULT(99) };
                    }
                    Ok(())
                } else if umsg == WM_MENUCHAR {
                    if !presult.is_null() {
                        unsafe { *presult = LRESULT(77) };
                    }
                    Ok(())
                } else {
                    Err(E_NOTIMPL.into())
                }
            }
        }

        let host = Rc::new(ContextMenuHost::new());
        let pt = POINT { x: 0, y: 0 };
        assert!(host
            .popup_for_location(HWND::default(), &Location::Home, &[], pt)
            .is_err());
        assert!(host.popup_for_paths(HWND::default(), &[], pt).is_err());
        assert_eq!(
            host.handle_menu_message(HWND::default(), WM_INITMENUPOPUP, WPARAM(0), LPARAM(0)),
            None
        );

        let cm3: IContextMenu3 = MockReentrantMenu {
            host: Rc::clone(&host),
        }
        .into();
        {
            let mut active = host.active.borrow_mut();
            active.cm3 = Some(cm3);
        }

        let res = {
            let _reset = ActiveMenuReset(&host);
            host.handle_menu_message(HWND::default(), WM_INITMENUPOPUP, WPARAM(0), LPARAM(0))
        };
        assert_eq!(res, Some(LRESULT(99)));
        assert!(host.active.borrow().cm3.is_none());
        assert!(host.active.borrow().cm2.is_none());
    }
}
