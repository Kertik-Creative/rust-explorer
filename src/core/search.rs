use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{RecvTimeoutError, SendTimeoutError, Sender};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{
    FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW,
    FIND_FIRST_EX_LARGE_FETCH, WIN32_FIND_DATAW,
};
use windows_core::PCWSTR;

use crate::core::snapshot::{split_stem_ext, DirSnapshot, EntryFlags};

const BATCH_ITEM_LIMIT: usize = 256;
const BATCH_FLUSH_INTERVAL: Duration = Duration::from_millis(30);

/// A single parsed text/wildcard term from a search query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchTerm {
    Substring(String),
    Glob(String),
}

/// Entry kind filter (`kind:file` or `kind:folder`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum KindFilter {
    File,
    Folder,
}

/// Structured representation of a parsed search query.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchQuery {
    pub text_terms: Vec<SearchTerm>,
    pub ext: Option<String>,
    pub min_size: Option<u64>,
    pub max_size: Option<u64>,
    pub kind: Option<KindFilter>,
}

/// Handle to a running background recursive search.
pub struct SearchHandle {
    generation: u64,
    cancel: Arc<AtomicBool>,
    workers: Vec<JoinHandle<()>>,
}

impl SearchHandle {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Release);
    }

    pub fn join(self) {
        for handle in self.workers {
            let _ = handle.join();
        }
    }
}

