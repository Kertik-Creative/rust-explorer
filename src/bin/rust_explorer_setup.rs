#![windows_subsystem = "windows"]

use std::ffi::OsStr;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use windows::core::{Interface, PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, ERROR_FILE_NOT_FOUND};
use windows::Win32::System::Com::{
    CoCreateInstance, CoTaskMemFree, IPersistFile, CLSCTX_INPROC_SERVER,
};
use windows::Win32::System::Registry::{
    RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
    KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ,
};
use windows::Win32::System::Threading::{OpenProcess, WaitForSingleObject, PROCESS_SYNCHRONIZE};
use windows::Win32::UI::Shell::{
    FOLDERID_Desktop, FOLDERID_LocalAppData, FOLDERID_Programs, IShellLinkW, SHChangeNotify,
    SHGetKnownFolderPath, ShellLink, KF_FLAG_DEFAULT, SHCNE_ASSOCCHANGED, SHCNF_IDLIST,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, IDOK, IDYES, MB_ICONERROR, MB_ICONINFORMATION, MB_ICONWARNING, MB_OK,
    MB_OKCANCEL, MB_YESNO,
};

use rust_explorer::shell::StaComGuard;

const APP_NAME: &str = "Rust Explorer";
const APP_VERSION: &str = env!("CARGO_PKG_VERSION");
const PUBLISHER: &str = "Kertik-Creative";
const REPO_URL: &str = "https://github.com/Kertik-Creative/rust-explorer";
const UNINSTALL_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\RustExplorer";
const APP_PATHS_SUBKEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\App Paths\\rust-explorer.exe";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const PAYLOAD_EXE: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/target/release/rust-explorer.exe"));

#[derive(Debug, Clone, PartialEq, Eq)]
struct SetupOptions {
    uninstall: bool,
    silent: bool,
    no_desktop: bool,
    launch: bool,
    wait_pid: Option<u32>,
}

impl SetupOptions {
    fn from_args<I, S>(args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let mut opts = Self {
            uninstall: false,
            silent: false,
            no_desktop: false,
            launch: false,
            wait_pid: None,
        };
        let mut it = args.into_iter().skip(1);
        while let Some(arg) = it.next() {
            match arg.as_ref().to_ascii_lowercase().as_str() {
                "--uninstall" | "/uninstall" => opts.uninstall = true,
                "--silent" | "/s" | "-s" => opts.silent = true,
                "--no-desktop" => opts.no_desktop = true,
                "--launch" => opts.launch = true,
                "--wait-pid" => {
                    if let Some(pid_arg) = it.next() {
                        opts.wait_pid = pid_arg.as_ref().trim().parse::<u32>().ok();
                    }
                }
                _ => {}
            }
        }
        opts
    }
}

fn wait_for_process_exit(pid: u32, timeout_ms: u32) {
    if let Ok(handle) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        if !handle.is_invalid() {
            unsafe {
                let _ = WaitForSingleObject(handle, timeout_ms);
                let _ = CloseHandle(handle);
            }
        }
    }
}

#[derive(Debug, Clone)]
struct InstallPaths {
    install_dir: PathBuf,
    exe_path: PathBuf,
    uninstaller_path: PathBuf,
    start_menu_lnk: PathBuf,
    desktop_lnk: PathBuf,
}

impl InstallPaths {
    fn from_roots(local_app_data: &Path, start_menu_programs: &Path, desktop: &Path) -> Self {
        let install_dir = local_app_data.join("Programs").join(APP_NAME);
        let exe_path = install_dir.join("rust-explorer.exe");
        let uninstaller_path = install_dir.join("uninstall.exe");
        let start_menu_lnk = start_menu_programs.join(format!("{APP_NAME}.lnk"));
        let desktop_lnk = desktop.join(format!("{APP_NAME}.lnk"));
        Self {
            install_dir,
            exe_path,
            uninstaller_path,
            start_menu_lnk,
            desktop_lnk,
        }
    }

    fn resolve() -> Result<Self, String> {
        let local_app_data = known_folder_path(&FOLDERID_LocalAppData)?;
        let start_menu_programs = known_folder_path(&FOLDERID_Programs)?;
        let desktop = known_folder_path(&FOLDERID_Desktop)?;
        Ok(Self::from_roots(&local_app_data, &start_menu_programs, &desktop))
    }
}

fn to_wide_null(s: &OsStr) -> Vec<u16> {
    let mut wide: Vec<u16> = s.encode_wide().collect();
    wide.push(0);
    wide
}

