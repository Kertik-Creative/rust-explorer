use std::ffi::OsStr;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, LocalFree, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, HANDLE, HLOCAL, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    WAIT_TIMEOUT,
};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, TokenUser, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY,
    TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadFile, WriteFile, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_OVERLAPPED,
    FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING, PIPE_ACCESS_INBOUND,
};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, WaitNamedPipeW, PIPE_READMODE_BYTE,
    PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};
use windows::Win32::System::Threading::{CreateEventW, GetCurrentProcess, OpenProcessToken, ResetEvent, WaitForSingleObject};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows_core::{BOOL, PCWSTR, PWSTR};

use crate::shell::to_wide_null;

/// Default Win32 named pipe for single-instance `rust-explorer` IPC activation.
pub const DEFAULT_IPC_PIPE_NAME: &str = r"\\.\pipe\rust-explorer-ipc-v1";
const MAX_IPC_PAYLOAD_BYTES: usize = 64 * 1024;
const PIPE_WAIT_TIMEOUT_MS: u32 = 1500;
const PIPE_CLIENT_READ_TIMEOUT_MS: u32 = 1000;

#[derive(Debug, Serialize, Deserialize)]
struct IpcOpenMessage {
    path: Option<PathBuf>,
}

struct OwnedHandle(HANDLE);

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && self.0 != INVALID_HANDLE_VALUE {
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Handle for a running named-pipe IPC server that stops and joins cleanly on drop.
pub struct IpcServerHandle {
    pipe_name: String,
    shutdown: Arc<AtomicBool>,
    join_handle: Option<JoinHandle<()>>,
}

impl Drop for IpcServerHandle {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Release);
        // Connect briefly to wake any blocked `ConnectNamedPipe` on the server thread.
        let _ = open_pipe_client(&self.pipe_name);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

/// Attempts to forward an optional directory path to an existing `rust-explorer` instance.
pub fn try_send_ipc_open(path: Option<&Path>) -> bool {
    try_send_ipc_open_to(DEFAULT_IPC_PIPE_NAME, path)
}

/// Attempts to forward an optional directory path to a named pipe at `pipe_name`.
pub fn try_send_ipc_open_to(pipe_name: &str, path: Option<&Path>) -> bool {
    let payload = match serde_json::to_vec(&IpcOpenMessage {
        path: path.map(Path::to_path_buf),
    }) {
        Ok(bytes) => bytes,
        Err(_) => return false,
    };
    if payload.len() > MAX_IPC_PAYLOAD_BYTES {
        return false;
    }

    let Some(pipe) = open_pipe_client(pipe_name) else {
        return false;
    };

    let mut written: u32 = 0;
    let ok = unsafe { WriteFile(pipe.0, Some(&payload), Some(&mut written), None) }.is_ok();
    ok && written as usize == payload.len()
}

/// Starts the background named-pipe IPC server on the default pipe name.
pub fn start_ipc_server(on_open: Box<dyn Fn(Option<PathBuf>) + Send>) {
    let handle = start_ipc_server_on(DEFAULT_IPC_PIPE_NAME, on_open);
    std::mem::forget(handle);
}

/// Starts a background named-pipe IPC server on `pipe_name` and returns a handle that stops it on drop.
pub fn start_ipc_server_on(
    pipe_name: &str,
    on_open: Box<dyn Fn(Option<PathBuf>) + Send>,
) -> IpcServerHandle {
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_shutdown = Arc::clone(&shutdown);
    let thread_pipe_name = pipe_name.to_string();
    let (ready_tx, ready_rx) = mpsc::sync_channel::<bool>(1);

    let join_handle = thread::Builder::new()
        .name("rust-explorer-ipc-server".to_string())
        .spawn(move || {
            run_pipe_server(&thread_pipe_name, thread_shutdown, ready_tx, on_open);
        })
        .expect("failed to spawn IPC server thread");

    let _ = ready_rx.recv();

    IpcServerHandle {
        pipe_name: pipe_name.to_string(),
        shutdown,
        join_handle: Some(join_handle),
    }
}

fn open_pipe_client(pipe_name: &str) -> Option<OwnedHandle> {
    let wide = to_wide_null(OsStr::new(pipe_name));
    for attempt in 0..3 {
        let handle = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        };
        match handle {
            Ok(h) if !h.is_invalid() && h != INVALID_HANDLE_VALUE => return Some(OwnedHandle(h)),
            _ => {
                let err = unsafe { GetLastError() };
                if err == ERROR_PIPE_BUSY && attempt < 2 {
                    let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), PIPE_WAIT_TIMEOUT_MS) };
                    continue;
                }
                return None;
            }
        }
    }
    None
}

