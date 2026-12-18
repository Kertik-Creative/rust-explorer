pub mod clipboard;
pub mod context_menu;
pub mod dnd;
pub mod icons;
pub mod known_folders;
pub mod ops;
pub mod recycle_bin;

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, S_FALSE, S_OK};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

use crate::core::snapshot::Location;

/// Converts an `OsStr` to a null-terminated UTF-16 buffer for Win32 FFI calls.
pub(crate) fn to_wide_null(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// Validates that `location` represents a real filesystem directory rather than a virtual shell view.
pub fn location_filesystem_path(location: &Location) -> Result<&Path, String> {
    match location {
        Location::Path(p) => {
            ensure_filesystem_path(p)?;
            Ok(p.as_path())
        }
        Location::Home => Err("Virtual location 'Home' does not have a filesystem path.".to_string()),
        Location::ThisPc => Err("Virtual location 'This PC' does not have a filesystem path.".to_string()),
        Location::RecycleBin => {
            Err("Virtual location 'Recycle Bin' does not support standard filesystem operations.".to_string())
        }
        Location::Network => {
            Err("Virtual location 'Network' does not have a local filesystem path.".to_string())
        }
        Location::LanShare { .. } => {
            Err("Remote LAN share does not have a local filesystem path.".to_string())
        }
    }
}

/// Guards against empty or shell-namespace (`::{...}`, `shell:...`) pseudo-paths being passed to
/// filesystem shell APIs (`IFileOperation`, `IContextMenu`, clipboard, DnD).
pub fn ensure_filesystem_path(path: &Path) -> Result<(), String> {
    let raw = path.as_os_str();
    if raw.is_empty() {
        return Err("Filesystem path cannot be empty.".to_string());
    }
    let s = path.to_string_lossy();
    if s.starts_with("::") || s.starts_with("shell:") {
        return Err(format!("Virtual shell namespace path is not a filesystem path: {s}"));
    }
    Ok(())
}

/// RAII guard for apartment-threaded (STA) COM initialization on the current thread.
pub struct StaComGuard {
    should_uninit: bool,
}

impl StaComGuard {
    pub fn init() -> Result<Self, String> {
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr == S_OK || hr == S_FALSE {
            Ok(Self { should_uninit: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Err("Current thread COM apartment mode is incompatible with STA.".to_string())
        } else {
            Err(format!("CoInitializeEx(COINIT_APARTMENTTHREADED) failed: {hr:?}"))
        }
    }
}

impl Drop for StaComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}
