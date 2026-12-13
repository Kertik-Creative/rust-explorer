use std::fmt;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BAD_NETPATH, ERROR_BAD_NET_NAME, ERROR_BAD_PATHNAME,
    ERROR_DEV_NOT_EXIST, ERROR_DIRECTORY, ERROR_FILENAME_EXCED_RANGE, ERROR_FILE_NOT_FOUND,
    ERROR_INVALID_DRIVE, ERROR_INVALID_NAME, ERROR_PATH_NOT_FOUND, ERROR_PRIVILEGE_NOT_HELD,
    HANDLE, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchLimitToDirectories, FindExSearchNameMatch,
    FindFirstFileExW, FindNextFileW, GetDiskFreeSpaceExW, GetDriveTypeW, GetFileAttributesW,
    GetLogicalDriveStringsW, GetVolumeInformationW, FILE_ATTRIBUTE_DIRECTORY,
    FIND_FIRST_EX_LARGE_FETCH, INVALID_FILE_ATTRIBUTES, WIN32_FIND_DATAW,
};
use windows_core::PCWSTR;

use crate::core::snapshot::{DirSnapshot, EntryFlags};
use crate::core::sort::cmp_natural;

const LONG_PATH_THRESHOLD: usize = 240;

/// Errors returned by filesystem scanning and directory watching operations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScanError {
    NotFound,
    AccessDenied,
    InvalidPath,
    Io(u32),
}

impl fmt::Display for ScanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound => write!(f, "The specified path was not found."),
            Self::AccessDenied => write!(f, "Access to the specified path was denied."),
            Self::InvalidPath => write!(f, "The specified path is invalid."),
            Self::Io(code) => write!(f, "Win32 I/O error (code {code})."),
        }
    }
}

impl std::error::Error for ScanError {}

/// Metadata describing a discovered Windows drive/volume.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DriveInfo {
    pub root: String,
    pub label: String,
    pub drive_type: u32,
    pub total_bytes: u64,
    pub free_bytes: u64,
}

/// Maps a Win32 error code into a [`ScanError`].
pub fn map_win32_error(err: WIN32_ERROR) -> ScanError {
    match err {
        ERROR_FILE_NOT_FOUND
        | ERROR_PATH_NOT_FOUND
        | ERROR_INVALID_DRIVE
        | ERROR_BAD_NETPATH
        | ERROR_BAD_NET_NAME
        | ERROR_DEV_NOT_EXIST
        | ERROR_DIRECTORY => ScanError::NotFound,
        ERROR_ACCESS_DENIED | ERROR_PRIVILEGE_NOT_HELD => ScanError::AccessDenied,
        ERROR_INVALID_NAME | ERROR_BAD_PATHNAME | ERROR_FILENAME_EXCED_RANGE => {
            ScanError::InvalidPath
        }
        other => ScanError::Io(other.0),
    }
}

pub(crate) fn map_windows_error(err: &windows_core::Error) -> ScanError {
    match WIN32_ERROR::from_error(err) {
        Some(code) => map_win32_error(code),
        None => ScanError::Io(err.code().0 as u32),
    }
}

fn build_verbatim_wide(prefix: &[u16], tail: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(prefix.len() + tail.len() + 1);
    out.extend_from_slice(prefix);
    out.extend_from_slice(tail);
    for u in &mut out[prefix.len()..] {
        if *u == b'/' as u16 {
            *u = b'\\' as u16;
        }
    }
    out.push(0);
    out
}