/// Validates that an IPC-supplied path is a safe local absolute drive path (rejecting
/// relative paths, NUL characters, Win32 device namespaces, and remote UNC shares).
pub fn validate_ipc_path(path: &Path) -> bool {
    let raw = path.to_string_lossy();
    if raw.is_empty() || raw.contains('\0') || raw.starts_with(r"\\") || raw.starts_with("//") {
        return false;
    }
    if !path.is_absolute() {
        return false;
    }
    matches!(
        path.components().next(),
        Some(Component::Prefix(p)) if matches!(p.kind(), Prefix::Disk(_))
    )
}

struct LocalAllocSd(PSECURITY_DESCRIPTOR);

impl Drop for LocalAllocSd {
    fn drop(&mut self) {
        if !self.0 .0.is_null() {
            unsafe {
                let _ = LocalFree(Some(HLOCAL(self.0 .0)));
            }
        }
    }
}

struct PipeSecurity {
    _sd: LocalAllocSd,
    sa: SECURITY_ATTRIBUTES,
}

fn build_current_user_pipe_security() -> Option<PipeSecurity> {
    let mut token = HANDLE::default();
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.ok()?;
    let _token_guard = OwnedHandle(token);

    let mut needed = 0u32;
    let _ = unsafe { GetTokenInformation(token, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return None;
    }
    let mut buf = vec![0u8; needed as usize];
    unsafe {
        GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .ok()?;
    let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid_pwstr = PWSTR::null();
    unsafe { ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr) }.ok()?;
    struct LocalSidStr(PWSTR);
    impl Drop for LocalSidStr {
        fn drop(&mut self) {
            if !self.0 .0.is_null() {
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0 .0.cast())));
                }
            }
        }
    }
    let _sid_guard = LocalSidStr(sid_pwstr);
    let sid_str = unsafe { sid_pwstr.to_string() }.ok()?;
    let sddl = format!("D:(A;;GA;;;{sid_str})");
    let wide_sddl = to_wide_null(OsStr::new(&sddl));
    let mut sd = PSECURITY_DESCRIPTOR::default();
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide_sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
    }
    .ok()?;
    let sa = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: BOOL(0),
    };
    Some(PipeSecurity {
        _sd: LocalAllocSd(sd),
        sa,
    })
}

fn create_manual_reset_event() -> Option<OwnedHandle> {
    unsafe { CreateEventW(None, true, false, None) }
        .ok()
        .map(OwnedHandle)
}

fn connect_pipe_overlapped(pipe: HANDLE, event: HANDLE, shutdown: &AtomicBool) -> bool {
    unsafe {
        let _ = ResetEvent(event);
    }
    let mut ov = OVERLAPPED {
        hEvent: event,
        ..Default::default()
    };
    let immediate = unsafe { ConnectNamedPipe(pipe, Some(&mut ov)) };
    match immediate {
        Ok(()) => true,
        Err(_) => {
            let err = unsafe { GetLastError() };
            if err == ERROR_PIPE_CONNECTED || err == ERROR_NO_DATA {
                return true;
            }
            if err != ERROR_IO_PENDING {
                return false;
            }
            while !shutdown.load(Ordering::Acquire) {
                let wait = unsafe { WaitForSingleObject(event, 100) };
                if wait == WAIT_OBJECT_0 {
                    let mut transferred = 0u32;
                    return unsafe { GetOverlappedResult(pipe, &ov, &mut transferred, false) }
                        .is_ok();
                }
            }
            unsafe {
                let _ = CancelIoEx(pipe, Some(&ov));
                let mut transferred = 0u32;
                let _ = GetOverlappedResult(pipe, &ov, &mut transferred, true);
            }
            false
        }
    }
}