fn known_folder_path(folder_id: &windows::core::GUID) -> Result<PathBuf, String> {
    let raw: PWSTR = unsafe { SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) }
        .map_err(|e| format!("SHGetKnownFolderPath failed: {e}"))?;
    let path = unsafe {
        let mut len = 0usize;
        while *raw.0.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(raw.0, len);
        let os = std::ffi::OsString::from_wide(slice);
        CoTaskMemFree(Some(raw.0 as *const std::ffi::c_void));
        PathBuf::from(os)
    };
    Ok(path)
}

fn show_msg(text: &str, title: &str, flags: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_RESULT {
    let text_w = to_wide_null(OsStr::new(text));
    let title_w = to_wide_null(OsStr::new(title));
    unsafe { MessageBoxW(None, PCWSTR(text_w.as_ptr()), PCWSTR(title_w.as_ptr()), flags) }
}

fn create_shortcut(
    lnk_path: &Path,
    target_exe: &Path,
    working_dir: &Path,
    description: &str,
) -> Result<(), String> {
    if let Some(parent) = lnk_path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create shortcut dir {}: {e}", parent.display()))?;
    }
    let link: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(|e| format!("CoCreateInstance(ShellLink) failed: {e}"))?;

    let target_w = to_wide_null(target_exe.as_os_str());
    let dir_w = to_wide_null(working_dir.as_os_str());
    let desc_w = to_wide_null(OsStr::new(description));

    unsafe {
        link.SetPath(PCWSTR(target_w.as_ptr()))
            .map_err(|e| format!("IShellLinkW::SetPath failed: {e}"))?;
        link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))
            .map_err(|e| format!("IShellLinkW::SetWorkingDirectory failed: {e}"))?;
        link.SetDescription(PCWSTR(desc_w.as_ptr()))
            .map_err(|e| format!("IShellLinkW::SetDescription failed: {e}"))?;
        link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)
            .map_err(|e| format!("IShellLinkW::SetIconLocation failed: {e}"))?;
    }

    let pf: IPersistFile = link
        .cast()
        .map_err(|e| format!("IShellLinkW::cast(IPersistFile) failed: {e}"))?;
    let lnk_w = to_wide_null(lnk_path.as_os_str());
    unsafe { pf.Save(PCWSTR(lnk_w.as_ptr()), true) }
        .map_err(|e| format!("IPersistFile::Save({}) failed: {e}", lnk_path.display()))?;
    Ok(())
}

struct RegKeyGuard(HKEY);

impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }
}

fn reg_create_hkcu(subkey: &str) -> Result<RegKeyGuard, String> {
    let subkey_w = to_wide_null(OsStr::new(subkey));
    let mut hkey = HKEY::default();
    let status = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        )
    };
    if status.is_err() {
        return Err(format!("RegCreateKeyExW({subkey}) failed: {status:?}"));
    }
    Ok(RegKeyGuard(hkey))
}

fn reg_set_sz(hkey: HKEY, name: Option<&str>, value: &str) -> Result<(), String> {
    let name_w = name.map(|n| to_wide_null(OsStr::new(n)));
    let val_w = to_wide_null(OsStr::new(value));
    let bytes = unsafe {
        std::slice::from_raw_parts(val_w.as_ptr().cast::<u8>(), val_w.len() * std::mem::size_of::<u16>())
    };
    let status = unsafe {
        RegSetValueExW(
            hkey,
            name_w
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or_else(PCWSTR::null),
            Some(0),
            REG_SZ,
            Some(bytes),
        )
    };
    if status.is_err() {
        return Err(format!("RegSetValueExW failed: {status:?}"));
    }
    Ok(())
}

fn reg_set_dword(hkey: HKEY, name: &str, value: u32) -> Result<(), String> {
    let name_w = to_wide_null(OsStr::new(name));
    let bytes = value.to_le_bytes();
    let status = unsafe {
        RegSetValueExW(
            hkey,
            PCWSTR(name_w.as_ptr()),
            Some(0),
            REG_DWORD,
            Some(&bytes),
        )
    };
    if status.is_err() {
        return Err(format!("RegSetValueExW({name}) failed: {status:?}"));
    }
    Ok(())
}

fn reg_delete_hkcu_tree(subkey: &str) -> Result<(), String> {
    let subkey_w = to_wide_null(OsStr::new(subkey));
    let status = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, PCWSTR(subkey_w.as_ptr())) };
    if status.is_err() && status != ERROR_FILE_NOT_FOUND {
        return Err(format!("RegDeleteTreeW({subkey}) failed: {status:?}"));
    }
    Ok(())
}

