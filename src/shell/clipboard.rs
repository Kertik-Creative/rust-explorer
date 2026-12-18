use std::ffi::OsString;
use std::mem::ManuallyDrop;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::{implement, w, BOOL, HRESULT, Ref, Result as WinResult};
use windows::Win32::Foundation::{
    GlobalFree, DV_E_FORMATETC, DV_E_TYMED, E_INVALIDARG, E_NOTIMPL, HANDLE, HGLOBAL, POINT,
    S_FALSE, S_OK,
};
use windows::Win32::System::Com::{
    IAdviseSink, IDataObject, IDataObject_Impl, IEnumFORMATETC, IEnumFORMATETC_Impl,
    IEnumSTATDATA, DVASPECT_CONTENT, FORMATETC, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, IsClipboardFormatAvailable, OpenClipboard,
    RegisterClipboardFormatW, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
};
use windows::Win32::System::Ole::{
    OleFlushClipboard, OleGetClipboard, OleSetClipboard, ReleaseStgMedium, CF_HDROP,
    DROPEFFECT_COPY, DROPEFFECT_MOVE,
};
use windows::Win32::UI::Shell::{DragQueryFileW, DROPFILES, HDROP};

use crate::shell::ensure_filesystem_path;

const DATA_S_SAMEFORMATETC: HRESULT = HRESULT(0x0004_0130u32 as i32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardEffect {
    Copy,
    Move,
}

fn preferred_drop_effect_format() -> u16 {
    let fmt = unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) };
    debug_assert!(fmt != 0 && fmt <= u16::MAX as u32);
    fmt as u16
}

fn alloc_hglobal_bytes(bytes: &[u8]) -> WinResult<HGLOBAL> {
    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()) }?;
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        let _ = unsafe { GlobalFree(Some(hglobal)) };
        return Err(windows::core::Error::from_thread());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr.cast::<u8>(), bytes.len());
        let _ = GlobalUnlock(hglobal);
    }
    Ok(hglobal)
}

fn build_cf_hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let mut wide_chars: Vec<u16> = Vec::new();
    for p in paths {
        wide_chars.extend(p.as_os_str().encode_wide());
        wide_chars.push(0);
    }
    wide_chars.push(0); // Double-null terminator required by DROPFILES.

    let header_size = std::mem::size_of::<DROPFILES>();
    let dropfiles = DROPFILES {
        pFiles: header_size as u32,
        pt: POINT { x: 0, y: 0 },
        fNC: BOOL(0),
        fWide: BOOL(1),
    };

    let total_bytes = header_size + wide_chars.len() * 2;
    let mut buf = Vec::with_capacity(total_bytes);
    let header_bytes = unsafe {
        std::slice::from_raw_parts((&dropfiles as *const DROPFILES).cast::<u8>(), header_size)
    };
    buf.extend_from_slice(header_bytes);
    let wide_bytes =
        unsafe { std::slice::from_raw_parts(wide_chars.as_ptr().cast::<u8>(), wide_chars.len() * 2) };
    buf.extend_from_slice(wide_bytes);
    buf
}

#[implement(IEnumFORMATETC)]
struct FormatEnumerator {
    formats: Vec<FORMATETC>,
    index: AtomicUsize,
}

impl FormatEnumerator {
    fn new(formats: Vec<FORMATETC>, start: usize) -> Self {
        Self {
            formats,
            index: AtomicUsize::new(start),
        }
    }
}

impl IEnumFORMATETC_Impl for FormatEnumerator_Impl {
    fn Next(&self, celt: u32, rgelt: *mut FORMATETC, pceltfetched: *mut u32) -> HRESULT {
        if rgelt.is_null() || (celt > 1 && pceltfetched.is_null()) {
            return E_INVALIDARG;
        }
        let mut fetched = 0u32;
        while fetched < celt {
            let idx = self.index.load(Ordering::Acquire);
            if idx >= self.formats.len() {
                break;
            }
            if self
                .index
                .compare_exchange(idx, idx + 1, Ordering::AcqRel, Ordering::Acquire)
                .is_ok()
            {
                unsafe {
                    *rgelt.add(fetched as usize) = self.formats[idx];
                }
                fetched += 1;
            }
        }
        if !pceltfetched.is_null() {
            unsafe {
                *pceltfetched = fetched;
            }
        }
        if fetched == celt {
            S_OK
        } else {
            S_FALSE
        }
    }

