use std::ffi::{c_void, OsString};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;

use windows::core::{GUID, PCWSTR, PWSTR, w};
use windows::Win32::Foundation::ERROR_SUCCESS;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music, FOLDERID_Pictures,
    FOLDERID_Videos, KF_FLAG_DEFAULT, SHGetKnownFolderPath,
};

/// Discovered Windows user shell folders and OneDrive root.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct KnownFolders {
    pub desktop: Option<PathBuf>,
    pub downloads: Option<PathBuf>,
    pub documents: Option<PathBuf>,
    pub pictures: Option<PathBuf>,
    pub music: Option<PathBuf>,
    pub videos: Option<PathBuf>,
    pub onedrive: Option<PathBuf>,
}

struct CoTaskStrGuard(PWSTR);

impl Drop for CoTaskStrGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { CoTaskMemFree(Some(self.0 .0 as *const c_void)) };
        }
    }
}

fn query_known_folder(folder_id: &GUID) -> Option<PathBuf> {
    let raw = unsafe { SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) }.ok()?;
    let guard = CoTaskStrGuard(raw);
    if guard.0.is_null() {
        return None;
    }
    let wide = unsafe { guard.0.as_wide() };
    if wide.is_empty() {
        return None;
    }
    let path = PathBuf::from(OsString::from_wide(wide));
    path.is_dir().then_some(path)
}

fn discover_onedrive_dir() -> Option<PathBuf> {
    for var in ["OneDrive", "OneDriveCommercial", "OneDriveConsumer"] {
        if let Some(val) = std::env::var_os(var) {
            if !val.is_empty() {
                let path = PathBuf::from(val);
                if path.is_dir() {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Reads a `REG_DWORD` value read-only from `HKEY_CURRENT_USER` without mutating the registry.
pub(crate) fn read_hkcu_dword(subkey: PCWSTR, value_name: PCWSTR) -> Option<u32> {
    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey,
            value_name,
            RRF_RT_REG_DWORD,
            None,
            Some((&mut data as *mut u32).cast()),
            Some(&mut size),
        )
    };
    if status == ERROR_SUCCESS {
        Some(data)
    } else {
        None
    }
}

/// Discovers standard Windows known folders via `SHGetKnownFolderPath` and `%OneDrive%`.
pub fn discover_known_folders() -> KnownFolders {
    KnownFolders {
        desktop: query_known_folder(&FOLDERID_Desktop),
        downloads: query_known_folder(&FOLDERID_Downloads),
        documents: query_known_folder(&FOLDERID_Documents),
        pictures: query_known_folder(&FOLDERID_Pictures),
        music: query_known_folder(&FOLDERID_Music),
        videos: query_known_folder(&FOLDERID_Videos),
        onedrive: discover_onedrive_dir(),
    }
}

/// Reads `(show_hidden, show_extensions)` read-only from
/// `HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced`.
pub fn read_windows_explorer_defaults() -> (bool, bool) {
    let subkey = w!(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Advanced");
    // In Windows Explorer, Hidden == 1 shows hidden files; Hidden == 2 hides them.
    let show_hidden = read_hkcu_dword(subkey, w!("Hidden")) == Some(1);
    // In Windows Explorer, HideFileExt == 0 shows extensions; HideFileExt == 1 hides them.
    let show_extensions = read_hkcu_dword(subkey, w!("HideFileExt")) == Some(0);
    (show_hidden, show_extensions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_known_folders_discovery() {
        let kf = discover_known_folders();
        let desktop = kf.desktop.as_ref().expect("desktop known folder must exist");
        let documents = kf
            .documents
            .as_ref()
            .expect("documents known folder must exist");
        assert!(
            desktop.is_dir(),
            "desktop path should be an existing dir: {desktop:?}"
        );
        assert!(
            documents.is_dir(),
            "documents path should be an existing dir: {documents:?}"
        );

        for maybe_dir in [
            &kf.downloads,
            &kf.pictures,
            &kf.music,
            &kf.videos,
            &kf.onedrive,
        ]
        .into_iter()
        .flatten()
        {
            assert!(
                maybe_dir.exists(),
                "discovered known folder must exist on disk: {maybe_dir:?}"
            );
        }

        let _ = read_windows_explorer_defaults();
    }
}
