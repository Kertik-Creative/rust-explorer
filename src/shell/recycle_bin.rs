use std::ffi::c_void;

use windows::core::{s, w, BSTR, GUID, PCSTR, PCWSTR};
use windows::Win32::Foundation::{FILETIME, HWND, PROPERTYKEY, SYSTEMTIME, S_OK};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemServices::{SFGAO_FOLDER, SFGAO_STREAM};
use windows::Win32::System::Time::SystemTimeToFileTime;
use windows::Win32::System::Variant::VariantTimeToSystemTime;
use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
use windows::Win32::UI::Shell::{
    FOLDERID_RecycleBinFolder, IContextMenu, IEnumIDList, IShellFolder, IShellFolder2,
    ILGetSize, KF_FLAG_DEFAULT, SHCONTF_FOLDERS, SHCONTF_INCLUDEHIDDEN, SHCONTF_NONFOLDERS,
    SHEmptyRecycleBinW, SHGetDesktopFolder, SHGetKnownFolderIDList, SHQueryRecycleBinW,
    SHQUERYRBINFO, CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, SEE_MASK_UNICODE,
    SHGDN_NORMAL, StrRetToBufW,
};
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, HMENU, SW_SHOWNORMAL};

use crate::shell::StaComGuard;

// PSGUID_DISPLACED: {9B174B33-40FF-11D2-A27E-00C04FC30871}
const PSGUID_DISPLACED: GUID = GUID::from_u128(0x9B174B33_40FF_11D2_A27E_00C04FC30871);
const PID_DISPLACED_FROM: u32 = 2;
const PID_DISPLACED_DATE: u32 = 3;

// FMTID_Storage: {B725F130-47EF-101A-A5F1-02608C9EEBAC}
const FMTID_STORAGE: GUID = GUID::from_u128(0xB725F130_47EF_101A_A5F1_02608C9EEBAC);
const PID_STG_SIZE: u32 = 12;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecycleItem {
    pub name: String,
    pub original_location: String,
    pub date_deleted_ft: u64,
    pub size: u64,
    pub is_dir: bool,
    pub pidl_bytes: Vec<u8>,
}

struct CoTaskPidlGuard(*mut ITEMIDLIST);