/// Converts a filesystem path to a NUL-terminated UTF-16 buffer, prepending `\\?\` or `\\?\UNC\`
/// when the path exceeds 240 UTF-16 code units.
pub fn to_win32_long_path(path: &Path) -> Vec<u16> {
    const VERBATIM_PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];
    const DEVICE_PREFIX: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'.' as u16, b'\\' as u16];
    const UNC_LONG_PREFIX: [u16; 8] = [
        b'\\' as u16,
        b'\\' as u16,
        b'?' as u16,
        b'\\' as u16,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        b'\\' as u16,
    ];

    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.len() <= LONG_PATH_THRESHOLD
        || wide.starts_with(&VERBATIM_PREFIX)
        || wide.starts_with(&DEVICE_PREFIX)
    {
        wide.push(0);
        return wide;
    }

    let is_unc = wide.len() >= 2
        && (wide[0] == b'\\' as u16 || wide[0] == b'/' as u16)
        && (wide[1] == b'\\' as u16 || wide[1] == b'/' as u16);
    if is_unc {
        return build_verbatim_wide(&UNC_LONG_PREFIX, &wide[2..]);
    }

    let is_drive_rooted = wide.len() >= 3
        && wide[0] <= 0x7F
        && (wide[0] as u8).is_ascii_alphabetic()
        && wide[1] == b':' as u16
        && (wide[2] == b'\\' as u16 || wide[2] == b'/' as u16);
    if is_drive_rooted {
        return build_verbatim_wide(&VERBATIM_PREFIX, &wide);
    }

    // Relative path > 240 code units: resolve to an absolute path before adding `\\?\`.
    let resolved_wide = std::path::absolute(path)
        .map(|abs| abs.as_os_str().encode_wide().collect::<Vec<u16>>())
        .unwrap_or(wide);
    if resolved_wide.starts_with(&VERBATIM_PREFIX) || resolved_wide.starts_with(&DEVICE_PREFIX) {
        let mut out = resolved_wide;
        out.push(0);
        return out;
    }
    if resolved_wide.len() >= 2
        && resolved_wide[0] == b'\\' as u16
        && resolved_wide[1] == b'\\' as u16
    {
        return build_verbatim_wide(&UNC_LONG_PREFIX, &resolved_wide[2..]);
    }
    build_verbatim_wide(&VERBATIM_PREFIX, &resolved_wide)
}

pub(crate) fn validate_win32_path(path: &Path) -> Result<(), ScanError> {
    if path.as_os_str().is_empty() || path.as_os_str().encode_wide().any(|u| u == 0) {
        return Err(ScanError::InvalidPath);
    }
    Ok(())
}

struct FindHandle(HANDLE);

impl Drop for FindHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid search handle returned by `FindFirstFileExW`.
        unsafe {
            let _ = FindClose(self.0);
        }
    }
}

#[inline]
fn filetime_to_u64(ft: windows::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(ft.dwHighDateTime) << 32) | u64::from(ft.dwLowDateTime)
}

#[inline]
fn extract_find_name_u16(find_data: &WIN32_FIND_DATAW) -> &[u16] {
    let len = find_data
        .cFileName
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(find_data.cFileName.len());
    &find_data.cFileName[..len]
}

#[inline]
fn is_dot_entry(name_u16: &[u16]) -> bool {
    name_u16.is_empty()
        || name_u16 == [b'.' as u16]
        || name_u16 == [b'.' as u16, b'.' as u16]
}

fn is_existing_directory(path: &Path) -> bool {
    let wide = to_win32_long_path(path);
    // SAFETY: `wide` is a valid NUL-terminated UTF-16 path.
    let attrs = unsafe { GetFileAttributesW(PCWSTR(wide.as_ptr())) };
    attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_DIRECTORY.0) != 0
}

