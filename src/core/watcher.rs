use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, ERROR_IO_PENDING, ERROR_NOTIFY_ENUM_DIR, HANDLE, WAIT_EVENT, WAIT_OBJECT_0,
    WAIT_TIMEOUT, WIN32_ERROR,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, ReadDirectoryChangesW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OVERLAPPED,
    FILE_LIST_DIRECTORY, FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_DIR_NAME,
    FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Threading::{
    CreateEventW, ResetEvent, SetEvent, WaitForMultipleObjects, INFINITE,
};
use windows_core::PCWSTR;

use crate::core::scanner::{
    map_windows_error, to_win32_long_path, validate_win32_path, ScanError,
};

const WATCH_BUFFER_WORDS: usize = 16 * 1024; // 64 KiB, 4-byte aligned for FILE_NOTIFY_INFORMATION.

struct OwnedHandle(HANDLE);

// SAFETY: Win32 directory and event handles can be shared across threads for
// `WaitForMultipleObjects`, `SetEvent`, `CancelIoEx`, and `CloseHandle`.
unsafe impl Send for OwnedHandle {}
// SAFETY: Kernel object signaling and `CancelIoEx` are thread-safe on Win32 handles.
unsafe impl Sync for OwnedHandle {}

impl OwnedHandle {
    #[inline]
    fn raw(&self) -> HANDLE {
        self.0
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            // SAFETY: `self.0` is a valid Win32 handle owned exclusively by this wrapper.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }
}

/// Ensures any in-flight overlapped `ReadDirectoryChangesW` I/O is canceled and drained before
/// its `OVERLAPPED` struct and receive buffer are freed.
struct InFlightIo<'a> {
    dir_handle: &'a OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    in_flight: bool,
}

impl Drop for InFlightIo<'_> {
    fn drop(&mut self) {
        if self.in_flight {
            let overlapped_ptr = std::ptr::from_mut(self.overlapped.as_mut());
            // SAFETY: `self.dir_handle` is open and `overlapped_ptr` remains valid until drained.
            unsafe {
                let _ = CancelIoEx(self.dir_handle.raw(), Some(overlapped_ptr));
                let mut bytes = 0u32;
                let _ = GetOverlappedResult(self.dir_handle.raw(), overlapped_ptr, &mut bytes, true);
            }
            self.in_flight = false;
        }
    }
}

fn issue_watch(
    dir_handle: &OwnedHandle,
    io_event: &OwnedHandle,
    io: &mut InFlightIo<'_>,
    buffer: &mut [u32],
) -> Result<(), ScanError> {
    let notify_filter = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_LAST_WRITE;

    // SAFETY: `io_event` is a valid manual-reset event handle.
    unsafe {
        let _ = ResetEvent(io_event.raw());
    }
    *io.overlapped = OVERLAPPED {
        hEvent: io_event.raw(),
        ..Default::default()
    };

    let overlapped_ptr = std::ptr::from_mut(io.overlapped.as_mut());
    // SAFETY: `dir_handle` is an open overlapped directory handle, `buffer` is 4-byte aligned
    // and outlives the I/O via `InFlightIo`, and `overlapped_ptr` points to boxed `OVERLAPPED`.
    let res = unsafe {
        ReadDirectoryChangesW(
            dir_handle.raw(),
            buffer.as_mut_ptr().cast(),
            std::mem::size_of_val(buffer) as u32,
            false,
            notify_filter,
            None,
            Some(overlapped_ptr),
            None,
        )
    };

    match res {
        Ok(()) => {
            io.in_flight = true;
            Ok(())
        }
        Err(e) => {
            if WIN32_ERROR::from_error(&e) == Some(ERROR_IO_PENDING) {
                io.in_flight = true;
                Ok(())
            } else {
                Err(map_windows_error(&e))
            }
        }
    }
}

