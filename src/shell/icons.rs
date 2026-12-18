use std::collections::{HashMap, HashSet, VecDeque};
use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{HWND, LPARAM, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DeleteObject, GetDC, GetDIBits, GetObjectW, ReleaseDC, BITMAP, BITMAPINFO, BITMAPINFOHEADER,
    BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL};
use windows::Win32::UI::Shell::{
    IShellItemImageFactory, SHCreateItemFromParsingName, SHGetFileInfoW, SHFILEINFOW,
    SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
use windows_core::PCWSTR;

use crate::shell::{ensure_filesystem_path, to_wide_null, StaComGuard};

const THUMB_LRU_CAPACITY: usize = 512;
const PATH_SYS_INDEX_CAPACITY: usize = 4096;
const WORKER_THREAD_COUNT: usize = 2;

/// Standardized icon and thumbnail pixel size buckets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum IconSizeBucket {
    Small16,
    Medium32,
    Large48,
    ExtraLarge96,
    Jumbo256,
}

impl IconSizeBucket {
    pub const fn pixels(self) -> u32 {
        match self {
            Self::Small16 => 16,
            Self::Medium32 => 32,
            Self::Large48 => 48,
            Self::ExtraLarge96 => 96,
            Self::Jumbo256 => 256,
        }
    }

    pub fn from_dip_and_dpi(dip: f32, dpi: u32) -> Self {
        let px = (dip * (dpi as f32 / 96.0)).round() as u32;
        if px <= 20 {
            Self::Small16
        } else if px <= 38 {
            Self::Medium32
        } else if px <= 64 {
            Self::Large48
        } else if px <= 128 {
            Self::ExtraLarge96
        } else {
            Self::Jumbo256
        }
    }
}

/// Decoded top-down 32-bit BGRA bitmap ready for Direct2D `ID2D1Bitmap` upload.
#[derive(Debug, Clone)]
pub struct BgraImage {
    pub id: u64,
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

struct LruNode<K, V> {
    key: K,
    val: V,
    prev: Option<usize>,
    next: Option<usize>,
}

/// Bounded O(1) LRU cache backed by a slab `Vec` + index `HashMap`.
struct LruCache<K, V> {
    cap: usize,
    map: HashMap<K, usize>,
    nodes: Vec<Option<LruNode<K, V>>>,
    free: Vec<usize>,
    head: Option<usize>,
    tail: Option<usize>,
}

impl<K: Eq + std::hash::Hash + Clone, V: Clone> LruCache<K, V> {
    fn new(cap: usize) -> Self {
        Self {
            cap: cap.max(1),
            map: HashMap::with_capacity(cap.min(512)),
            nodes: Vec::with_capacity(cap.min(512)),
            free: Vec::new(),
            head: None,
            tail: None,
        }
    }

    fn detach(&mut self, idx: usize) {
        let (prev, next) = {
            let n = self.nodes[idx].as_ref().expect("valid node");
            (n.prev, n.next)
        };
        match prev {
            Some(p) => {
                if let Some(pn) = self.nodes[p].as_mut() {
                    pn.next = next;
                }
            }
            None => self.head = next,
        }
        match next {
            Some(nx) => {
                if let Some(nn) = self.nodes[nx].as_mut() {
                    nn.prev = prev;
                }
            }
            None => self.tail = prev,
        }
        if let Some(n) = self.nodes[idx].as_mut() {
            n.prev = None;
            n.next = None;
        }
    }

    fn push_front(&mut self, idx: usize) {
        let old_head = self.head;
        if let Some(n) = self.nodes[idx].as_mut() {
            n.prev = None;
            n.next = old_head;
        }
        if let Some(h) = old_head {
            if let Some(hn) = self.nodes[h].as_mut() {
                hn.prev = Some(idx);
            }
        } else {
            self.tail = Some(idx);
        }
        self.head = Some(idx);
    }

    fn get(&mut self, key: &K) -> Option<V> {
        let idx = *self.map.get(key)?;
        self.detach(idx);
        self.push_front(idx);
        self.nodes[idx].as_ref().map(|n| n.val.clone())
    }