impl Drop for CoTaskPidlGuard {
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

fn strret_to_string(folder: &IShellFolder2, pidl: *const ITEMIDLIST) -> String {
    let mut strret = STRRET::default();
    if unsafe { folder.GetDisplayNameOf(pidl, SHGDN_NORMAL, &mut strret) }.is_err() {
        return String::new();
    }
    let mut buf = [0u16; 1024];
    if unsafe { StrRetToBufW(&mut strret, Some(pidl), &mut buf) }.is_err() {
        return String::new();
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn ole_date_to_filetime(ole_date: f64) -> u64 {
    let mut st = SYSTEMTIME::default();
    if unsafe { VariantTimeToSystemTime(ole_date, &mut st) } == 0 {
        return 0;
    }
    let mut ft = FILETIME::default();
    if unsafe { SystemTimeToFileTime(&st, &mut ft) }.is_err() {
        return 0;
    }
    ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
}

fn open_recycle_bin_folder() -> Option<IShellFolder2> {
    let desktop: IShellFolder = unsafe { SHGetDesktopFolder() }.ok()?;
    let rb_pidl = unsafe {
        SHGetKnownFolderIDList(&FOLDERID_RecycleBinFolder, KF_FLAG_DEFAULT.0 as u32, None)
    }
    .ok()?;
    let _rb_guard = CoTaskPidlGuard(rb_pidl);
    unsafe { desktop.BindToObject(rb_pidl.cast_const(), None) }.ok()
}

/// Enumerates all items currently in the Windows Recycle Bin using `FOLDERID_RecycleBinFolder`.
pub fn enumerate_recycle_bin() -> Vec<RecycleItem> {
    let Ok(_com) = StaComGuard::init() else {
        return Vec::new();
    };
    let Some(recycle_folder) = open_recycle_bin_folder() else {
        return Vec::new();
    };

    let flags = (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0) as u32;
    let mut enum_opt: Option<IEnumIDList> = None;
    let enum_hr = unsafe { recycle_folder.EnumObjects(HWND::default(), flags, &mut enum_opt) };
    if enum_hr.is_err() {
        return Vec::new();
    }
    let Some(enum_list) = enum_opt else {
        return Vec::new();
    };

    let scid_orig = PROPERTYKEY {
        fmtid: PSGUID_DISPLACED,
        pid: PID_DISPLACED_FROM,
    };
    let scid_date = PROPERTYKEY {
        fmtid: PSGUID_DISPLACED,
        pid: PID_DISPLACED_DATE,
    };
    let scid_size = PROPERTYKEY {
        fmtid: FMTID_STORAGE,
        pid: PID_STG_SIZE,
    };

    let mut items = Vec::new();
    loop {
        let mut raw_pidls: [*mut ITEMIDLIST; 1] = [std::ptr::null_mut()];
        let mut fetched = 0u32;
        let hr = unsafe { enum_list.Next(&mut raw_pidls, Some(&mut fetched)) };
        if hr != S_OK || fetched == 0 || raw_pidls[0].is_null() {
            break;
        }
        let child_guard = CoTaskPidlGuard(raw_pidls[0]);
        let child_pidl = child_guard.0.cast_const();

        let pidl_size = unsafe { ILGetSize(Some(child_pidl)) } as usize;
        if pidl_size == 0 {
            continue;
        }
        let pidl_bytes =
            unsafe { std::slice::from_raw_parts(child_pidl.cast::<u8>(), pidl_size) }.to_vec();

        let name = strret_to_string(&recycle_folder, child_pidl);

        let original_location = unsafe { recycle_folder.GetDetailsEx(child_pidl, &scid_orig) }
            .ok()
            .and_then(|v| BSTR::try_from(&v).ok())
            .map(|b| b.to_string())
            .unwrap_or_default();

        let date_deleted_ft = unsafe { recycle_folder.GetDetailsEx(child_pidl, &scid_date) }
            .ok()
            .and_then(|v| f64::try_from(&v).ok())
            .map(ole_date_to_filetime)
            .unwrap_or(0);

        let size = unsafe { recycle_folder.GetDetailsEx(child_pidl, &scid_size) }
            .ok()
            .and_then(|v| {
                u64::try_from(&v)
                    .ok()
                    .or_else(|| i64::try_from(&v).ok().map(|x| x.max(0) as u64))
                    .or_else(|| u32::try_from(&v).ok().map(u64::from))
            })
            .unwrap_or(0);

        let mut attrs = SFGAO_FOLDER.0 | SFGAO_STREAM.0;
        let is_dir = unsafe { recycle_folder.GetAttributesOf(&[child_pidl], &mut attrs) }.is_ok()
            && (attrs & SFGAO_FOLDER.0) != 0
            && (attrs & SFGAO_STREAM.0) == 0;

        items.push(RecycleItem {
            name,
            original_location,
            date_deleted_ft,
            size,
            is_dir,
            pidl_bytes,
        });
    }

    items
}

fn invoke_recycle_verb(
    hwnd: HWND,
    items: &[&RecycleItem],
    verb_ansi: PCSTR,
    verb_wide: PCWSTR,
    verb_label: &str,
) -> Result<(), String> {
    if items.is_empty() {
        return Ok(());
    }
    let _com = StaComGuard::init()?;
    let recycle_folder = open_recycle_bin_folder()
        .ok_or_else(|| "Failed to bind to Windows Recycle Bin shell folder.".to_string())?;

    // Copy PIDL bytes into u16-aligned buffers so ITEMIDLIST pointers satisfy alignment.
    let mut aligned_buffers: Vec<Vec<u16>> = Vec::with_capacity(items.len());
    for item in items {
        if item.pidl_bytes.is_empty() {
            return Err(format!("Recycle item '{}' has an empty PIDL.", item.name));
        }
        let word_len = item.pidl_bytes.len().div_ceil(2);
        let mut words = vec![0u16; word_len];
        unsafe {
            std::ptr::copy_nonoverlapping(
                item.pidl_bytes.as_ptr(),
                words.as_mut_ptr().cast::<u8>(),
                item.pidl_bytes.len(),
            );
        }
        aligned_buffers.push(words);
    }

    let pidl_ptrs: Vec<*const ITEMIDLIST> = aligned_buffers
        .iter()
        .map(|buf| buf.as_ptr().cast::<ITEMIDLIST>())
        .collect();

    let cm: IContextMenu =
        unsafe { recycle_folder.GetUIObjectOf(hwnd, &pidl_ptrs, None) }
            .map_err(|e| format!("GetUIObjectOf(IContextMenu) on Recycle Bin failed: {e}"))?;

    let hmenu = unsafe { CreatePopupMenu() }
        .map_err(|e| format!("CreatePopupMenu failed: {e}"))?;
    let _menu_guard = MenuGuard(hmenu);

    unsafe { cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL) }
        .ok()
        .map_err(|e| format!("Recycle Bin QueryContextMenu failed: {e}"))?;

    let info = CMINVOKECOMMANDINFOEX {
        cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: SEE_MASK_UNICODE,
        hwnd,
        lpVerb: verb_ansi,
        lpVerbW: verb_wide,
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    unsafe { cm.InvokeCommand(&info as *const CMINVOKECOMMANDINFOEX as *const CMINVOKECOMMANDINFO) }
        .map_err(|e| format!("Recycle Bin {verb_label} failed: {e}"))
}

/// Restores selected [`RecycleItem`] entries back to their original locations using the
/// Recycle Bin shell `"undelete"` context-menu verb.
pub fn restore_recycle_items(hwnd: HWND, items: &[&RecycleItem]) -> Result<(), String> {
    invoke_recycle_verb(
        hwnd,
        items,
        PCSTR(s!("undelete").as_ptr()),
        PCWSTR(w!("undelete").as_ptr()),
        "restore ('undelete')",
    )
}

/// Permanently deletes selected [`RecycleItem`] entries from the Windows Recycle Bin using the
/// shell `"delete"` context-menu verb.
pub fn delete_recycle_items(hwnd: HWND, items: &[&RecycleItem]) -> Result<(), String> {
    invoke_recycle_verb(
        hwnd,
        items,
        PCSTR(s!("delete").as_ptr()),
        PCWSTR(w!("delete").as_ptr()),
        "delete ('delete')",
    )
}

/// Empties the Windows Recycle Bin using `SHEmptyRecycleBinW`.
pub fn empty_recycle_bin(hwnd: HWND) -> Result<(), String> {
    let mut rb_info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    if unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut rb_info) }.is_ok()
        && rb_info.i64NumItems == 0
    {
        return Ok(());
    }

    unsafe { SHEmptyRecycleBinW(Some(hwnd), PCWSTR::null(), 0) }
        .map_err(|e| format!("SHEmptyRecycleBinW failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_recycle_bin_enumerate_does_not_panic() {
        let items = enumerate_recycle_bin();
        for item in &items {
            assert!(!item.pidl_bytes.is_empty());
        }
    }

    #[test]
    fn test_invoke_recycle_verb_and_delete_empty_items_guard() {
        assert!(restore_recycle_items(HWND::default(), &[]).is_ok());
        assert!(delete_recycle_items(HWND::default(), &[]).is_ok());

        let invalid_item = RecycleItem {
            name: "empty_pidl.txt".to_string(),
            original_location: r"C:\Temp\empty_pidl.txt".to_string(),
            date_deleted_ft: 0,
            size: 0,
            is_dir: false,
            pidl_bytes: Vec::new(),
        };
        let err = delete_recycle_items(HWND::default(), &[&invalid_item])
            .expect_err("empty PIDL must return Err");
        assert!(err.contains("empty PIDL"));
    }
}