fn run_watcher_loop(
    dir_handle: &OwnedHandle,
    io_event: &OwnedHandle,
    abort_event: &OwnedHandle,
    abort_flag: &AtomicBool,
    debounce: Duration,
    on_change: Box<dyn Fn() + Send>,
    ready_tx: mpsc::SyncSender<Result<(), ScanError>>,
) {
    let mut buffer = vec![0u32; WATCH_BUFFER_WORDS];
    let mut io = InFlightIo {
        dir_handle,
        overlapped: Box::new(OVERLAPPED::default()),
        in_flight: false,
    };

    if let Err(err) = issue_watch(dir_handle, io_event, &mut io, &mut buffer) {
        let _ = ready_tx.send(Err(err));
        return;
    }
    let _ = ready_tx.send(Ok(()));

    let mut pending_change = false;
    let mut deadline: Option<Instant> = None;
    let mut exited_on_error = false;

    loop {
        if abort_flag.load(Ordering::Acquire) {
            break;
        }

        if !io.in_flight && issue_watch(dir_handle, io_event, &mut io, &mut buffer).is_err() {
            exited_on_error = true;
            break;
        }

        let timeout_ms = match deadline {
            Some(dl) => {
                let rem = dl.saturating_duration_since(Instant::now());
                u32::try_from(rem.as_millis()).unwrap_or(u32::MAX)
            }
            None => INFINITE,
        };

        let handles = [abort_event.raw(), io_event.raw()];
        // SAFETY: `handles` contains valid, live Win32 event handles.
        let wait_res = unsafe { WaitForMultipleObjects(&handles, false, timeout_ms) };

        if wait_res == WAIT_OBJECT_0 || abort_flag.load(Ordering::Acquire) {
            break;
        } else if wait_res == WAIT_EVENT(WAIT_OBJECT_0.0 + 1) {
            io.in_flight = false;
            let mut bytes_returned = 0u32;
            let overlapped_ptr = std::ptr::from_mut(io.overlapped.as_mut());
            // SAFETY: `io_event` was signaled, so the overlapped operation completed.
            let overlapped_res = unsafe {
                GetOverlappedResult(dir_handle.raw(), overlapped_ptr, &mut bytes_returned, false)
            };

            // `ERROR_NOTIFY_ENUM_DIR` means changes overflowed the kernel buffer; still refresh.
            let changed = match overlapped_res {
                Ok(()) => true,
                Err(e) => WIN32_ERROR::from_error(&e) == Some(ERROR_NOTIFY_ENUM_DIR),
            };
            if !changed {
                exited_on_error = true;
                break;
            }
            if debounce.is_zero() {
                on_change();
            } else {
                pending_change = true;
                deadline = Some(Instant::now() + debounce);
            }
        } else if wait_res == WAIT_TIMEOUT {
            if pending_change {
                pending_change = false;
                deadline = None;
                on_change();
            }
        } else {
            exited_on_error = true;
            break;
        }
    }

    if exited_on_error && !abort_flag.load(Ordering::Acquire) {
        on_change();
    }
}