    fn insert(&mut self, key: K, val: V) {
        if let Some(&idx) = self.map.get(&key) {
            if let Some(n) = self.nodes[idx].as_mut() {
                n.val = val;
            }
            self.detach(idx);
            self.push_front(idx);
            return;
        }

        if self.map.len() >= self.cap {
            if let Some(evict_idx) = self.tail {
                self.detach(evict_idx);
                if let Some(old) = self.nodes[evict_idx].take() {
                    self.map.remove(&old.key);
                }
                self.free.push(evict_idx);
            }
        }

        let idx = if let Some(slot) = self.free.pop() {
            self.nodes[slot] = Some(LruNode {
                key: key.clone(),
                val,
                prev: None,
                next: None,
            });
            slot
        } else {
            let slot = self.nodes.len();
            self.nodes.push(Some(LruNode {
                key: key.clone(),
                val,
                prev: None,
                next: None,
            }));
            slot
        };

        self.map.insert(key, idx);
        self.push_front(idx);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct RequestKey {
    path: PathBuf,
    size: IconSizeBucket,
    icon_only: bool,
    scope_id: Option<u64>,
}

struct WorkerRequest {
    path: PathBuf,
    size: IconSizeBucket,
    icon_only: bool,
    is_dir: bool,
    sys_icon_index: Option<i32>,
    scope_id: Option<u64>,
    generation: u64,
    notify_hwnd: usize,
    notify_msg: u32,
}

struct CacheInner {
    sys_icons: HashMap<(i32, IconSizeBucket), Arc<BgraImage>>,
    path_sys_indices: LruCache<PathBuf, i32>,
    thumbnails: LruCache<(PathBuf, IconSizeBucket), Arc<BgraImage>>,
    scope_min_gens: HashMap<u64, u64>,
    queue: VecDeque<WorkerRequest>,
    in_flight: HashSet<RequestKey>,
    shutdown: bool,
}

fn rebuild_in_flight(inner: &mut CacheInner) {
    inner.in_flight.clear();
    for req in &inner.queue {
        inner.in_flight.insert(RequestKey {
            path: req.path.clone(),
            size: req.size,
            icon_only: req.icon_only,
            scope_id: req.scope_id,
        });
    }
}

fn is_request_cancelled(
    inner: &CacheInner,
    global_gen: u64,
    scope_id: Option<u64>,
    req_gen: u64,
) -> bool {
    if req_gen < global_gen {
        return true;
    }
    if let Some(sid) = scope_id {
        match inner.scope_min_gens.get(&sid) {
            Some(&min_gen) => req_gen < min_gen,
            None => true,
        }
    } else {
        false
    }
}

struct SharedState {
    generation: AtomicU64,
    next_image_id: AtomicU64,
    inner: Mutex<CacheInner>,
    condvar: Condvar,
}

/// Thread-safe system icon cache `(sys_icon_index, size_bucket)` and bounded 512-entry LRU BGRA
/// thumbnail cache backed by a dedicated STA COM worker pool.
pub struct IconAndThumbCache {
    state: Arc<SharedState>,
    workers: Vec<JoinHandle<()>>,
}

impl Default for IconAndThumbCache {
    fn default() -> Self {
        Self::new()
    }
}

impl IconAndThumbCache {
    pub fn new() -> Self {
        Self::with_worker_count(WORKER_THREAD_COUNT)
    }

    fn with_worker_count(worker_count: usize) -> Self {
        let state = Arc::new(SharedState {
            generation: AtomicU64::new(1),
            next_image_id: AtomicU64::new(1),
            inner: Mutex::new(CacheInner {
                sys_icons: HashMap::new(),
                path_sys_indices: LruCache::new(PATH_SYS_INDEX_CAPACITY),
                thumbnails: LruCache::new(THUMB_LRU_CAPACITY),
                scope_min_gens: HashMap::new(),
                queue: VecDeque::new(),
                in_flight: HashSet::new(),
                shutdown: false,
            }),
            condvar: Condvar::new(),
        });

        let mut workers = Vec::with_capacity(worker_count);
        for idx in 0..worker_count {
            let shared = Arc::clone(&state);
            let handle = thread::Builder::new()
                .name(format!("shell-thumb-sta-{idx}"))
                .spawn(move || worker_loop(shared))
                .expect("failed to spawn STA thumbnail worker");
            workers.push(handle);
        }

        Self { state, workers }
    }

    pub fn current_generation(&self) -> u64 {
        self.state.generation.load(Ordering::Acquire)
    }

    /// Advances the monotonic generation token, canceling any older queued extraction requests.
    pub fn bump_generation(&self) -> u64 {
        let mut guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        let new_gen = self.state.generation.fetch_add(1, Ordering::AcqRel) + 1;
        guard.queue.retain(|req| req.generation >= new_gen);
        rebuild_in_flight(&mut guard);
        new_gen
    }

    /// Sets the minimum valid generation for `scope_id` (tab) and cancels older queued requests
    /// belonging only to that scope without disturbing other tabs.
    pub fn set_scope_min_generation(&self, scope_id: u64, min_generation: u64) {
        let mut guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        let entry = guard.scope_min_gens.entry(scope_id).or_insert(0);
        if min_generation > *entry {
            *entry = min_generation;
        }
        let effective_min = *entry;
        guard
            .queue
            .retain(|req| req.scope_id != Some(scope_id) || req.generation >= effective_min);
        rebuild_in_flight(&mut guard);
    }

    /// Drops `scope_id` (tab closed) and cancels all queued/in-flight requests for that scope.
    pub fn drop_scope(&self, scope_id: u64) {
        let mut guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        guard.scope_min_gens.remove(&scope_id);
        guard.queue.retain(|req| req.scope_id != Some(scope_id));
        rebuild_in_flight(&mut guard);
    }

    /// Queries the Windows shell system icon list index for `path`.
    pub fn query_sys_icon_index(&self, path: &Path, is_dir: bool) -> Option<i32> {
        if ensure_filesystem_path(path).is_err() {
            return None;
        }
        query_sys_icon_index_win32(path, is_dir)
    }

    pub fn get_cached_icon(
        &self,
        sys_icon_index: i32,
        size: IconSizeBucket,
    ) -> Option<Arc<BgraImage>> {
        let guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        guard.sys_icons.get(&(sys_icon_index, size)).cloned()
    }

    /// Retrieves a cached system-icon bitmap for `path` if its `sys_icon_index` has been resolved.
    pub fn get_cached_icon_for_path(
        &self,
        path: &Path,
        size: IconSizeBucket,
    ) -> Option<Arc<BgraImage>> {
        let mut guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        let idx = guard.path_sys_indices.get(&path.to_path_buf())?;
        guard.sys_icons.get(&(idx, size)).cloned()
    }

    pub fn get_cached_thumbnail(&self, path: &Path, size: IconSizeBucket) -> Option<Arc<BgraImage>> {
        let mut guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        guard.thumbnails.get(&(path.to_path_buf(), size))
    }

    /// Enqueues a non-blocking thumbnail extraction request on the STA COM worker pool.
    pub fn request_thumbnail(
        &self,
        path: &Path,
        size: IconSizeBucket,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        self.enqueue_request(
            path,
            size,
            false,
            false,
            None,
            None,
            generation,
            notify_hwnd,
            notify_msg,
        );
    }

    /// Enqueues a scoped non-blocking thumbnail extraction request bound to `scope_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn request_thumbnail_scoped(
        &self,
        path: &Path,
        size: IconSizeBucket,
        scope_id: u64,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        self.enqueue_request(
            path,
            size,
            false,
            false,
            None,
            Some(scope_id),
            generation,
            notify_hwnd,
            notify_msg,
        );
    }

    /// Enqueues a non-blocking system-icon-only extraction request on the STA COM worker pool.
    pub fn request_icon(
        &self,
        path: &Path,
        sys_icon_index: Option<i32>,
        size: IconSizeBucket,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        self.enqueue_request(
            path,
            size,
            true,
            false,
            sys_icon_index,
            None,
            generation,
            notify_hwnd,
            notify_msg,
        );
    }

    /// Enqueues a non-blocking system-icon-only extraction request for `path` (resolving
    /// `sys_icon_index` on the worker thread so same-type files share a single bitmap).
    pub fn request_icon_for_path(
        &self,
        path: &Path,
        size: IconSizeBucket,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        self.enqueue_request(
            path,
            size,
            true,
            path.is_dir(),
            None,
            None,
            generation,
            notify_hwnd,
            notify_msg,
        );
    }

    /// Enqueues a scoped non-blocking system-icon-only extraction request bound to `scope_id`.
    #[allow(clippy::too_many_arguments)]
    pub fn request_icon_for_path_scoped(
        &self,
        path: &Path,
        is_dir: bool,
        sys_icon_index: Option<i32>,
        size: IconSizeBucket,
        scope_id: u64,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        self.enqueue_request(
            path,
            size,
            true,
            is_dir,
            sys_icon_index,
            Some(scope_id),
            generation,
            notify_hwnd,
            notify_msg,
        );
    }

    /// Prefetches thumbnails for a batch of visible/adjacent viewport paths.
    pub fn prefetch_window(
        &self,
        paths: &[PathBuf],
        size: IconSizeBucket,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        for path in paths {
            self.request_thumbnail(path, size, generation, notify_hwnd, notify_msg);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn enqueue_request(
        &self,
        path: &Path,
        size: IconSizeBucket,
        icon_only: bool,
        is_dir: bool,
        sys_icon_index: Option<i32>,
        scope_id: Option<u64>,
        generation: u64,
        notify_hwnd: Option<HWND>,
        notify_msg: u32,
    ) {
        if ensure_filesystem_path(path).is_err() {
            return;
        }
        let global_gen = self.current_generation();
        if generation < global_gen {
            return;
        }

        let key = RequestKey {
            path: path.to_path_buf(),
            size,
            icon_only,
            scope_id,
        };

        let mut guard = self.state.inner.lock().expect("icon cache mutex poisoned");
        if guard.shutdown {
            return;
        }
        if let Some(sid) = scope_id {
            guard.scope_min_gens.entry(sid).or_insert(0);
        }
        if is_request_cancelled(&guard, self.current_generation(), scope_id, generation) {
            return;
        }
        if icon_only {
            let cached_idx = sys_icon_index.or_else(|| guard.path_sys_indices.get(&key.path));
            if let Some(idx) = cached_idx {
                if guard.sys_icons.contains_key(&(idx, size)) {
                    guard.path_sys_indices.insert(key.path, idx);
                    return;
                }
            }
        } else if guard.thumbnails.get(&(key.path.clone(), size)).is_some() {
            return;
        }
        if !guard.in_flight.insert(key.clone()) {
            return;
        }

        guard.queue.push_back(WorkerRequest {
            path: key.path,
            size,
            icon_only,
            is_dir,
            sys_icon_index,
            scope_id,
            generation,
            notify_hwnd: notify_hwnd.map(|h| h.0 as usize).unwrap_or(0),
            notify_msg,
        });
        self.state.condvar.notify_one();
    }
}

impl Drop for IconAndThumbCache {
    fn drop(&mut self) {
        {
            let mut guard = self
                .state
                .inner
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            guard.shutdown = true;
            guard.queue.clear();
            guard.in_flight.clear();
        }
        self.state.condvar.notify_all();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

fn post_notify(notify_hwnd: usize, notify_msg: u32, generation: u64) {
    if notify_hwnd != 0 && notify_msg != 0 {
        let hwnd = HWND(notify_hwnd as *mut c_void);
        unsafe {
            let _ = PostMessageW(
                Some(hwnd),
                notify_msg,
                WPARAM(generation as usize),
                LPARAM(0),
            );
        }
    }
}

fn worker_loop(shared: Arc<SharedState>) {
    let _com = StaComGuard::init();

    loop {
        let req = {
            let mut guard = shared.inner.lock().expect("icon cache mutex poisoned");
            while !guard.shutdown && guard.queue.is_empty() {
                guard = shared
                    .condvar
                    .wait(guard)
                    .expect("icon cache condvar poisoned");
            }
            if guard.shutdown {
                return;
            }
            let req = guard.queue.pop_front().expect("queue non-empty");
            let key = RequestKey {
                path: req.path.clone(),
                size: req.size,
                icon_only: req.icon_only,
                scope_id: req.scope_id,
            };
            guard.in_flight.remove(&key);
            if is_request_cancelled(
                &guard,
                shared.generation.load(Ordering::Acquire),
                req.scope_id,
                req.generation,
            ) {
                continue;
            }
            req
        };

        let resolved_sys_idx = if req.icon_only {
            let sys_idx = req
                .sys_icon_index
                .or_else(|| query_sys_icon_index_win32(&req.path, req.is_dir));
            if let Some(idx) = sys_idx {
                let mut guard = shared.inner.lock().expect("icon cache mutex poisoned");
                if is_request_cancelled(
                    &guard,
                    shared.generation.load(Ordering::Acquire),
                    req.scope_id,
                    req.generation,
                ) {
                    continue;
                }
                if guard.sys_icons.contains_key(&(idx, req.size)) {
                    guard.path_sys_indices.insert(req.path.clone(), idx);
                    drop(guard);
                    post_notify(req.notify_hwnd, req.notify_msg, req.generation);
                    continue;
                }
            }
            sys_idx
        } else {
            let mut guard = shared.inner.lock().expect("icon cache mutex poisoned");
            if is_request_cancelled(
                &guard,
                shared.generation.load(Ordering::Acquire),
                req.scope_id,
                req.generation,
            ) {
                continue;
            }
            if guard
                .thumbnails
                .get(&(req.path.clone(), req.size))
                .is_some()
            {
                drop(guard);
                post_notify(req.notify_hwnd, req.notify_msg, req.generation);
                continue;
            }
            None
        };

        if let Some((w, h, pixels)) = extract_shell_image_bgra(&req.path, req.size, req.icon_only) {
            let id = shared.next_image_id.fetch_add(1, Ordering::Relaxed);
            let image = Arc::new(BgraImage {
                id,
                width: w,
                height: h,
                pixels,
            });

            {
                let mut guard = shared.inner.lock().expect("icon cache mutex poisoned");
                if is_request_cancelled(
                    &guard,
                    shared.generation.load(Ordering::Acquire),
                    req.scope_id,
                    req.generation,
                ) {
                    continue;
                }
                if req.icon_only {
                    if let Some(sys_idx) = resolved_sys_idx {
                        guard
                            .sys_icons
                            .entry((sys_idx, req.size))
                            .or_insert_with(|| Arc::clone(&image));
                        guard.path_sys_indices.insert(req.path.clone(), sys_idx);
                    }
                } else {
                    guard
                        .thumbnails
                        .insert((req.path.clone(), req.size), Arc::clone(&image));
                }
            }

            post_notify(req.notify_hwnd, req.notify_msg, req.generation);
        }
    }
}

fn query_sys_icon_index_win32(path: &Path, is_dir: bool) -> Option<i32> {
    let wide = to_wide_null(path.as_os_str());
    let mut sfi = SHFILEINFOW::default();

    let res = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            Default::default(),
            Some(&mut sfi),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX,
        )
    };
    if res != 0 && sfi.iIcon >= 0 {
        return Some(sfi.iIcon);
    }

    let attrs = if is_dir {
        FILE_ATTRIBUTE_DIRECTORY
    } else {
        FILE_ATTRIBUTE_NORMAL
    };
    let mut sfi_fallback = SHFILEINFOW::default();
    let res_fallback = unsafe {
        SHGetFileInfoW(
            PCWSTR(wide.as_ptr()),
            attrs,
            Some(&mut sfi_fallback),
            std::mem::size_of::<SHFILEINFOW>() as u32,
            SHGFI_SYSICONINDEX | SHGFI_USEFILEATTRIBUTES,
        )
    };
    if res_fallback != 0 && sfi_fallback.iIcon >= 0 {
        Some(sfi_fallback.iIcon)
    } else {
        None
    }
}

struct OwnedHBitmap(HBITMAP);

impl Drop for OwnedHBitmap {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = DeleteObject(HGDIOBJ(self.0 .0));
            }
        }
    }
}

struct ScreenDcGuard(HDC);

impl Drop for ScreenDcGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = ReleaseDC(None, self.0);
            }
        }
    }
}

