use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY;
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};
use windows::Win32::UI::Shell::{
    FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName, ShellExecuteExW,
    FILEOPERATION_FLAGS, FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION,
    FOF_NOCONFIRMMKDIR, FOF_NOERRORUI, FOF_RENAMEONCOLLISION, FOF_SILENT, FOF_WANTNUKEWARNING,
    SEE_MASK_INVOKEIDLIST, SHELLEXECUTEINFOW,
};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

use crate::core::snapshot::{validate_filename, Location};
use crate::shell::{ensure_filesystem_path, location_filesystem_path, to_wide_null, StaComGuard};

fn create_shell_item(path: &Path) -> Result<IShellItem, String> {
    ensure_filesystem_path(path)?;
    let wide = to_wide_null(path.as_os_str());
    unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }
        .map_err(|e| format!("SHCreateItemFromParsingName({}) failed: {e}", path.display()))
}

fn build_file_op_flags(
    silent: bool,
    recycle: bool,
    rename_on_collision: bool,
) -> FILEOPERATION_FLAGS {
    let mut flags = FOF_NOCONFIRMMKDIR;
    if recycle {
        flags |= FOF_ALLOWUNDO | FOFX_RECYCLEONDELETE;
        if !silent {
            flags |= FOF_WANTNUKEWARNING;
        }
    }
    if rename_on_collision {
        flags |= FOF_RENAMEONCOLLISION;
    }
    if silent {
        flags |= FOF_SILENT | FOF_NOCONFIRMATION | FOF_NOERRORUI;
    }
    flags
}

fn normalize_dir_key(path: &Path) -> String {
    let s = path.to_string_lossy();
    let trimmed = if s.len() > 3 {
        s.trim_end_matches(['\\', '/'])
    } else {
        s.as_ref()
    };
    trimmed.to_ascii_lowercase()
}

fn has_same_parent_dest(sources: &[PathBuf], dest_dir: &Path) -> bool {
    let dest_key = normalize_dir_key(dest_dir);
    sources.iter().any(|src| {
        src.parent()
            .is_some_and(|parent| normalize_dir_key(parent) == dest_key)
    })
}

fn create_file_operation(hwnd: HWND, flags: FILEOPERATION_FLAGS) -> Result<IFileOperation, String> {
    let op: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) }
        .map_err(|e| format!("CoCreateInstance(FileOperation) failed: {e}"))?;
    if !hwnd.0.is_null() {
        unsafe { op.SetOwnerWindow(hwnd) }
            .map_err(|e| format!("IFileOperation::SetOwnerWindow failed: {e}"))?;
    }
    unsafe { op.SetOperationFlags(flags) }
        .map_err(|e| format!("IFileOperation::SetOperationFlags failed: {e}"))?;
    Ok(op)
}

/// Validates that `location` maps to a concrete filesystem path suitable for shell file ops.
pub fn guard_location_for_file_op(location: &Location) -> Result<&Path, String> {
    location_filesystem_path(location)
}

/// Opens a file, folder, or executes a shell verb (e.g., `"properties"`, `"runas"`, `"edit"`) via `ShellExecuteExW`.
pub fn shell_open_path(hwnd: HWND, path: &Path, verb: Option<&str>) -> Result<(), String> {
    ensure_filesystem_path(path)?;
    let _com = StaComGuard::init()?;
    let wide_path = to_wide_null(path.as_os_str());
    let wide_verb = verb.map(|v| to_wide_null(OsStr::new(v)));

    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd,
        lpVerb: wide_verb
            .as_ref()
            .map(|v| PCWSTR(v.as_ptr()))
            .unwrap_or_else(PCWSTR::null),
        lpFile: PCWSTR(wide_path.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| format!("ShellExecuteExW({}) failed: {e}", path.display()))
}

/// Opens Windows Network Places (`shell:NetworkPlacesFolder`) in Windows Explorer.
pub fn shell_open_network(hwnd: HWND) -> Result<(), String> {
    let _com = StaComGuard::init()?;
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd,
        lpFile: w!("shell:NetworkPlacesFolder"),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    unsafe { ShellExecuteExW(&mut sei) }
        .map_err(|e| format!("ShellExecuteExW(NetworkPlacesFolder) failed: {e}"))
}