fn register_installed_app(
    paths: &InstallPaths,
    uninstall_subkey: &str,
    app_paths_subkey: &str,
    payload_bytes: usize,
) -> Result<(), String> {
    let exe_str = paths.exe_path.to_string_lossy();
    let dir_str = paths.install_dir.to_string_lossy();
    let uninst_str = paths.uninstaller_path.to_string_lossy();
    let est_kb = (payload_bytes / 1024).max(1) as u32;

    let uninstall_key = reg_create_hkcu(uninstall_subkey)?;
    reg_set_sz(uninstall_key.0, Some("DisplayName"), APP_NAME)?;
    reg_set_sz(uninstall_key.0, Some("DisplayVersion"), APP_VERSION)?;
    reg_set_sz(uninstall_key.0, Some("Publisher"), PUBLISHER)?;
    reg_set_sz(uninstall_key.0, Some("DisplayIcon"), &format!("{exe_str},0"))?;
    reg_set_sz(uninstall_key.0, Some("InstallLocation"), &dir_str)?;
    reg_set_sz(
        uninstall_key.0,
        Some("UninstallString"),
        &format!("\"{uninst_str}\" --uninstall"),
    )?;
    reg_set_sz(
        uninstall_key.0,
        Some("QuietUninstallString"),
        &format!("\"{uninst_str}\" --uninstall --silent"),
    )?;
    reg_set_sz(uninstall_key.0, Some("URLInfoAbout"), REPO_URL)?;
    reg_set_dword(uninstall_key.0, "NoModify", 1)?;
    reg_set_dword(uninstall_key.0, "NoRepair", 1)?;
    reg_set_dword(uninstall_key.0, "EstimatedSize", est_kb)?;

    let app_paths_key = reg_create_hkcu(app_paths_subkey)?;
    reg_set_sz(app_paths_key.0, None, &exe_str)?;
    reg_set_sz(app_paths_key.0, Some("Path"), &dir_str)?;
    Ok(())
}

fn unregister_installed_app(uninstall_subkey: &str, app_paths_subkey: &str) -> Result<(), String> {
    reg_delete_hkcu_tree(uninstall_subkey)?;
    reg_delete_hkcu_tree(app_paths_subkey)?;
    Ok(())
}

fn notify_shell_changed() {
    unsafe {
        SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None);
    }
}

fn install_app(paths: &InstallPaths, opts: &SetupOptions) -> Result<(), String> {
    let _com = StaComGuard::init()?;
    std::fs::create_dir_all(&paths.install_dir)
        .map_err(|e| format!("Failed to create {}: {e}", paths.install_dir.display()))?;

    let mut write_res = Ok(());
    for attempt in 0..12 {
        match std::fs::write(&paths.exe_path, PAYLOAD_EXE) {
            Ok(()) => {
                write_res = Ok(());
                break;
            }
            Err(e) if attempt < 11 => {
                write_res = Err(e);
                std::thread::sleep(std::time::Duration::from_millis(150));
            }
            Err(e) => {
                write_res = Err(e);
            }
        }
    }
    write_res.map_err(|e| {
        format!(
            "Failed to write {} (close any running Rust Explorer windows first): {e}",
            paths.exe_path.display()
        )
    })?;

    if let Ok(self_exe) = std::env::current_exe() {
        if self_exe != paths.uninstaller_path {
            std::fs::copy(&self_exe, &paths.uninstaller_path).map_err(|e| {
                format!(
                    "Failed to copy uninstaller to {}: {e}",
                    paths.uninstaller_path.display()
                )
            })?;
        }
    }

    create_shortcut(
        &paths.start_menu_lnk,
        &paths.exe_path,
        &paths.install_dir,
        "Fast pure-Rust File Explorer alternative",
    )?;
    if !opts.no_desktop {
        create_shortcut(
            &paths.desktop_lnk,
            &paths.exe_path,
            &paths.install_dir,
            "Fast pure-Rust File Explorer alternative",
        )?;
    }

    register_installed_app(paths, UNINSTALL_SUBKEY, APP_PATHS_SUBKEY, PAYLOAD_EXE.len())?;
    notify_shell_changed();
    Ok(())
}

fn uninstall_app(paths: &InstallPaths) -> Result<(), String> {
    let _ = std::fs::remove_file(&paths.start_menu_lnk);
    let _ = std::fs::remove_file(&paths.desktop_lnk);
    unregister_installed_app(UNINSTALL_SUBKEY, APP_PATHS_SUBKEY)?;
    let _ = std::fs::remove_file(&paths.exe_path);

    let running_from_install_dir = std::env::current_exe()
        .ok()
        .is_some_and(|p| p.parent() == Some(paths.install_dir.as_path()));
    if running_from_install_dir {
        let dir_arg = paths.install_dir.to_string_lossy().replace('"', "");
        let cmd_line = format!("ping -n 2 127.0.0.1 >nul & rmdir /S /Q \"{dir_arg}\"");
        let _ = Command::new("cmd.exe")
            .args(["/C", &cmd_line])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    } else {
        let _ = std::fs::remove_file(&paths.uninstaller_path);
        let _ = std::fs::remove_dir_all(&paths.install_dir);
    }

    notify_shell_changed();
    Ok(())
}