fn open_dir_find(
    dir_path: &Path,
    search_op: windows::Win32::Storage::FileSystem::FINDEX_SEARCH_OPS,
    find_data: &mut WIN32_FIND_DATAW,
) -> Result<Option<FindHandle>, ScanError> {
    let wide_pattern = to_win32_long_path(&dir_path.join("*"));
    // SAFETY: `wide_pattern` is NUL-terminated UTF-16 and `find_data` is valid out-memory.
    match unsafe {
        FindFirstFileExW(
            PCWSTR(wide_pattern.as_ptr()),
            FindExInfoBasic,
            (find_data as *mut WIN32_FIND_DATAW).cast(),
            search_op,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    } {
        Ok(h) => Ok(Some(FindHandle(h))),
        Err(e) => {
            if WIN32_ERROR::from_error(&e) == Some(ERROR_FILE_NOT_FOUND)
                && is_existing_directory(dir_path)
            {
                // Empty drive roots (e.g. `D:\`) have no `.` or `..` entries.
                return Ok(None);
            }
            Err(map_windows_error(&e))
        }
    }
}

/// Enumerates all immediate entries of `path` using `FindFirstFileExW` (`FindExInfoBasic` +
/// `FIND_FIRST_EX_LARGE_FETCH`) and packs them into a [`DirSnapshot`].
pub fn scan_directory(path: &Path, cancel: Option<&AtomicBool>) -> Result<DirSnapshot, ScanError> {
    validate_win32_path(path)?;
    if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
        return Ok(DirSnapshot::new());
    }

    let mut find_data = WIN32_FIND_DATAW::default();
    let Some(handle) = open_dir_find(path, FindExSearchNameMatch, &mut find_data)? else {
        return Ok(DirSnapshot::new());
    };

    let mut snapshot = DirSnapshot::with_capacity(64);
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::Relaxed)) {
            break;
        }

        let name_u16 = extract_find_name_u16(&find_data);
        if !is_dot_entry(name_u16) {
            let name = String::from_utf16_lossy(name_u16);
            let attributes = find_data.dwFileAttributes;
            let flags = EntryFlags::from_win32_attributes(attributes);
            let is_dir = flags.contains(EntryFlags::DIR);
            let size = if is_dir {
                0
            } else {
                (u64::from(find_data.nFileSizeHigh) << 32) | u64::from(find_data.nFileSizeLow)
            };
            let modified_ft = filetime_to_u64(find_data.ftLastWriteTime);
            let created_ft = filetime_to_u64(find_data.ftCreationTime);

            snapshot.push_entry(
                &name,
                "",
                size,
                modified_ft,
                created_ft,
                attributes,
                -1,
                flags,
            );
        }

        // SAFETY: `handle.0` is a valid `FindFirstFileExW` handle and `find_data` is writable.
        if unsafe { FindNextFileW(handle.0, &raw mut find_data) }.is_err() {
            break;
        }
    }

    Ok(snapshot)
}