/// Watches a single directory asynchronously via overlapped `ReadDirectoryChangesW`, coalescing
/// rapid bursts of filesystem changes before invoking a callback.
pub struct DirWatcher {
    dir_handle: Arc<OwnedHandle>,
    abort_event: Arc<OwnedHandle>,
    abort_flag: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl DirWatcher {
    /// Starts watching `path` on a background thread and invokes `on_change` after `debounce_ms`
    /// of quiescence following directory modifications.
    pub fn start(
        path: PathBuf,
        debounce_ms: u64,
        on_change: Box<dyn Fn() + Send>,
    ) -> Result<DirWatcher, ScanError> {
        validate_win32_path(&path)?;
        let wide_path = to_win32_long_path(&path);

        // SAFETY: `wide_path` is a valid NUL-terminated UTF-16 path.
        let raw_dir = unsafe {
            CreateFileW(
                PCWSTR(wide_path.as_ptr()),
                FILE_LIST_DIRECTORY.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED,
                None,
            )
        }
        .map_err(|e| map_windows_error(&e))?;
        let dir_handle = Arc::new(OwnedHandle(raw_dir));

        // SAFETY: Manual-reset unnamed event objects with initial state nonsignaled.
        let io_event = OwnedHandle(
            unsafe { CreateEventW(None, true, false, None) }.map_err(|e| map_windows_error(&e))?,
        );
        // SAFETY: Manual-reset unnamed event object with initial state nonsignaled.
        let abort_event = Arc::new(OwnedHandle(
            unsafe { CreateEventW(None, true, false, None) }.map_err(|e| map_windows_error(&e))?,
        ));
        let abort_flag = Arc::new(AtomicBool::new(false));

        let dir_clone = Arc::clone(&dir_handle);
        let abort_event_clone = Arc::clone(&abort_event);
        let abort_flag_clone = Arc::clone(&abort_flag);
        let debounce = Duration::from_millis(debounce_ms);

        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<(), ScanError>>(1);
        let thread = thread::spawn(move || {
            run_watcher_loop(
                &dir_clone,
                &io_event,
                &abort_event_clone,
                &abort_flag_clone,
                debounce,
                on_change,
                ready_tx,
            );
        });

        match ready_rx.recv() {
            Ok(Ok(())) => Ok(DirWatcher {
                dir_handle,
                abort_event,
                abort_flag,
                thread: Some(thread),
            }),
            Ok(Err(err)) => {
                let _ = thread.join();
                Err(err)
            }
            Err(_) => {
                let _ = thread.join();
                Err(ScanError::Io(0))
            }
        }
    }
}

impl Drop for DirWatcher {
    fn drop(&mut self) {
        self.abort_flag.store(true, Ordering::Release);
        // SAFETY: `self.abort_event` and `self.dir_handle` remain valid until after `thread.join()`.
        unsafe {
            let _ = SetEvent(self.abort_event.raw());
            let _ = CancelIoEx(self.dir_handle.raw(), None);
        }
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    #[test]
    fn test_watcher_coalesces_burst_and_stops_cleanly() {
        let dir = tempfile::tempdir().expect("create tempdir");
        let count = Arc::new(AtomicUsize::new(0));
        let count_cb = Arc::clone(&count);

        let watcher = DirWatcher::start(
            dir.path().to_path_buf(),
            80,
            Box::new(move || {
                count_cb.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("DirWatcher::start should succeed");

        for i in 0..5 {
            std::fs::write(dir.path().join(format!("burst_{i}.txt")), b"payload")
                .expect("write burst file");
        }

        let wait_start = Instant::now();
        while count.load(Ordering::SeqCst) == 0 && wait_start.elapsed() < Duration::from_millis(1000)
        {
            std::thread::sleep(Duration::from_millis(15));
        }

        // Wait past debounce window to ensure no extra uncoalesced callbacks fire.
        std::thread::sleep(Duration::from_millis(150));

        let fired = count.load(Ordering::SeqCst);
        assert!(
            (1..=2).contains(&fired),
            "expected burst of 5 file creations to coalesce into 1-2 notifications, got {fired}"
        );

        let drop_start = Instant::now();
        drop(watcher);
        let drop_elapsed = drop_start.elapsed();
        assert!(
            drop_elapsed < Duration::from_millis(500),
            "DirWatcher::drop took too long: {drop_elapsed:?}"
        );
    }

    #[test]
    fn test_watcher_invokes_on_change_when_watched_dir_deleted() {
        let parent = tempfile::tempdir().expect("create parent tempdir");
        let watched = parent.path().join("watched_sub");
        std::fs::create_dir(&watched).expect("create watched subdir");

        let count = Arc::new(AtomicUsize::new(0));
        let count_cb = Arc::clone(&count);

        let watcher = DirWatcher::start(
            watched.clone(),
            120,
            Box::new(move || {
                count_cb.fetch_add(1, Ordering::SeqCst);
            }),
        )
        .expect("DirWatcher::start should succeed");

        std::fs::remove_dir(&watched).expect("delete watched directory");

        let wait_start = Instant::now();
        while count.load(Ordering::SeqCst) == 0 && wait_start.elapsed() < Duration::from_millis(1500)
        {
            std::thread::sleep(Duration::from_millis(15));
        }

        assert!(
            count.load(Ordering::SeqCst) >= 1,
            "DirWatcher must invoke on_change when the watched directory is deleted"
        );
        drop(watcher);
    }
}