fn quote_win32_arg(arg: &str) -> String {
    let mut out = String::with_capacity(arg.len() + 4);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            out.push(ch);
            backslashes = 0;
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn format_wt_params(dir: &Path) -> String {
    let dir_str = dir.to_string_lossy();
    format!("-d {}", quote_win32_arg(&dir_str))
}

/// Opens Windows Terminal (`wt.exe`) in `dir`, falling back to `powershell.exe` if unavailable.
pub fn shell_open_terminal(hwnd: HWND, dir: &Path) -> Result<(), String> {
    ensure_filesystem_path(dir)?;
    let _com = StaComGuard::init()?;
    let wide_dir = to_wide_null(dir.as_os_str());
    let wt_params = format_wt_params(dir);
    let wide_wt_params = to_wide_null(OsStr::new(&wt_params));

    let mut sei_wt = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd,
        lpFile: w!("wt.exe"),
        lpParameters: PCWSTR(wide_wt_params.as_ptr()),
        lpDirectory: PCWSTR(wide_dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    if unsafe { ShellExecuteExW(&mut sei_wt) }.is_ok() {
        return Ok(());
    }

    let mut sei_ps = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_INVOKEIDLIST,
        hwnd,
        lpFile: w!("powershell.exe"),
        lpDirectory: PCWSTR(wide_dir.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };

    unsafe { ShellExecuteExW(&mut sei_ps) }
        .map_err(|e| format!("ShellExecuteExW(terminal in {}) failed: {e}", dir.display()))
}

/// Copies `sources` into `dest_dir` using `IFileOperation::CopyItem`.
pub fn op_copy_items(
    hwnd: HWND,
    sources: &[PathBuf],
    dest_dir: &Path,
    silent: bool,
) -> Result<(), String> {
    if sources.is_empty() {
        return Ok(());
    }
    let _com = StaComGuard::init()?;
    let dest_item = create_shell_item(dest_dir)?;
    let same_folder = has_same_parent_dest(sources, dest_dir);
    let op = create_file_operation(hwnd, build_file_op_flags(silent, true, same_folder))?;

    for src in sources {
        let src_item = create_shell_item(src)?;
        unsafe { op.CopyItem(&src_item, &dest_item, PCWSTR::null(), None) }
            .map_err(|e| format!("IFileOperation::CopyItem({}) failed: {e}", src.display()))?;
    }

    unsafe { op.PerformOperations() }
        .map_err(|e| format!("IFileOperation::PerformOperations(copy) failed: {e}"))
}

/// Moves `sources` into `dest_dir` using `IFileOperation::MoveItem`.
pub fn op_move_items(
    hwnd: HWND,
    sources: &[PathBuf],
    dest_dir: &Path,
    silent: bool,
) -> Result<(), String> {
    if sources.is_empty() {
        return Ok(());
    }
    let _com = StaComGuard::init()?;
    let dest_item = create_shell_item(dest_dir)?;
    let op = create_file_operation(hwnd, build_file_op_flags(silent, true, false))?;

    for src in sources {
        let src_item = create_shell_item(src)?;
        unsafe { op.MoveItem(&src_item, &dest_item, PCWSTR::null(), None) }
            .map_err(|e| format!("IFileOperation::MoveItem({}) failed: {e}", src.display()))?;
    }

    unsafe { op.PerformOperations() }
        .map_err(|e| format!("IFileOperation::PerformOperations(move) failed: {e}"))
}

/// Renames `item` to `new_name` using `IFileOperation::RenameItem`.
pub fn op_rename_item(
    hwnd: HWND,
    item: &Path,
    new_name: &str,
    silent: bool,
) -> Result<(), String> {
    validate_filename(new_name).map_err(|e| e.to_string())?;
    let _com = StaComGuard::init()?;
    let shell_item = create_shell_item(item)?;
    let wide_name = to_wide_null(OsStr::new(new_name));
    let op = create_file_operation(hwnd, build_file_op_flags(silent, true, false))?;

    unsafe { op.RenameItem(&shell_item, PCWSTR(wide_name.as_ptr()), None) }
        .map_err(|e| format!("IFileOperation::RenameItem({}) failed: {e}", item.display()))?;

    unsafe { op.PerformOperations() }
        .map_err(|e| format!("IFileOperation::PerformOperations(rename) failed: {e}"))
}

/// Deletes `paths` either to the Recycle Bin (`permanent = false`) or permanently (`permanent = true`).
pub fn op_delete_items(
    hwnd: HWND,
    paths: &[PathBuf],
    permanent: bool,
    silent: bool,
) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    let _com = StaComGuard::init()?;
    let op = create_file_operation(hwnd, build_file_op_flags(silent, !permanent, false))?;

    for path in paths {
        let shell_item = create_shell_item(path)?;
        unsafe { op.DeleteItem(&shell_item, None) }
            .map_err(|e| format!("IFileOperation::DeleteItem({}) failed: {e}", path.display()))?;
    }

    unsafe { op.PerformOperations() }
        .map_err(|e| format!("IFileOperation::PerformOperations(delete) failed: {e}"))
}

/// Creates a new directory `name` inside `parent` using `IFileOperation::NewItem`.
pub fn op_new_folder(
    hwnd: HWND,
    parent: &Path,
    name: &str,
    silent: bool,
) -> Result<(), String> {
    validate_filename(name).map_err(|e| e.to_string())?;
    let _com = StaComGuard::init()?;
    let parent_item = create_shell_item(parent)?;
    let wide_name = to_wide_null(OsStr::new(name));
    let op = create_file_operation(hwnd, build_file_op_flags(silent, true, false))?;

    unsafe {
        op.NewItem(
            &parent_item,
            FILE_ATTRIBUTE_DIRECTORY.0,
            PCWSTR(wide_name.as_ptr()),
            PCWSTR::null(),
            None,
        )
    }
    .map_err(|e| format!("IFileOperation::NewItem({}) failed: {e}", name))?;

    unsafe { op.PerformOperations() }
        .map_err(|e| format!("IFileOperation::PerformOperations(new_folder) failed: {e}"))
}

/// Atomically creates a new empty file `name` inside `parent`.
pub fn op_new_file(parent: &Path, name: &str) -> Result<(), String> {
    ensure_filesystem_path(parent)?;
    validate_filename(name).map_err(|e| e.to_string())?;
    let target = parent.join(name);
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&target)
        .map(|_| ())
        .map_err(|e| format!("Failed to create file '{}': {e}", target.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::StaComGuard;

    #[test]
    fn test_shell_new_folder_rename_and_recycle_op() {
        let _com = StaComGuard::init().expect("STA COM init");
        let dir = tempfile::tempdir().expect("tempdir");
        let hwnd = HWND::default();

        op_new_folder(hwnd, dir.path(), "TestDir", true).expect("op_new_folder should succeed");
        let created = dir.path().join("TestDir");
        assert!(created.is_dir(), "TestDir should exist after op_new_folder");

        op_rename_item(hwnd, &created, "RenamedDir", true).expect("op_rename_item should succeed");
        let renamed = dir.path().join("RenamedDir");
        assert!(!created.exists(), "TestDir should no longer exist after rename");
        assert!(renamed.is_dir(), "RenamedDir should exist after op_rename_item");

        op_delete_items(hwnd, std::slice::from_ref(&renamed), true, true)
            .expect("op_delete_items permanent should succeed");
        assert!(!renamed.exists(), "RenamedDir should be permanently deleted");
    }

    #[test]
    fn test_shell_copy_move_and_new_file_ops() {
        let _com = StaComGuard::init().expect("STA COM init");
        let dir = tempfile::tempdir().expect("tempdir");
        let dest = dir.path().join("dest");
        std::fs::create_dir(&dest).expect("create dest dir");

        op_new_file(dir.path(), "note.txt").expect("op_new_file should succeed");
        let note = dir.path().join("note.txt");
        assert!(note.is_file());

        let hwnd = HWND::default();
        op_copy_items(hwnd, std::slice::from_ref(&note), &dest, true)
            .expect("op_copy_items should succeed");
        assert!(note.exists(), "original should remain after copy");
        assert!(dest.join("note.txt").is_file(), "copied file should exist");

        let dest2 = dir.path().join("dest2");
        std::fs::create_dir(&dest2).expect("create dest2 dir");
        op_move_items(hwnd, std::slice::from_ref(&note), &dest2, true)
            .expect("op_move_items should succeed");
        assert!(!note.exists(), "original should be gone after move");
        assert!(dest2.join("note.txt").is_file(), "moved file should exist");
    }

    #[test]
    fn test_virtual_locations_rejected_for_file_ops() {
        assert!(guard_location_for_file_op(&Location::Home).is_err());
        assert!(guard_location_for_file_op(&Location::ThisPc).is_err());
        assert!(guard_location_for_file_op(&Location::RecycleBin).is_err());
        assert!(op_new_file(Path::new("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), "a.txt").is_err());
    }

    fn parse_win32_cmdline(cmdline: &str) -> Vec<String> {
        use windows::Win32::Foundation::{LocalFree, HLOCAL};
        use windows::Win32::UI::Shell::CommandLineToArgvW;

        let wide = to_wide_null(OsStr::new(cmdline));
        let mut argc = 0i32;
        let argv = unsafe { CommandLineToArgvW(PCWSTR(wide.as_ptr()), &mut argc) };
        assert!(!argv.is_null(), "CommandLineToArgvW failed");
        let mut out = Vec::with_capacity(argc as usize);
        for idx in 0..argc as isize {
            let ptr = unsafe { *argv.offset(idx) };
            let mut len = 0usize;
            unsafe {
                while *ptr.0.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr.0, len);
                out.push(String::from_utf16_lossy(slice));
            }
        }
        unsafe {
            let _ = LocalFree(Some(HLOCAL(argv.cast())));
        }
        out
    }

    #[test]
    fn test_format_wt_params_escapes_trailing_backslashes() {
        for raw in [r"C:\", r"C:\Users\foo\", r"C:\Users\My Folder"] {
            let params = format_wt_params(Path::new(raw));
            let args = parse_win32_cmdline(&format!("wt.exe {params}"));
            assert_eq!(args, vec!["wt.exe", "-d", raw]);
        }
    }

    #[test]
    fn test_build_file_op_flags_recycle_and_same_folder_collision() {
        let recycle_interactive = build_file_op_flags(false, true, false);
        assert_ne!(recycle_interactive & FOF_ALLOWUNDO, FILEOPERATION_FLAGS(0));
        assert_ne!(recycle_interactive & FOFX_RECYCLEONDELETE, FILEOPERATION_FLAGS(0));
        assert_ne!(recycle_interactive & FOF_WANTNUKEWARNING, FILEOPERATION_FLAGS(0));

        let permanent_silent = build_file_op_flags(true, false, false);
        assert_eq!(permanent_silent & FOF_ALLOWUNDO, FILEOPERATION_FLAGS(0));
        assert_eq!(permanent_silent & FOFX_RECYCLEONDELETE, FILEOPERATION_FLAGS(0));
        assert_eq!(permanent_silent & FOF_WANTNUKEWARNING, FILEOPERATION_FLAGS(0));

        let same_copy = build_file_op_flags(false, true, true);
        assert_ne!(same_copy & FOF_RENAMEONCOLLISION, FILEOPERATION_FLAGS(0));

        assert!(has_same_parent_dest(
            &[PathBuf::from(r"C:\Temp\file.txt")],
            Path::new(r"c:\temp\")
        ));
        assert!(!has_same_parent_dest(
            &[PathBuf::from(r"C:\Temp\file.txt")],
            Path::new(r"C:\Other")
        ));
    }
}