fn dir_has_child_subdir(dir_path: &Path) -> bool {
    let mut find_data = WIN32_FIND_DATAW::default();
    let Ok(Some(handle)) = open_dir_find(dir_path, FindExSearchLimitToDirectories, &mut find_data)
    else {
        return false;
    };

    loop {
        let name_u16 = extract_find_name_u16(&find_data);
        if !is_dot_entry(name_u16)
            && (find_data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
        {
            return true;
        }

        // SAFETY: `handle.0` is a valid `FindFirstFileExW` handle and `find_data` is writable.
        if unsafe { FindNextFileW(handle.0, &raw mut find_data) }.is_err() {
            break;
        }
    }

    false
}

/// Lists immediate subdirectories of `path` as `(name, full_path, has_children)` tuples.
pub fn list_subdirs(path: &Path) -> Result<Vec<(String, PathBuf, bool)>, ScanError> {
    validate_win32_path(path)?;

    let mut find_data = WIN32_FIND_DATAW::default();
    let Some(handle) = open_dir_find(path, FindExSearchLimitToDirectories, &mut find_data)? else {
        return Ok(Vec::new());
    };

    let mut subdirs = Vec::new();
    loop {
        let name_u16 = extract_find_name_u16(&find_data);
        if !is_dot_entry(name_u16)
            && (find_data.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0) != 0
        {
            let name = String::from_utf16_lossy(name_u16);
            let full_path = path.join(&name);
            let has_children = dir_has_child_subdir(&full_path);
            subdirs.push((name, full_path, has_children));
        }

        // SAFETY: `handle.0` is a valid `FindFirstFileExW` handle and `find_data` is writable.
        if unsafe { FindNextFileW(handle.0, &raw mut find_data) }.is_err() {
            break;
        }
    }

    subdirs.sort_by(|a, b| cmp_natural(&a.0, &b.0));
    Ok(subdirs)
}

/// Discovers mounted logical drives along with labels, drive types, and capacity statistics.
pub fn enumerate_drives() -> Vec<DriveInfo> {
    // SAFETY: Passing `None` queries the required UTF-16 buffer length.
    let needed = unsafe { GetLogicalDriveStringsW(None) };
    if needed == 0 {
        return Vec::new();
    }

    let mut buf = vec![0u16; needed as usize + 1];
    // SAFETY: `buf` is large enough to hold the double-NUL-terminated drive string list.
    let written = unsafe { GetLogicalDriveStringsW(Some(&mut buf)) };
    if written == 0 {
        return Vec::new();
    }

    let valid_len = (written as usize).min(buf.len());
    let mut drives = Vec::new();

    for root_u16 in buf[..valid_len].split(|&c| c == 0) {
        if root_u16.is_empty() {
            continue;
        }

        let mut root_wide = Vec::with_capacity(root_u16.len() + 1);
        root_wide.extend_from_slice(root_u16);
        root_wide.push(0);
        let root_pcwstr = PCWSTR(root_wide.as_ptr());

        // SAFETY: `root_wide` is a valid NUL-terminated UTF-16 root path.
        let drive_type = unsafe { GetDriveTypeW(root_pcwstr) };

        let mut label_buf = [0u16; 260];
        // SAFETY: `root_wide` is valid NUL-terminated UTF-16 and `label_buf` is writable.
        let label = if unsafe {
            GetVolumeInformationW(root_pcwstr, Some(&mut label_buf), None, None, None, None)
        }
        .is_ok()
        {
            let end = label_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(label_buf.len());
            String::from_utf16_lossy(&label_buf[..end])
        } else {
            String::new()
        };

        let mut free_avail = 0u64;
        let mut total_bytes = 0u64;
        // SAFETY: `root_wide` is valid NUL-terminated UTF-16 and output pointers are valid.
        let free_bytes = if unsafe {
            GetDiskFreeSpaceExW(
                root_pcwstr,
                Some(&raw mut free_avail),
                Some(&raw mut total_bytes),
                None,
            )
        }
        .is_ok()
        {
            free_avail
        } else {
            total_bytes = 0;
            0
        };

        drives.push(DriveInfo {
            root: String::from_utf16_lossy(root_u16),
            label,
            drive_type,
            total_bytes,
            free_bytes,
        });
    }

    drives
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::snapshot::EntryFlags;
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows::Win32::Foundation::ERROR_ACCESS_DENIED;
    use windows::Win32::Storage::FileSystem::{SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN};
    use windows_core::PCWSTR;

    #[test]
    fn test_scan_directory_populates_files_and_dirs() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let root = dir.path();

        let file_a = root.join("hello.txt");
        std::fs::write(&file_a, b"hello world!").expect("write hello.txt");

        let hidden_file = root.join("secret.dat");
        std::fs::write(&hidden_file, b"12345").expect("write secret.dat");
        let mut wide_hidden: Vec<u16> = hidden_file.as_os_str().encode_wide().collect();
        wide_hidden.push(0);
        // SAFETY: `wide_hidden` is a valid NUL-terminated UTF-16 path.
        unsafe {
            SetFileAttributesW(PCWSTR(wide_hidden.as_ptr()), FILE_ATTRIBUTE_HIDDEN)
                .expect("set hidden attribute");
        }

        let sub_with_child = root.join("alpha_dir");
        std::fs::create_dir(&sub_with_child).expect("create alpha_dir");
        std::fs::create_dir(sub_with_child.join("nested")).expect("create nested dir");

        let empty_sub = root.join("beta_dir");
        std::fs::create_dir(&empty_sub).expect("create beta_dir");

        let snap = scan_directory(root, None).expect("scan_directory should succeed");
        assert_eq!(snap.len(), 4, "expected 2 files + 2 dirs, excluding . and ..");

        let find_idx = |name: &str| -> usize {
            (0..snap.len())
                .find(|&i| snap.name_str(i) == name)
                .unwrap_or_else(|| panic!("missing entry {name}"))
        };

        let hello_idx = find_idx("hello.txt");
        let hello = snap.entry(hello_idx);
        assert_eq!(hello.size, 12);
        assert!(!hello.flags.contains(EntryFlags::DIR));
        assert!(!hello.flags.contains(EntryFlags::HIDDEN));
        assert!(hello.modified_ft > 0);
        assert!(hello.created_ft > 0);

        let hidden_idx = find_idx("secret.dat");
        let hidden = snap.entry(hidden_idx);
        assert_eq!(hidden.size, 5);
        assert!(hidden.flags.contains(EntryFlags::HIDDEN));
        assert!(!hidden.flags.contains(EntryFlags::DIR));

        let alpha_idx = find_idx("alpha_dir");
        let alpha = snap.entry(alpha_idx);
        assert_eq!(alpha.size, 0);
        assert!(alpha.flags.contains(EntryFlags::DIR));
        assert!(alpha.modified_ft > 0);

        let subdirs = list_subdirs(root).expect("list_subdirs should succeed");
        assert_eq!(subdirs.len(), 2);
        let alpha_sub = subdirs
            .iter()
            .find(|(n, _, _)| n == "alpha_dir")
            .expect("alpha_dir in subdirs");
        assert_eq!(alpha_sub.1, sub_with_child);
        assert!(alpha_sub.2, "alpha_dir has a nested subdirectory");

        let beta_sub = subdirs
            .iter()
            .find(|(n, _, _)| n == "beta_dir")
            .expect("beta_dir in subdirs");
        assert_eq!(beta_sub.1, empty_sub);
        assert!(!beta_sub.2, "beta_dir has no nested subdirectories");

        let cancel = AtomicBool::new(true);
        let cancelled = scan_directory(root, Some(&cancel)).expect("cancelled scan returns Ok");
        assert_eq!(cancelled.len(), 0);
    }

    #[test]
    fn test_long_path_prefix_and_missing_dir_errors() {
        let short_path = Path::new(r"C:\Users\short\file.txt");
        let short_wide = to_win32_long_path(short_path);
        assert_eq!(short_wide.last(), Some(&0));
        let short_decoded = String::from_utf16_lossy(&short_wide[..short_wide.len() - 1]);
        assert!(!short_decoded.starts_with(r"\\?\"));
        assert_eq!(short_decoded, r"C:\Users\short\file.txt");

        let long_tail = "a".repeat(250);
        let long_path_str = format!(r"C:\{long_tail}");
        let long_wide = to_win32_long_path(Path::new(&long_path_str));
        assert_eq!(long_wide.last(), Some(&0));
        let long_decoded = String::from_utf16_lossy(&long_wide[..long_wide.len() - 1]);
        assert!(
            long_decoded.starts_with(r"\\?\C:\"),
            "expected \\\\?\\ prefix, got {long_decoded}"
        );

        let long_unc_str = format!(r"\\fileserver\share\{long_tail}");
        let long_unc_wide = to_win32_long_path(Path::new(&long_unc_str));
        assert_eq!(long_unc_wide.last(), Some(&0));
        let long_unc_decoded =
            String::from_utf16_lossy(&long_unc_wide[..long_unc_wide.len() - 1]);
        assert!(
            long_unc_decoded.starts_with(r"\\?\UNC\fileserver\share\"),
            "expected \\\\?\\UNC\\ prefix, got {long_unc_decoded}"
        );

        // Lossless UTF-16 lone surrogate fallback (0xD800 must not panic and must be preserved).
        let mut surrogate_units: Vec<u16> = r"C:\".encode_utf16().collect();
        surrogate_units.extend(std::iter::repeat_n(b'x' as u16, 245));
        surrogate_units.push(0xD800);
        let surrogate_os = OsString::from_wide(&surrogate_units);
        let surrogate_wide = to_win32_long_path(Path::new(&surrogate_os));
        assert_eq!(surrogate_wide.last(), Some(&0));
        assert!(
            surrogate_wide.contains(&0xD800),
            "lone surrogate 0xD800 must be preserved losslessly"
        );

        let dir = tempfile::tempdir().expect("create tempdir");
        let missing = dir.path().join("does_not_exist_12345");
        assert_eq!(scan_directory(&missing, None).unwrap_err(), ScanError::NotFound);

        assert_eq!(map_win32_error(ERROR_ACCESS_DENIED), ScanError::AccessDenied);
    }

    #[test]
    fn test_enumerate_drives_returns_c_drive() {
        let drives = enumerate_drives();
        assert!(!drives.is_empty(), "expected at least one logical drive");
        let has_fixed_with_capacity = drives
            .iter()
            .any(|d| d.drive_type == 3 && d.total_bytes > 0 && d.free_bytes <= d.total_bytes);
        assert!(
            has_fixed_with_capacity,
            "expected at least one DRIVE_FIXED (3) with total_bytes > 0, got: {drives:?}"
        );
    }
}