fn main() {
    let opts = SetupOptions::from_args(std::env::args());
    if let Some(pid) = opts.wait_pid {
        wait_for_process_exit(pid, 15_000);
    }
    let paths = match InstallPaths::resolve() {
        Ok(p) => p,
        Err(err) => {
            if !opts.silent {
                show_msg(&err, "Rust Explorer Setup", MB_OK | MB_ICONERROR);
            }
            std::process::exit(1);
        }
    };

    if opts.uninstall {
        if !opts.silent {
            let prompt = format!(
                "Uninstall {APP_NAME} v{APP_VERSION}?\n\nThis will remove the application, Start Menu and Desktop shortcuts, and Windows Installed Apps registration."
            );
            if show_msg(&prompt, "Uninstall Rust Explorer", MB_YESNO | MB_ICONWARNING) != IDYES {
                return;
            }
        }
        if let Err(err) = uninstall_app(&paths) {
            if !opts.silent {
                show_msg(&err, "Uninstall Rust Explorer", MB_OK | MB_ICONERROR);
            }
            std::process::exit(1);
        }
        if !opts.silent {
            show_msg(
                "Rust Explorer has been uninstalled.",
                "Uninstall Rust Explorer",
                MB_OK | MB_ICONINFORMATION,
            );
        }
        return;
    }

    if !opts.silent {
        let prompt = format!(
            "Install {APP_NAME} v{APP_VERSION} for the current user?\n\nDestination:\n{}\n\nThis adds Start Menu and Desktop shortcuts and registers Rust Explorer in Windows Installed Apps.",
            paths.install_dir.display()
        );
        if show_msg(&prompt, "Rust Explorer Setup", MB_OKCANCEL | MB_ICONINFORMATION) != IDOK {
            return;
        }
    }

    if let Err(err) = install_app(&paths, &opts) {
        if !opts.silent {
            show_msg(&err, "Rust Explorer Setup", MB_OK | MB_ICONERROR);
        }
        std::process::exit(1);
    }

    let should_launch = if opts.silent {
        opts.launch
    } else {
        show_msg(
            "Rust Explorer has been installed!\n\nLaunch Rust Explorer now?",
            "Rust Explorer Setup",
            MB_YESNO | MB_ICONINFORMATION,
        ) == IDYES
    };
    if should_launch {
        let _ = Command::new(&paths.exe_path).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_setup_options_and_install_paths() {
        let opts = SetupOptions::from_args([
            "setup.exe",
            "--uninstall",
            "--silent",
            "--no-desktop",
            "--wait-pid",
            "4321",
        ]);
        assert!(opts.uninstall);
        assert!(opts.silent);
        assert!(opts.no_desktop);
        assert!(!opts.launch);
        assert_eq!(opts.wait_pid, Some(4321));

        let paths = InstallPaths::from_roots(
            Path::new(r"C:\Users\Test\AppData\Local"),
            Path::new(r"C:\Users\Test\AppData\Roaming\Microsoft\Windows\Start Menu\Programs"),
            Path::new(r"C:\Users\Test\Desktop"),
        );
        assert_eq!(
            paths.exe_path,
            PathBuf::from(r"C:\Users\Test\AppData\Local\Programs\Rust Explorer\rust-explorer.exe")
        );
        assert_eq!(
            paths.start_menu_lnk,
            PathBuf::from(
                r"C:\Users\Test\AppData\Roaming\Microsoft\Windows\Start Menu\Programs\Rust Explorer.lnk"
            )
        );
    }

    #[test]
    fn test_shortcut_and_registry_roundtrip_in_isolated_scope() {
        let _com = StaComGuard::init().expect("STA COM");
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = InstallPaths::from_roots(
            &tmp.path().join("LocalAppData"),
            &tmp.path().join("StartMenu"),
            &tmp.path().join("Desktop"),
        );
        std::fs::create_dir_all(&paths.install_dir).unwrap();
        std::fs::write(&paths.exe_path, b"MZ").unwrap();

        create_shortcut(
            &paths.start_menu_lnk,
            &paths.exe_path,
            &paths.install_dir,
            "Test shortcut",
        )
        .expect("create_shortcut");
        assert!(paths.start_menu_lnk.is_file());

        let test_uninst = "Software\\RustExplorerTest\\Uninstall";
        let test_app_paths = "Software\\RustExplorerTest\\AppPaths";
        register_installed_app(&paths, test_uninst, test_app_paths, 1_458_176)
            .expect("register_installed_app");
        unregister_installed_app(test_uninst, test_app_paths).expect("unregister_installed_app");
        let _ = reg_delete_hkcu_tree("Software\\RustExplorerTest");
    }
}