fn extract_shell_image_bgra(
    path: &Path,
    size: IconSizeBucket,
    icon_only: bool,
) -> Option<(u32, u32, Vec<u8>)> {
    let wide = to_wide_null(path.as_os_str());
    let factory: IShellItemImageFactory =
        unsafe { SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None) }.ok()?;

    let px = size.pixels() as i32;
    let dim = SIZE { cx: px, cy: px };
    let flags = if icon_only {
        SIIGBF_RESIZETOFIT | SIIGBF_ICONONLY
    } else {
        SIIGBF_RESIZETOFIT
    };

    let hbmp = unsafe { factory.GetImage(dim, flags) }
        .or_else(|_| unsafe { factory.GetImage(dim, SIIGBF_RESIZETOFIT | SIIGBF_ICONONLY) })
        .ok()?;
    let hbmp_guard = OwnedHBitmap(hbmp);

    let mut bmp = BITMAP::default();
    let got_obj = unsafe {
        GetObjectW(
            HGDIOBJ(hbmp_guard.0 .0),
            std::mem::size_of::<BITMAP>() as i32,
            Some((&mut bmp as *mut BITMAP).cast()),
        )
    };
    if got_obj == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 {
        return None;
    }

    let width = bmp.bmWidth as u32;
    let height = bmp.bmHeight as u32;
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: width as i32,
            biHeight: -(height as i32), // Top-down DIB
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };

    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let hdc = ScreenDcGuard(unsafe { GetDC(None) });
    if hdc.0.is_invalid() {
        return None;
    }

    let lines = unsafe {
        GetDIBits(
            hdc.0,
            hbmp_guard.0,
            0,
            height,
            Some(pixels.as_mut_ptr().cast()),
            &mut bmi,
            DIB_RGB_COLORS,
        )
    };
    if lines == 0 {
        return None;
    }

    // Some legacy 24-bit shell icons leave alpha byte 0 across all pixels; promote non-zero RGB
    // pixels to opaque alpha so D2D premultiplied blending renders them properly.
    if pixels.as_chunks::<4>().0.iter().all(|px| px[3] == 0) && pixels.iter().any(|&b| b != 0) {
        for px in pixels.as_chunks_mut::<4>().0 {
            if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                px[3] = 255;
            }
        }
    }

    Some((width, height, pixels))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn test_icon_index_and_thumbnail_extraction() {
        let dir = tempfile::tempdir().expect("tempdir");
        let txt_path = dir.path().join("sample.txt");
        std::fs::write(&txt_path, b"hello rust explorer").expect("write sample.txt");

        let cache = IconAndThumbCache::new();
        let icon_idx = cache
            .query_sys_icon_index(&txt_path, false)
            .expect("query_sys_icon_index should return valid index");
        assert!(icon_idx >= 0, "sys_icon_index should be non-negative");

        let gen = cache.current_generation();
        cache.request_thumbnail(&txt_path, IconSizeBucket::Large48, gen, None, 0);
        cache.request_icon(&txt_path, Some(icon_idx), IconSizeBucket::Large48, gen, None, 0);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut thumb = None;
        let mut icon = None;
        while Instant::now() < deadline {
            if thumb.is_none() {
                thumb = cache.get_cached_thumbnail(&txt_path, IconSizeBucket::Large48);
            }
            if icon.is_none() {
                icon = cache.get_cached_icon(icon_idx, IconSizeBucket::Large48);
            }
            if thumb.is_some() && icon.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let img = thumb.expect("worker should extract BGRA thumbnail within timeout");
        assert!(img.width > 0 && img.height > 0);
        assert_eq!(img.pixels.len(), (img.width * img.height * 4) as usize);
        assert!(
            img.pixels.iter().any(|&b| b != 0),
            "BGRA pixel buffer must contain non-zero pixel data"
        );
        let icon_img = icon.expect("system icon cache should populate (sys_icon_index, size_bucket)");
        assert!(icon_img.width > 0 && icon_img.height > 0);
    }

    #[test]
    fn test_lru_cache_eviction_and_generation_bump() {
        let mut lru = LruCache::new(2);
        lru.insert("a", 1);
        lru.insert("b", 2);
        assert_eq!(lru.get(&"a"), Some(1)); // "b" is now LRU
        lru.insert("c", 3); // evicts "b"
        assert_eq!(lru.get(&"b"), None);
        assert_eq!(lru.get(&"a"), Some(1));
        assert_eq!(lru.get(&"c"), Some(3));

        let cache = IconAndThumbCache::new();
        let g1 = cache.current_generation();
        let g2 = cache.bump_generation();
        assert_eq!(g2, g1 + 1);
    }

    #[test]
    fn test_bump_generation_clears_stale_inflight_and_allows_reenqueue() {
        let dir = tempfile::tempdir().expect("tempdir");
        let txt_path = dir.path().join("sample.txt");
        std::fs::write(&txt_path, b"hello").expect("write sample.txt");

        let cache = IconAndThumbCache::with_worker_count(0);
        let g1 = cache.current_generation();
        cache.request_thumbnail(&txt_path, IconSizeBucket::Large48, g1, None, 0);

        let g2 = cache.bump_generation();
        cache.request_thumbnail(&txt_path, IconSizeBucket::Large48, g2, None, 0);

        let (queue_len, first_gen, in_flight_len) = {
            let guard = cache.state.inner.lock().expect("lock");
            (
                guard.queue.len(),
                guard.queue.front().map(|r| r.generation),
                guard.in_flight.len(),
            )
        };
        assert_eq!(
            queue_len, 1,
            "stale gen-1 request should be pruned and gen-2 request enqueued"
        );
        assert_eq!(first_gen, Some(g2));
        assert_eq!(in_flight_len, 1);
    }

    #[test]
    fn test_scoped_generation_cancels_only_target_tab_and_drop_scope_clears() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a_path = dir.path().join("tab_a.txt");
        let b_path = dir.path().join("tab_b.txt");
        std::fs::write(&a_path, b"a").expect("write a");
        std::fs::write(&b_path, b"b").expect("write b");

        let cache = IconAndThumbCache::with_worker_count(0);
        cache.request_thumbnail_scoped(&a_path, IconSizeBucket::Large48, 1, 1, None, 0);
        cache.request_thumbnail_scoped(&b_path, IconSizeBucket::Large48, 2, 1, None, 0);

        // Bumping Tab A (scope 1) cancels only Tab A's gen-1 request; Tab B remains intact.
        cache.set_scope_min_generation(1, 2);
        {
            let guard = cache.state.inner.lock().expect("lock");
            assert_eq!(guard.queue.len(), 1);
            assert_eq!(guard.queue.front().map(|r| r.scope_id), Some(Some(2)));
            assert_eq!(guard.in_flight.len(), 1);
        }

        // Enqueue gen-2 for Tab A, then drop_scope(1) -> only Tab B remains.
        cache.request_thumbnail_scoped(&a_path, IconSizeBucket::Large48, 1, 2, None, 0);
        cache.drop_scope(1);
        {
            let guard = cache.state.inner.lock().expect("lock");
            assert_eq!(guard.queue.len(), 1);
            assert_eq!(guard.queue.front().map(|r| r.scope_id), Some(Some(2)));
            assert_eq!(guard.in_flight.len(), 1);
        }
    }

    #[test]
    fn test_request_icon_for_path_shares_sys_icon_across_same_type() {
        let dir = tempfile::tempdir().expect("tempdir");
        let a_txt = dir.path().join("alpha.txt");
        let b_txt = dir.path().join("beta.txt");
        std::fs::write(&a_txt, b"alpha").expect("write alpha");
        std::fs::write(&b_txt, b"beta").expect("write beta");

        let cache = IconAndThumbCache::new();
        let gen = cache.current_generation();
        cache.request_icon_for_path(&a_txt, IconSizeBucket::Small16, gen, None, 0);
        cache.request_icon_for_path(&b_txt, IconSizeBucket::Small16, gen, None, 0);

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut img_a = None;
        let mut img_b = None;
        while Instant::now() < deadline {
            if img_a.is_none() {
                img_a = cache.get_cached_icon_for_path(&a_txt, IconSizeBucket::Small16);
            }
            if img_b.is_none() {
                img_b = cache.get_cached_icon_for_path(&b_txt, IconSizeBucket::Small16);
            }
            if img_a.is_some() && img_b.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }

        let ia = img_a.expect("alpha.txt icon should be cached");
        let ib = img_b.expect("beta.txt icon should be cached");
        assert!(
            Arc::ptr_eq(&ia, &ib),
            "two .txt files should share the same cached system icon bitmap"
        );
        assert!(
            cache.get_cached_thumbnail(&a_txt, IconSizeBucket::Small16).is_none(),
            "sys_icon tier must not pollute the 512-entry per-path thumbnail LRU"
        );
    }
}