    fn Skip(&self, celt: u32) -> WinResult<()> {
        let cur = self.index.load(Ordering::Acquire);
        let next = cur.saturating_add(celt as usize);
        if next <= self.formats.len() {
            self.index.store(next, Ordering::Release);
            Ok(())
        } else {
            self.index.store(self.formats.len(), Ordering::Release);
            Err(S_FALSE.into())
        }
    }

    fn Reset(&self) -> WinResult<()> {
        self.index.store(0, Ordering::Release);
        Ok(())
    }

    fn Clone(&self) -> WinResult<IEnumFORMATETC> {
        let cur = self.index.load(Ordering::Acquire);
        Ok(FormatEnumerator::new(self.formats.clone(), cur).into())
    }
}

#[implement(IDataObject)]
struct ShellDataObject {
    hdrop_bytes: Vec<u8>,
    drop_effect_bytes: [u8; 4],
    fmt_drop_effect: u16,
}

impl ShellDataObject {
    fn formats(&self) -> Vec<FORMATETC> {
        vec![
            FORMATETC {
                cfFormat: CF_HDROP.0,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            },
            FORMATETC {
                cfFormat: self.fmt_drop_effect,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            },
        ]
    }

    fn matches_format(&self, fmt: &FORMATETC) -> Option<&[u8]> {
        if fmt.dwAspect != DVASPECT_CONTENT.0 {
            return None;
        }
        if fmt.cfFormat == CF_HDROP.0 {
            Some(&self.hdrop_bytes)
        } else if fmt.cfFormat == self.fmt_drop_effect {
            Some(&self.drop_effect_bytes)
        } else {
            None
        }
    }
}

impl IDataObject_Impl for ShellDataObject_Impl {
    fn GetData(&self, pformatetcin: *const FORMATETC) -> WinResult<STGMEDIUM> {
        if pformatetcin.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let fmt = unsafe { &*pformatetcin };
        let Some(payload) = self.matches_format(fmt) else {
            return Err(DV_E_FORMATETC.into());
        };
        if (fmt.tymed & (TYMED_HGLOBAL.0 as u32)) == 0 {
            return Err(DV_E_TYMED.into());
        }

        let hglobal = alloc_hglobal_bytes(payload)?;
        Ok(STGMEDIUM {
            tymed: TYMED_HGLOBAL.0 as u32,
            u: STGMEDIUM_0 { hGlobal: hglobal },
            pUnkForRelease: ManuallyDrop::new(None),
        })
    }

    fn GetDataHere(
        &self,
        _pformatetcin: *const FORMATETC,
        _pmedium: *mut STGMEDIUM,
    ) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn QueryGetData(&self, pformatetcin: *const FORMATETC) -> HRESULT {
        if pformatetcin.is_null() {
            return E_INVALIDARG;
        }
        let fmt = unsafe { &*pformatetcin };
        if self.matches_format(fmt).is_none() {
            return DV_E_FORMATETC;
        }
        if (fmt.tymed & (TYMED_HGLOBAL.0 as u32)) == 0 {
            return DV_E_TYMED;
        }
        S_OK
    }

    fn GetCanonicalFormatEtc(
        &self,
        _pformatectin: *const FORMATETC,
        pformatetcout: *mut FORMATETC,
    ) -> HRESULT {
        if !pformatetcout.is_null() {
            unsafe {
                (*pformatetcout).ptd = std::ptr::null_mut();
            }
        }
        DATA_S_SAMEFORMATETC
    }

    fn SetData(
        &self,
        _pformatetc: *const FORMATETC,
        _pmedium: *const STGMEDIUM,
        _frelease: BOOL,
    ) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumFormatEtc(&self, dwdirection: u32) -> WinResult<IEnumFORMATETC> {
        if dwdirection == 1 {
            // DATADIR_GET = 1
            Ok(FormatEnumerator::new(self.formats(), 0).into())
        } else {
            Err(E_NOTIMPL.into())
        }
    }

    fn DAdvise(
        &self,
        _pformatetc: *const FORMATETC,
        _advf: u32,
        _padvsink: Ref<'_, IAdviseSink>,
    ) -> WinResult<u32> {
        Err(E_NOTIMPL.into())
    }