fn run_pipe_server(
    pipe_name: &str,
    shutdown: Arc<AtomicBool>,
    ready_tx: mpsc::SyncSender<bool>,
    on_open: Box<dyn Fn(Option<PathBuf>) + Send>,
) {
    let Some(security) = build_current_user_pipe_security() else {
        let _ = ready_tx.send(false);
        return;
    };
    let Some(event) = create_manual_reset_event() else {
        let _ = ready_tx.send(false);
        return;
    };

    let wide = to_wide_null(OsStr::new(pipe_name));
    let pipe_raw = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED,
            PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
            PIPE_UNLIMITED_INSTANCES,
            4096,
            4096,
            0,
            Some(&security.sa),
        )
    };
    if pipe_raw.is_invalid() || pipe_raw == INVALID_HANDLE_VALUE {
        let _ = ready_tx.send(false);
        return;
    }
    let pipe = OwnedHandle(pipe_raw);
    let _ = ready_tx.send(true);

    while !shutdown.load(Ordering::Acquire) {
        if !connect_pipe_overlapped(pipe.0, event.0, &shutdown) {
            if !shutdown.load(Ordering::Acquire) {
                unsafe {
                    let _ = DisconnectNamedPipe(pipe.0);
                }
            }
            continue;
        }

        if !shutdown.load(Ordering::Acquire) {
            if let Some(msg) = read_ipc_message(pipe.0, event.0) {
                if msg.path.as_deref().is_none_or(validate_ipc_path) {
                    on_open(msg.path);
                }
            }
        }

        unsafe {
            let _ = DisconnectNamedPipe(pipe.0);
        }
    }
}

