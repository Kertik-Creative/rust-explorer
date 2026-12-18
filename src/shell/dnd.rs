use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::core::{implement, BOOL, HRESULT, Ref, Result as WinResult};
use windows::Win32::Foundation::{
    DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, E_INVALIDARG, HWND, POINT,
    POINTL, S_OK,
};
use windows::Win32::System::Com::{IDataObject, DVASPECT_CONTENT, FORMATETC, TYMED_HGLOBAL};
use windows::Win32::System::Ole::{
    DoDragDrop, IDropSource, IDropSource_Impl, IDropTarget, IDropTarget_Impl, RegisterDragDrop,
    RevokeDragDrop, CF_HDROP, DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE,
    DROPEFFECT_NONE,
};
use windows::Win32::System::SystemServices::{
    MK_CONTROL, MK_LBUTTON, MK_RBUTTON, MK_SHIFT, MODIFIERKEYS_FLAGS,
};

use crate::shell::clipboard::{create_shell_data_object, extract_hdrop_paths, ClipboardEffect};
use crate::shell::ensure_filesystem_path;

fn choose_drop_effect(key_state: MODIFIERKEYS_FLAGS, allowed: DROPEFFECT) -> DROPEFFECT {
    if (key_state.0 & MK_SHIFT.0) != 0 && (allowed.0 & DROPEFFECT_MOVE.0) != 0 {
        DROPEFFECT_MOVE
    } else if ((key_state.0 & MK_CONTROL.0) != 0 || (allowed.0 & DROPEFFECT_COPY.0) != 0)
        && (allowed.0 & DROPEFFECT_COPY.0) != 0
    {
        DROPEFFECT_COPY
    } else if (allowed.0 & DROPEFFECT_MOVE.0) != 0 {
        DROPEFFECT_MOVE
    } else if (allowed.0 & DROPEFFECT_LINK.0) != 0 {
        DROPEFFECT_LINK
    } else {
        DROPEFFECT_NONE
    }
}

fn data_object_has_hdrop(data_obj: &IDataObject) -> bool {
    let fmt = FORMATETC {
        cfFormat: CF_HDROP.0,
        ptd: std::ptr::null_mut(),
        dwAspect: DVASPECT_CONTENT.0,
        lindex: -1,
        tymed: TYMED_HGLOBAL.0 as u32,
    };
    let hr = unsafe { data_obj.QueryGetData(&fmt) };
    hr == S_OK
}

#[implement(IDropTarget)]
struct ExplorerDropTarget {
    callback: Box<dyn Fn(Vec<PathBuf>, POINT, u32) + Send + Sync>,
    accepts_drop: AtomicBool,
    last_effect: AtomicU32,
}

impl IDropTarget_Impl for ExplorerDropTarget_Impl {
    fn DragEnter(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        if pdweffect.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let has_hdrop = pdataobj.as_ref().is_some_and(data_object_has_hdrop);
        self.accepts_drop.store(has_hdrop, Ordering::Release);

        let effect = if has_hdrop {
            let allowed = unsafe { *pdweffect };
            choose_drop_effect(grfkeystate, allowed)
        } else {
            DROPEFFECT_NONE
        };

        self.last_effect.store(effect.0, Ordering::Release);
        unsafe {
            *pdweffect = effect;
        }
        Ok(())
    }

    fn DragOver(
        &self,
        grfkeystate: MODIFIERKEYS_FLAGS,
        _pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        if pdweffect.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let effect = if self.accepts_drop.load(Ordering::Acquire) {
            let allowed = unsafe { *pdweffect };
            choose_drop_effect(grfkeystate, allowed)
        } else {
            DROPEFFECT_NONE
        };
        self.last_effect.store(effect.0, Ordering::Release);
        unsafe {
            *pdweffect = effect;
        }
        Ok(())
    }

    fn DragLeave(&self) -> WinResult<()> {
        self.accepts_drop.store(false, Ordering::Release);
        self.last_effect.store(DROPEFFECT_NONE.0, Ordering::Release);
        Ok(())
    }

    fn Drop(
        &self,
        pdataobj: Ref<'_, IDataObject>,
        grfkeystate: MODIFIERKEYS_FLAGS,
        pt: &POINTL,
        pdweffect: *mut DROPEFFECT,
    ) -> WinResult<()> {
        if pdweffect.is_null() {
            return Err(E_INVALIDARG.into());
        }
        let allowed = unsafe { *pdweffect };
        let Some(data_obj) = pdataobj.as_ref() else {
            unsafe {
                *pdweffect = DROPEFFECT_NONE;
            }
            return Ok(());
        };

        if let Some(paths) = extract_hdrop_paths(data_obj) {
            let effect = choose_drop_effect(grfkeystate, allowed);
            unsafe {
                *pdweffect = effect;
            }
            if effect != DROPEFFECT_NONE {
                (self.callback)(paths, POINT { x: pt.x, y: pt.y }, effect.0);
            }
        } else {
            unsafe {
                *pdweffect = DROPEFFECT_NONE;
            }
        }

        self.accepts_drop.store(false, Ordering::Release);
        self.last_effect.store(DROPEFFECT_NONE.0, Ordering::Release);
        Ok(())
    }
}