    fn DUnadvise(&self, _dwconnection: u32) -> WinResult<()> {
        Err(E_NOTIMPL.into())
    }

    fn EnumDAdvise(&self) -> WinResult<IEnumSTATDATA> {
        Err(E_NOTIMPL.into())
    }
}

pub(crate) fn create_shell_data_object(
    paths: &[PathBuf],
    effect: ClipboardEffect,
) -> Result<IDataObject, String> {
    if paths.is_empty() {
        return Err("Cannot build shell data object for an empty path list.".to_string());
    }
    for p in paths {
        ensure_filesystem_path(p)?;
    }
    let effect_dword = match effect {
        ClipboardEffect::Copy => DROPEFFECT_COPY.0,
        ClipboardEffect::Move => DROPEFFECT_MOVE.0,
    };
    let obj = ShellDataObject {
        hdrop_bytes: build_cf_hdrop_bytes(paths),
        drop_effect_bytes: effect_dword.to_le_bytes(),
        fmt_drop_effect: preferred_drop_effect_format(),
    };
    Ok(obj.into())
}

struct StgMediumGuard(STGMEDIUM);

impl Drop for StgMediumGuard {
    fn drop(&mut self) {
        unsafe { ReleaseStgMedium(&mut self.0) };
    }
}

pub(crate) fn extract_hdrop_paths(data_obj: &IDataObject) -> Option<Vec<PathBuf>> {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let medium = unsafe { data_obj.GetData(&fmt) }.ok()?;
    let guard = StgMediumGuard(medium);
    if guard.0.tymed != TYMED_HGLOBAL.0 as u32 {
        return None;
    }

    let hglobal = unsafe { guard.0.u.hGlobal };
    if hglobal.0.is_null() {
        return None;
    }

    // In Win32, HDROP IS an HGLOBAL handle; DragQueryFileW locks it internally.
    let hdrop = HDROP(hglobal.0);
    let count = unsafe { DragQueryFileW(hdrop, u32::MAX, None) };
    if count == 0 {
        return None;
    }

    let mut paths = Vec::with_capacity(count as usize);
    for idx in 0..count {
        let len = unsafe { DragQueryFileW(hdrop, idx, None) };
        if len == 0 {
            continue;
        }
        let mut buf = vec![0u16; (len as usize) + 1];
        let written = unsafe { DragQueryFileW(hdrop, idx, Some(&mut buf)) };
        if written > 0 {
            paths.push(PathBuf::from(OsString::from_wide(&buf[..written as usize])));
        }
    }

    (!paths.is_empty()).then_some(paths)
}

/// Copies `paths` onto the OLE clipboard with `CF_HDROP` and `CFSTR_PREFERREDDROPEFFECT`.
pub fn copy_paths_to_clipboard(paths: &[PathBuf], effect: ClipboardEffect) -> Result<(), String> {
    let data_obj = create_shell_data_object(paths, effect)?;
    unsafe { OleSetClipboard(&data_obj) }
        .map_err(|e| format!("OleSetClipboard failed: {e}"))?;
    Ok(())
}

/// Fast O(1) check whether `CF_HDROP` is currently available on the clipboard without
/// invoking `OleGetClipboard` or materializing delayed/virtual data objects.
pub fn has_clipboard_paths() -> bool {
    unsafe { IsClipboardFormatAvailable(CF_HDROP.0 as u32).is_ok() }
}

/// Flushes the current OLE clipboard data object so copied formats remain available after exit.
pub fn flush_clipboard() -> Result<(), String> {
    unsafe { OleFlushClipboard() }.map_err(|e| format!("OleFlushClipboard failed: {e}"))
}

/// Clears the OLE clipboard (`OleSetClipboard(None)`).
pub fn clear_clipboard() -> Result<(), String> {
    let _com = crate::shell::StaComGuard::init()?;
    unsafe { OleSetClipboard(None) }.map_err(|e| format!("OleSetClipboard(None) failed: {e}"))
}