fn tokenize_query(raw: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for ch in raw.chars() {
        if ch == '"' {
            in_quotes = !in_quotes;
        } else if ch.is_whitespace() && !in_quotes {
            if !current.is_empty() {
                tokens.push(std::mem::take(&mut current));
            }
        } else {
            current.push(ch);
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

fn parse_size_value(raw: &str) -> Option<u64> {
    let s = raw.trim();
    if s.is_empty() {
        return None;
    }
    let digit_end = s
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(s.len());
    if digit_end == 0 {
        return None;
    }
    let num: u64 = s[..digit_end].parse().ok()?;
    let unit = s[digit_end..].trim().to_ascii_lowercase();
    let mult: u64 = match unit.as_str() {
        "" | "b" => 1,
        "k" | "kb" | "kib" => 1024,
        "m" | "mb" | "mib" => 1024 * 1024,
        "g" | "gb" | "gib" => 1024 * 1024 * 1024,
        "t" | "tb" | "tib" => 1024 * 1024 * 1024 * 1024,
        _ => return None,
    };
    num.checked_mul(mult)
}

fn parse_size_filter(spec: &str) -> Option<(Option<u64>, Option<u64>)> {
    let s = spec.trim();
    if let Some((lhs, rhs)) = s.split_once("..") {
        let min = if lhs.is_empty() {
            None
        } else {
            Some(parse_size_value(lhs)?)
        };
        let max = if rhs.is_empty() {
            None
        } else {
            Some(parse_size_value(rhs)?)
        };
        if min.is_none() && max.is_none() {
            return None;
        }
        return Some((min, max));
    }

    if let Some(rest) = s.strip_prefix(">=") {
        return Some((Some(parse_size_value(rest)?), None));
    }
    if let Some(rest) = s.strip_prefix("<=") {
        return Some((None, Some(parse_size_value(rest)?)));
    }
    if let Some(rest) = s.strip_prefix('>') {
        let val = parse_size_value(rest)?;
        return if val == u64::MAX {
            Some((Some(1), Some(0)))
        } else {
            Some((Some(val + 1), None))
        };
    }
    if let Some(rest) = s.strip_prefix('<') {
        let val = parse_size_value(rest)?;
        return if val == 0 {
            Some((Some(1), Some(0)))
        } else {
            Some((None, Some(val - 1)))
        };
    }

    let rest = s.strip_prefix('=').unwrap_or(s);
    let val = parse_size_value(rest)?;
    Some((Some(val), Some(val)))
}

/// Parses a search bar query string into structured filters and text terms.
pub fn parse_search_query(raw: &str) -> SearchQuery {
    let mut query = SearchQuery::default();

    for token in tokenize_query(raw) {
        if let Some((key, val)) = token.split_once(':') {
            let key_lower = key.to_ascii_lowercase();
            match key_lower.as_str() {
                "ext" => {
                    let trimmed = val.trim_start_matches('.');
                    if !trimmed.is_empty() {
                        query.ext = Some(trimmed.to_ascii_lowercase());
                    }
                    continue;
                }
                "kind" => match val.to_ascii_lowercase().as_str() {
                    "file" | "files" => {
                        query.kind = Some(KindFilter::File);
                        continue;
                    }
                    "folder" | "folders" | "dir" | "dirs" | "directory" => {
                        query.kind = Some(KindFilter::Folder);
                        continue;
                    }
                    _ => {}
                },
                "size" => {
                    if let Some((min_s, max_s)) = parse_size_filter(val) {
                        if let Some(min_v) = min_s {
                            query.min_size =
                                Some(query.min_size.map_or(min_v, |prev| prev.max(min_v)));
                        }
                        if let Some(max_v) = max_s {
                            query.max_size =
                                Some(query.max_size.map_or(max_v, |prev| prev.min(max_v)));
                        }
                        continue;
                    }
                }
                _ => {}
            }
        }

        let lower = token.to_lowercase();
        if lower.contains('*') || lower.contains('?') {
            query.text_terms.push(SearchTerm::Glob(lower));
        } else {
            query.text_terms.push(SearchTerm::Substring(lower));
        }
    }

    query
}

#[inline]
fn glob_match_ascii(pat: &[u8], txt: &[u8]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut match_ti) = (None, 0usize);

    while ti < txt.len() {
        let tc = txt[ti].to_ascii_lowercase();
        if pi < pat.len() && (pat[pi] == b'?' || pat[pi].to_ascii_lowercase() == tc) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == b'*' {
            star_pi = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == b'*' {
        pi += 1;
    }
    pi == pat.len()
}

fn glob_match_chars(pat: &[char], txt: &[char]) -> bool {
    let (mut pi, mut ti) = (0usize, 0usize);
    let (mut star_pi, mut match_ti) = (None, 0usize);

    while ti < txt.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == txt[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_pi = Some(pi);
            match_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            match_ti += 1;
            ti = match_ti;
        } else {
            return false;
        }
    }

    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

#[inline]
fn contains_ascii_ignore_case(haystack: &[u8], needle: &[u8]) -> bool {
    if needle.is_empty() {
        return true;
    }
    haystack
        .windows(needle.len())
        .any(|w| w.eq_ignore_ascii_case(needle))
}

/// Evaluates whether a filesystem entry satisfies all constraints of `query`.
pub fn matches_entry(
    query: &SearchQuery,
    name: &str,
    ext: &str,
    size: u64,
    is_dir: bool,
) -> bool {
    if let Some(kind) = query.kind {
        match kind {
            KindFilter::File if is_dir => return false,
            KindFilter::Folder if !is_dir => return false,
            _ => {}
        }
    }

    if let Some(ref expected_ext) = query.ext {
        if !ext.eq_ignore_ascii_case(expected_ext) {
            return false;
        }
    }

    if let Some(min) = query.min_size {
        if size < min {
            return false;
        }
    }

    if let Some(max) = query.max_size {
        if size > max {
            return false;
        }
    }

    if query.text_terms.is_empty() {
        return true;
    }

    let name_is_ascii = name.is_ascii();
    let mut name_lower_cache: Option<String> = None;

    for term in &query.text_terms {
        match term {
            SearchTerm::Substring(sub) => {
                if name_is_ascii && sub.is_ascii() {
                    if !contains_ascii_ignore_case(name.as_bytes(), sub.as_bytes()) {
                        return false;
                    }
                } else {
                    let lower = name_lower_cache.get_or_insert_with(|| name.to_lowercase());
                    if !lower.contains(&sub.to_lowercase()) {
                        return false;
                    }
                }
            }
            SearchTerm::Glob(pat) => {
                if name_is_ascii && pat.is_ascii() {
                    if !glob_match_ascii(pat.as_bytes(), name.as_bytes()) {
                        return false;
                    }
                } else {
                    let lower = name_lower_cache.get_or_insert_with(|| name.to_lowercase());
                    let pat_chars: Vec<char> = pat.to_lowercase().chars().collect();
                    let txt_chars: Vec<char> = lower.chars().collect();
                    if !glob_match_chars(&pat_chars, &txt_chars) {
                        return false;
                    }
                }
            }
        }
    }

    true
}

struct FindHandle(HANDLE);

impl Drop for FindHandle {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a valid handle returned by `FindFirstFileExW`.
        unsafe {
            let _ = FindClose(self.0);
        }
    }
}

struct MatchedEntry {
    name: String,
    rel_path: String,
    size: u64,
    modified_ft: u64,
    created_ft: u64,
    attributes: u32,
    flags: EntryFlags,
}

struct SearchQueueState {
    dirs: VecDeque<(PathBuf, String)>,
    active_workers: usize,
}

fn encode_search_pattern(dir: &Path) -> Vec<u16> {
    crate::core::scanner::to_win32_long_path(&dir.join("*"))
}

fn send_with_cancel(
    tx: &Sender<MatchedEntry>,
    mut item: MatchedEntry,
    cancel: &AtomicBool,
) -> bool {
    loop {
        if cancel.load(Ordering::Relaxed) {
            return false;
        }
        match tx.send_timeout(item, Duration::from_millis(20)) {
            Ok(()) => return true,
            Err(SendTimeoutError::Timeout(returned)) => {
                item = returned;
            }
            Err(SendTimeoutError::Disconnected(_)) => return false,
        }
    }
}

fn enumerate_directory(
    dir_path: &Path,
    rel_prefix: &str,
    query: &SearchQuery,
    cancel: &AtomicBool,
    tx: &Sender<MatchedEntry>,
    queue: &(Mutex<SearchQueueState>, Condvar),
) {
    let wide_pattern = encode_search_pattern(dir_path);
    let mut find_data = WIN32_FIND_DATAW::default();

    // SAFETY: `wide_pattern` is NUL-terminated UTF-16 and `find_data` is valid out-memory.
    let handle = match unsafe {
        FindFirstFileExW(
            PCWSTR(wide_pattern.as_ptr()),
            FindExInfoBasic,
            (&raw mut find_data).cast(),
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    } {
        Ok(h) => FindHandle(h),
        Err(_) => return,
    };

    let mut subdirs = Vec::new();

    loop {
        if cancel.load(Ordering::Relaxed) {
            break;
        }

        let name_len = find_data
            .cFileName
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(find_data.cFileName.len());
        let name_u16 = &find_data.cFileName[..name_len];

        let is_dot = name_u16 == [b'.' as u16] || name_u16 == [b'.' as u16, b'.' as u16];
        if !is_dot && !name_u16.is_empty() {
            let name = String::from_utf16_lossy(name_u16);
            let attrs = find_data.dwFileAttributes;
            let flags = EntryFlags::from_win32_attributes(attrs);
            let is_dir = flags.contains(EntryFlags::DIR);
            let is_reparse = flags.contains(EntryFlags::REPARSE);

            let rel_path = if rel_prefix.is_empty() {
                name.clone()
            } else {
                format!("{rel_prefix}\\{name}")
            };

            if is_dir && !is_reparse {
                subdirs.push((dir_path.join(&name), rel_path.clone()));
            }

            let size = if is_dir {
                0
            } else {
                (u64::from(find_data.nFileSizeHigh) << 32) | u64::from(find_data.nFileSizeLow)
            };

            let (_, stem_end) = split_stem_ext(&name, is_dir);
            let ext = if !is_dir && stem_end + 1 < name.len() {
                &name[stem_end + 1..]
            } else {
                ""
            };

            if matches_entry(query, &name, ext, size, is_dir) {
                let modified_ft = (u64::from(find_data.ftLastWriteTime.dwHighDateTime) << 32)
                    | u64::from(find_data.ftLastWriteTime.dwLowDateTime);
                let created_ft = (u64::from(find_data.ftCreationTime.dwHighDateTime) << 32)
                    | u64::from(find_data.ftCreationTime.dwLowDateTime);

                if !send_with_cancel(
                    tx,
                    MatchedEntry {
                        name,
                        rel_path,
                        size,
                        modified_ft,
                        created_ft,
                        attributes: attrs,
                        flags,
                    },
                    cancel,
                ) {
                    break;
                }
            }
        }

        // SAFETY: `handle.0` is a valid `FindFirstFileExW` handle and `find_data` is writable.
        if unsafe { FindNextFileW(handle.0, &raw mut find_data) }.is_err() {
            break;
        }
    }

    if !subdirs.is_empty() && !cancel.load(Ordering::Relaxed) {
        let (lock, cvar) = queue;
        let mut state = lock.lock().expect("search queue mutex poisoned");
        state.dirs.extend(subdirs);
        cvar.notify_all();
    }
}

/// Spawns a bounded worker pool to recursively search `root` using Win32 `FindFirstFileExW`.
pub fn start_recursive_search(
    root: PathBuf,
    query: SearchQuery,
    generation: u64,
    cancel: Arc<AtomicBool>,
    on_batch: Box<dyn Fn(u64, DirSnapshot, bool) + Send>,
) -> SearchHandle {
    let worker_count = std::thread::available_parallelism()
        .map(|n| n.get().clamp(2, 8))
        .unwrap_or(4);

    let queue = Arc::new((
        Mutex::new(SearchQueueState {
            dirs: VecDeque::from([(root, String::new())]),
            active_workers: 0,
        }),
        Condvar::new(),
    ));
    let query = Arc::new(query);
    let (tx, rx) = crossbeam_channel::bounded::<MatchedEntry>(4096);

    let mut handles = Vec::with_capacity(worker_count + 1);

    for _ in 0..worker_count {
        let queue_ref = Arc::clone(&queue);
        let query_ref = Arc::clone(&query);
        let cancel_ref = Arc::clone(&cancel);
        let tx_ref = tx.clone();

        handles.push(std::thread::spawn(move || {
            let (lock, cvar) = &*queue_ref;
            loop {
                let (dir_path, rel_prefix) = {
                    let mut state = lock.lock().expect("search queue mutex poisoned");
                    loop {
                        if cancel_ref.load(Ordering::Relaxed) {
                            return;
                        }
                        if let Some(next_dir) = state.dirs.pop_front() {
                            state.active_workers += 1;
                            break next_dir;
                        }
                        if state.active_workers == 0 {
                            cvar.notify_all();
                            return;
                        }
                        let (guard, _) = cvar
                            .wait_timeout(state, Duration::from_millis(10))
                            .expect("search queue mutex poisoned");
                        state = guard;
                    }
                };

                enumerate_directory(
                    &dir_path,
                    &rel_prefix,
                    &query_ref,
                    &cancel_ref,
                    &tx_ref,
                    &queue_ref,
                );

                let mut state = lock.lock().expect("search queue mutex poisoned");
                state.active_workers -= 1;
                if state.dirs.is_empty() && state.active_workers == 0 {
                    cvar.notify_all();
                }
            }
        }));
    }

    drop(tx);

    let emitter_cancel = Arc::clone(&cancel);
    handles.push(std::thread::spawn(move || {
        let mut batch = DirSnapshot::with_capacity(BATCH_ITEM_LIMIT);
        let mut last_flush = Instant::now();

        loop {
            if emitter_cancel.load(Ordering::Relaxed) {
                break;
            }

            let wait = BATCH_FLUSH_INTERVAL.saturating_sub(last_flush.elapsed());
            match rx.recv_timeout(wait) {
                Ok(item) => {
                    batch.push_entry(
                        &item.name,
                        &item.rel_path,
                        item.size,
                        item.modified_ft,
                        item.created_ft,
                        item.attributes,
                        -1,
                        item.flags,
                    );
                    if batch.len() >= BATCH_ITEM_LIMIT || last_flush.elapsed() >= BATCH_FLUSH_INTERVAL
                    {
                        if !emitter_cancel.load(Ordering::Relaxed) {
                            let flushed = std::mem::replace(
                                &mut batch,
                                DirSnapshot::with_capacity(BATCH_ITEM_LIMIT),
                            );
                            on_batch(generation, flushed, false);
                        }
                        last_flush = Instant::now();
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    if !batch.is_empty() && !emitter_cancel.load(Ordering::Relaxed) {
                        let flushed = std::mem::replace(
                            &mut batch,
                            DirSnapshot::with_capacity(BATCH_ITEM_LIMIT),
                        );
                        on_batch(generation, flushed, false);
                    }
                    last_flush = Instant::now();
                }
                Err(RecvTimeoutError::Disconnected) => {
                    if !emitter_cancel.load(Ordering::Relaxed) {
                        on_batch(generation, batch, true);
                    }
                    break;
                }
            }
        }
    }));

    SearchHandle {
        generation,
        cancel,
        workers: handles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::Ordering;
    use std::sync::Mutex;

    #[test]
    fn test_search_query_parse_and_match() {
        let q = parse_search_query("ext:rs size:>1KB kind:file *test*");
        assert_eq!(q.ext.as_deref(), Some("rs"));
        assert_eq!(q.min_size, Some(1025));
        assert_eq!(q.max_size, None);
        assert_eq!(q.kind, Some(KindFilter::File));
        assert_eq!(q.text_terms.len(), 1);

        assert!(matches_entry(&q, "my_test.rs", "rs", 2048, false));
        assert!(!matches_entry(&q, "my_test.rs", "rs", 512, false));
        assert!(!matches_entry(&q, "my_test.rs", "", 2048, true));
        assert!(!matches_entry(&q, "my_test.txt", "txt", 2048, false));
        assert!(!matches_entry(&q, "other.rs", "rs", 2048, false));

        let q2 = parse_search_query("ext:.PNG size:<=2MB kind:folder foo");
        assert_eq!(q2.ext.as_deref(), Some("png"));
        assert_eq!(q2.max_size, Some(2 * 1024 * 1024));
        assert_eq!(q2.kind, Some(KindFilter::Folder));
        assert!(matches_entry(&q2, "my_foo_dir", "png", 0, true));
        assert!(!matches_entry(&q2, "my_foo_file", "png", 0, false));
    }

    #[test]
    fn test_recursive_search_cancellation_and_batches() {
        let tmp = tempfile::tempdir().expect("create tempdir");
        let sub = tmp.path().join("sub").join("nested");
        fs::create_dir_all(&sub).expect("create nested dir");

        let big_payload = vec![b'x'; 2048];
        let small_payload = vec![b'y'; 512];
        fs::write(tmp.path().join("a_test.rs"), &big_payload).unwrap();
        fs::write(sub.join("deep_test.rs"), &big_payload).unwrap();
        fs::write(sub.join("small_test.rs"), &small_payload).unwrap();
        fs::write(sub.join("other.txt"), &big_payload).unwrap();

        let query = parse_search_query("ext:rs size:>1KB kind:file *test*");
        let cancel = Arc::new(AtomicBool::new(false));
        let received: Arc<Mutex<Vec<(u64, DirSnapshot, bool)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let received_clone = Arc::clone(&received);

        let handle = start_recursive_search(
            tmp.path().to_path_buf(),
            query.clone(),
            7,
            Arc::clone(&cancel),
            Box::new(move |gen, snap, done| {
                received_clone.lock().unwrap().push((gen, snap, done));
            }),
        );
        handle.join();

        let batches = received.lock().unwrap();
        assert!(!batches.is_empty(), "expected at least one batch");
        assert!(batches.iter().all(|(gen, _, _)| *gen == 7));
        assert!(batches.last().unwrap().2, "final batch must have done=true");

        let mut names: Vec<String> = Vec::new();
        let mut rels: Vec<String> = Vec::new();
        for (_, snap, _) in batches.iter() {
            for i in 0..snap.len() {
                names.push(snap.name_str(i).to_string());
                rels.push(snap.rel_path_str(i).to_string());
            }
        }
        names.sort();
        rels.sort();
        assert_eq!(names, vec!["a_test.rs", "deep_test.rs"]);
        assert_eq!(rels, vec!["a_test.rs", "sub\\nested\\deep_test.rs"]);

        // Test batching over >256 entries and mid-flight cancellation.
        let batch_dir = tmp.path().join("many");
        fs::create_dir_all(&batch_dir).unwrap();
        for i in 0..300 {
            fs::write(batch_dir.join(format!("item_{i:03}_test.rs")), &big_payload).unwrap();
        }

        let batch_cancel = Arc::new(AtomicBool::new(false));
        let batch_received: Arc<Mutex<Vec<(u64, usize, bool)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let batch_clone = Arc::clone(&batch_received);
        let batch_handle = start_recursive_search(
            batch_dir.clone(),
            query.clone(),
            9,
            Arc::clone(&batch_cancel),
            Box::new(move |gen, snap, done| {
                batch_clone.lock().unwrap().push((gen, snap.len(), done));
            }),
        );
        batch_handle.join();

        let multi_batches = batch_received.lock().unwrap();
        assert!(multi_batches.len() >= 2, "300 items should emit >= 2 batches");
        assert!(!multi_batches[0].2, "first batch must have done=false");
        assert!(multi_batches.last().unwrap().2, "last batch must have done=true");
        let total_items: usize = multi_batches.iter().map(|(_, len, _)| *len).sum();
        assert_eq!(total_items, 300);

        // Mid-flight cancellation inside callback stops remaining batches cleanly.
        let mid_cancel = Arc::new(AtomicBool::new(false));
        let mid_cancel_cb = Arc::clone(&mid_cancel);
        let mid_received: Arc<Mutex<Vec<(u64, usize, bool)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let mid_clone = Arc::clone(&mid_received);
        let mid_handle = start_recursive_search(
            batch_dir,
            query.clone(),
            10,
            Arc::clone(&mid_cancel),
            Box::new(move |gen, snap, done| {
                mid_clone.lock().unwrap().push((gen, snap.len(), done));
                mid_cancel_cb.store(true, Ordering::Release);
            }),
        );
        mid_handle.join();
        assert!(mid_cancel.load(Ordering::Relaxed));
        assert_eq!(mid_received.lock().unwrap().len(), 1);

        // Immediate cancellation on stale generation.
        let stale_cancel = Arc::new(AtomicBool::new(true));
        let stale_received: Arc<Mutex<Vec<(u64, usize, bool)>>> =
            Arc::new(Mutex::new(Vec::new()));
        let stale_clone = Arc::clone(&stale_received);
        let stale_handle = start_recursive_search(
            tmp.path().to_path_buf(),
            query,
            11,
            Arc::clone(&stale_cancel),
            Box::new(move |gen, snap, done| {
                stale_clone.lock().unwrap().push((gen, snap.len(), done));
            }),
        );
        stale_handle.join();
        assert!(stale_cancel.load(Ordering::Relaxed));
        assert!(
            stale_received.lock().unwrap().is_empty(),
            "cancelled search must not emit batches"
        );
    }

    #[test]
    fn test_encode_search_pattern_applies_long_path_prefix() {
        let deep = "a".repeat(270);
        let long_dir = PathBuf::from(format!(r"C:\{deep}"));
        let wide = encode_search_pattern(&long_dir);
        assert_eq!(wide.last(), Some(&0), "pattern must be NUL-terminated");
        let s = String::from_utf16_lossy(&wide[..wide.len() - 1]);
        assert!(
            s.starts_with(r"\\?\"),
            "long search pattern must use \\\\?\\ prefix, got: {s}"
        );
        assert!(s.ends_with(r"\*"), "search pattern must end with \\*, got: {s}");
    }
}