fn read_ipc_message(pipe: HANDLE, event: HANDLE) -> Option<IpcOpenMessage> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];

    loop {
        unsafe {
            let _ = ResetEvent(event);
        }
        let mut ov = OVERLAPPED {
            hEvent: event,
            ..Default::default()
        };
        let mut bytes_read: u32 = 0;
        let res = unsafe { ReadFile(pipe, Some(&mut chunk), Some(&mut bytes_read), Some(&mut ov)) };
        match res {
            Ok(()) => {
                if bytes_read == 0 {
                    break;
                }
            }
            Err(_) => {
                let err = unsafe { GetLastError() };
                if err == ERROR_BROKEN_PIPE {
                    break;
                }
                if err != ERROR_IO_PENDING {
                    return None;
                }
                let wait = unsafe { WaitForSingleObject(event, PIPE_CLIENT_READ_TIMEOUT_MS) };
                if wait == WAIT_TIMEOUT || wait != WAIT_OBJECT_0 {
                    unsafe {
                        let _ = CancelIoEx(pipe, Some(&ov));
                        let mut dummy = 0u32;
                        let _ = GetOverlappedResult(pipe, &ov, &mut dummy, true);
                    }
                    return None;
                }
                if let Err(e) = unsafe { GetOverlappedResult(pipe, &ov, &mut bytes_read, false) } {
                    if e.code() == ERROR_BROKEN_PIPE.to_hresult() {
                        break;
                    }
                    return None;
                }
                if bytes_read == 0 {
                    break;
                }
            }
        }

        let take = bytes_read as usize;
        if buf.len().saturating_add(take) > MAX_IPC_PAYLOAD_BYTES {
            return None;
        }
        buf.extend_from_slice(&chunk[..take]);
    }

    if buf.is_empty() {
        return None;
    }
    serde_json::from_slice::<IpcOpenMessage>(&buf).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    #[test]
    fn test_ipc_named_pipe_roundtrip() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pipe_name = format!(
            r"\\.\pipe\rust-explorer-test-{}-{nonce}",
            std::process::id()
        );

        let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
        let _server = start_ipc_server_on(
            &pipe_name,
            Box::new(move |incoming| {
                let _ = tx.send(incoming);
            }),
        );

        let expected = PathBuf::from(r"C:\Windows\System32");
        assert!(
            try_send_ipc_open_to(&pipe_name, Some(&expected)),
            "client should connect and send path to isolated test pipe"
        );
        let received = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("server callback should receive path");
        assert_eq!(received, Some(expected));

        assert!(
            try_send_ipc_open_to(&pipe_name, None),
            "client should connect and send None path"
        );
        let received_none = rx
            .recv_timeout(Duration::from_secs(3))
            .expect("server callback should receive None");
        assert_eq!(received_none, None);
    }

    #[test]
    fn test_ipc_named_pipe_handles_fast_client_disconnect_without_timeout() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);

        for iter in 0..25 {
            let pipe_name = format!(
                r"\\.\pipe\rust-explorer-fast-disconnect-{}-{nonce}-{iter}",
                std::process::id()
            );
            let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
            let _server = start_ipc_server_on(
                &pipe_name,
                Box::new(move |incoming| {
                    let _ = tx.send(incoming);
                }),
            );

            let expected = PathBuf::from(format!(r"C:\Windows\System32\item_{iter}"));
            let payload = serde_json::to_vec(&IpcOpenMessage {
                path: Some(expected.clone()),
            })
            .expect("serialize IPC payload");

            let wide = to_wide_null(OsStr::new(&pipe_name));
            let client_handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    FILE_GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_ATTRIBUTE_NORMAL,
                    None,
                )
            }
            .expect("direct client CreateFileW should succeed");
            let client = OwnedHandle(client_handle);
            let mut written: u32 = 0;
            unsafe { WriteFile(client.0, Some(&payload), Some(&mut written), None) }
                .expect("direct client WriteFile should succeed");
            assert_eq!(written as usize, payload.len());
            // Immediately close client handle before server may reach ConnectNamedPipe.
            drop(client);

            let received = rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or_else(|err| {
                    panic!("iteration {iter}: server callback should receive path: {err:?}")
                });
            assert_eq!(received, Some(expected));
        }

        // Also verify rapid consecutive sends on a single server instance.
        let rapid_pipe = format!(
            r"\\.\pipe\rust-explorer-rapid-loop-{}-{nonce}",
            std::process::id()
        );
        let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
        let _server = start_ipc_server_on(
            &rapid_pipe,
            Box::new(move |incoming| {
                let _ = tx.send(incoming);
            }),
        );
        for iter in 0..25 {
            let expected = PathBuf::from(format!(r"C:\Windows\System32\rapid_{iter}"));
            assert!(
                try_send_ipc_open_to(&rapid_pipe, Some(&expected)),
                "rapid iteration {iter}: try_send_ipc_open_to should succeed"
            );
            let received = rx
                .recv_timeout(Duration::from_secs(3))
                .unwrap_or_else(|err| {
                    panic!("rapid iteration {iter}: server callback should receive path: {err:?}")
                });
            assert_eq!(received, Some(expected));
        }
    }

    #[test]
    fn test_validate_ipc_path_and_stalled_client_timeout() {
        assert!(validate_ipc_path(Path::new(r"C:\Windows")));
        assert!(validate_ipc_path(Path::new(r"D:\Projects\rust-explorer")));
        assert!(!validate_ipc_path(Path::new("relative\\path")));
        assert!(!validate_ipc_path(Path::new(r"\\attacker\share")));
        assert!(!validate_ipc_path(Path::new(r"\\.\PhysicalDrive0")));
        assert!(!validate_ipc_path(Path::new(r"\\?\C:\Windows")));
        assert!(!validate_ipc_path(Path::new("C:\\Bad\0Path")));

        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let pipe_name = format!(r"\\.\pipe\rust-explorer-stall-{}-{nonce}", std::process::id());
        let (tx, rx) = mpsc::channel::<Option<PathBuf>>();
        let _server = start_ipc_server_on(
            &pipe_name,
            Box::new(move |incoming| {
                let _ = tx.send(incoming);
            }),
        );

        // Stalled client connects and never writes or closes immediately; server must time out
        // within ~1s and keep serving subsequent clients.
        let wide = to_wide_null(OsStr::new(&pipe_name));
        let stalled_raw = unsafe {
            CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .expect("stalled client connect");
        let _stalled_guard = OwnedHandle(stalled_raw);
        std::thread::sleep(Duration::from_millis(1250));
        drop(_stalled_guard);

        let expected = PathBuf::from(r"C:\Windows");
        assert!(try_send_ipc_open_to(&pipe_name, Some(&expected)));
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(2)).expect("after stall"),
            Some(expected)
        );
    }
}