/// Copies a plain Unicode string (`CF_UNICODETEXT`) onto the Windows clipboard.
pub fn copy_text_to_clipboard(text: &str) -> Result<(), String> {
    const CF_UNICODETEXT_ID: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = wide.len() * std::mem::size_of::<u16>();

    let hglobal = unsafe { GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, byte_len) }
        .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
    let ptr = unsafe { GlobalLock(hglobal) };
    if ptr.is_null() {
        unsafe {
            let _ = GlobalFree(Some(hglobal));
        }
        return Err("GlobalLock failed".to_string());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr.cast::<u16>(), wide.len());
        let _ = GlobalUnlock(hglobal);
    }

    unsafe { OpenClipboard(None) }.map_err(|e| {
        unsafe {
            let _ = GlobalFree(Some(hglobal));
        }
        format!("OpenClipboard failed: {e}")
    })?;

    if let Err(e) = unsafe { EmptyClipboard() } {
        unsafe {
            let _ = CloseClipboard();
            let _ = GlobalFree(Some(hglobal));
        }
        return Err(format!("EmptyClipboard failed: {e}"));
    }

    let set_res = unsafe { SetClipboardData(CF_UNICODETEXT_ID, Some(HANDLE(hglobal.0))) };
    unsafe {
        let _ = CloseClipboard();
    }
    if let Err(e) = set_res {
        unsafe {
            let _ = GlobalFree(Some(hglobal));
        }
        return Err(format!("SetClipboardData(CF_UNICODETEXT) failed: {e}"));
    }
    Ok(())
}

/// Reads `CF_HDROP` file paths and `CFSTR_PREFERREDDROPEFFECT` (`Copy` vs `Move`) from the OLE clipboard.
pub fn read_paths_from_clipboard() -> Option<(Vec<PathBuf>, ClipboardEffect)> {
    let data_obj = unsafe { OleGetClipboard() }.ok()?;
    let paths = extract_hdrop_paths(&data_obj)?;

    let fmt_effect = FORMATETC {
        cfFormat: preferred_drop_effect_format(),
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };

    let mut effect = ClipboardEffect::Copy;
    if let Ok(medium) = unsafe { data_obj.GetData(&fmt_effect) } {
        let guard = StgMediumGuard(medium);
        if guard.0.tymed == TYMED_HGLOBAL.0 as u32 {
            let hglobal = unsafe { guard.0.u.hGlobal };
            if unsafe { GlobalSize(hglobal) } >= std::mem::size_of::<u32>() {
                let ptr = unsafe { GlobalLock(hglobal) };
                if !ptr.is_null() {
                    let raw_effect = unsafe { std::ptr::read_unaligned(ptr.cast::<u32>()) };
                    unsafe {
                        let _ = GlobalUnlock(hglobal);
                    }
                    if (raw_effect & DROPEFFECT_MOVE.0) != 0 {
                        effect = ClipboardEffect::Move;
                    }
                }
            }
        }
    }

    Some((paths, effect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};

    struct OleTestGuard(bool);
    impl OleTestGuard {
        fn init() -> Self {
            match unsafe { OleInitialize(None) } {
                Ok(()) => Self(true),
                Err(e) if e.code() == RPC_E_CHANGED_MODE => Self(false),
                Err(e) => panic!("OleInitialize failed: {e:?}"),
            }
        }
    }
    impl Drop for OleTestGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { OleUninitialize() };
            }
        }
    }

    #[test]
    fn test_clipboard_cf_hdrop_roundtrip() {
        let _ole = OleTestGuard::init();
        let dir = tempfile::tempdir().expect("tempdir");
        let p1 = dir.path().join("alpha.txt");
        let p2 = dir.path().join("beta_ümlaut.log");
        std::fs::write(&p1, b"a").expect("write p1");
        std::fs::write(&p2, b"b").expect("write p2");

        let paths = vec![p1.clone(), p2.clone()];
        copy_paths_to_clipboard(&paths, ClipboardEffect::Move)
            .expect("copy_paths_to_clipboard should succeed");

        let (read_paths, effect) =
            read_paths_from_clipboard().expect("read_paths_from_clipboard should return Some");
        assert_eq!(read_paths, paths);
        assert_eq!(effect, ClipboardEffect::Move);

        // Also test Copy roundtrip.
        copy_paths_to_clipboard(&paths, ClipboardEffect::Copy)
            .expect("copy_paths_to_clipboard Copy should succeed");
        let (read_paths_copy, effect_copy) =
            read_paths_from_clipboard().expect("read_paths_from_clipboard Copy should return Some");
        assert_eq!(read_paths_copy, paths);
        assert_eq!(effect_copy, ClipboardEffect::Copy);
    }
}