#[implement(IDropSource)]
struct ExplorerDropSource;

impl IDropSource_Impl for ExplorerDropSource_Impl {
    fn QueryContinueDrag(&self, fescapepressed: BOOL, grfkeystate: MODIFIERKEYS_FLAGS) -> HRESULT {
        if fescapepressed.as_bool() {
            return DRAGDROP_S_CANCEL;
        }
        if (grfkeystate.0 & (MK_LBUTTON.0 | MK_RBUTTON.0)) == 0 {
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    fn GiveFeedback(&self, _dweffect: DROPEFFECT) -> HRESULT {
        DRAGDROP_S_USEDEFAULTCURSORS
    }
}

/// Registers an OLE `IDropTarget` for `hwnd` that delivers dropped filesystem paths, screen
/// coordinates, and resolved `DROPEFFECT` bitmask to `callback`.
pub fn register_drop_target(
    hwnd: HWND,
    callback: Box<dyn Fn(Vec<PathBuf>, POINT, u32) + Send + Sync>,
) -> Result<(), String> {
    if hwnd.0.is_null() {
        return Err("Cannot register drop target on null HWND.".to_string());
    }
    let target: IDropTarget = ExplorerDropTarget {
        callback,
        accepts_drop: AtomicBool::new(false),
        last_effect: AtomicU32::new(DROPEFFECT_NONE.0),
    }
    .into();

    unsafe { RegisterDragDrop(hwnd, &target) }
        .map_err(|e| format!("RegisterDragDrop failed: {e}"))
}

/// Revokes the OLE `IDropTarget` previously registered for `hwnd`.
pub fn revoke_drop_target(hwnd: HWND) -> Result<(), String> {
    if hwnd.0.is_null() {
        return Err("Cannot revoke drop target on null HWND.".to_string());
    }
    unsafe { RevokeDragDrop(hwnd) }.map_err(|e| format!("RevokeDragDrop failed: {e}"))
}

/// Starts a blocking OLE drag-and-drop operation (`DoDragDrop`) for `paths`.
pub fn start_drag_drop(paths: &[PathBuf]) -> Result<(), String> {
    if paths.is_empty() {
        return Err("Cannot start drag-and-drop with an empty path list.".to_string());
    }
    for path in paths {
        ensure_filesystem_path(path)?;
    }

    let data_obj = create_shell_data_object(paths, ClipboardEffect::Copy)?;
    let drop_source: IDropSource = ExplorerDropSource.into();
    let mut out_effect = DROPEFFECT_NONE;

    let hr = unsafe {
        DoDragDrop(
            &data_obj,
            &drop_source,
            DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK,
            &mut out_effect,
        )
    };
    if hr == DRAGDROP_S_DROP || hr == DRAGDROP_S_CANCEL || hr == S_OK {
        Ok(())
    } else {
        Err(format!("DoDragDrop failed: {hr:?}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_dnd_rejects_empty_and_virtual_paths() {
        let err_empty = start_drag_drop(&[]).unwrap_err();
        assert!(err_empty.contains("empty"));
        let err_virtual =
            start_drag_drop(&[PathBuf::from("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}")])
                .unwrap_err();
        assert!(err_virtual.contains("Virtual"));
        assert!(register_drop_target(HWND::default(), Box::new(|_, _, _| {})).is_err());
    }

    #[test]
    fn test_choose_drop_effect_modifiers() {
        let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        assert_eq!(
            choose_drop_effect(MODIFIERKEYS_FLAGS(0), allowed),
            DROPEFFECT_COPY
        );
        assert_eq!(
            choose_drop_effect(MK_SHIFT, allowed),
            DROPEFFECT_MOVE
        );
        assert_eq!(
            choose_drop_effect(MK_CONTROL, allowed),
            DROPEFFECT_COPY
        );
    }

    #[test]
    fn test_drop_target_skips_callback_when_effect_none() {
        use std::sync::atomic::AtomicUsize;
        use windows::Win32::System::Com::IDataObject;
        use crate::shell::clipboard::{create_shell_data_object, ClipboardEffect};
        use crate::shell::StaComGuard;

        let _com = StaComGuard::init().expect("STA COM init");
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let calls_cb = std::sync::Arc::clone(&calls);
        let target: IDropTarget = ExplorerDropTarget {
            callback: Box::new(move |_, _, _| {
                calls_cb.fetch_add(1, Ordering::Relaxed);
            }),
            accepts_drop: AtomicBool::new(false),
            last_effect: AtomicU32::new(DROPEFFECT_NONE.0),
        }
        .into();

        let data_obj: IDataObject = create_shell_data_object(
            &[PathBuf::from(r"C:\Windows\System32\notepad.exe")],
            ClipboardEffect::Copy,
        )
        .expect("data object");
        let mut effect = DROPEFFECT_NONE;
        let pt = POINTL { x: 10, y: 10 };
        unsafe {
            target
                .Drop(&data_obj, MODIFIERKEYS_FLAGS(0), pt, &mut effect)
                .expect("Drop should succeed");
        }
        assert_eq!(effect, DROPEFFECT_NONE);
        assert_eq!(calls.load(Ordering::Relaxed), 0);
    }
}
