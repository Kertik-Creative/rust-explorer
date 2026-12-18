use std::fs;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rust_explorer::core::scanner::scan_directory;
use rust_explorer::core::search::{parse_search_query, start_recursive_search};
use rust_explorer::core::snapshot::{DirSnapshot, EntryFlags, SortColumn, SortOrder};
use rust_explorer::core::sort::{build_view_indices, cmp_natural};

const SNAPSHOT_ENTRY_COUNT: usize = 50_000;
const REAL_SCAN_FILE_COUNT: usize = 5_000;

#[test]
fn test_50k_files_scan_sort_filter_performance() {
    // 1. Build a 50,000-entry DirSnapshot with mixed directories, files, hidden entries,
    //    varied extensions, and varied sizes.
    let build_start = Instant::now();
    let mut snap = DirSnapshot::with_capacity(SNAPSHOT_ENTRY_COUNT);

    let exts = ["txt", "rs", "log", "png", "pdf", "json", "bin", "md"];
    let mut expected_visible_count = 0usize;
    let mut expected_filtered_count = 0usize;

    for i in 0..SNAPSHOT_ENTRY_COUNT {
        let is_dir = i % 20 == 0; // 2,500 directories
        let is_hidden = i % 11 == 0; // ~4,546 hidden entries (overlaps with reports & dirs)

        let mut flags = if is_dir {
            EntryFlags::DIR
        } else {
            EntryFlags::ARCHIVE
        };
        if is_hidden {
            flags |= EntryFlags::HIDDEN;
        }
        let attrs = if is_dir { 0x10 } else { 0x20 } | if is_hidden { 0x02 } else { 0 };

        // Reverse-ish numbering so sort actually does real reordering work.
        let num = SNAPSHOT_ENTRY_COUNT - i;
        let ext = exts[i % exts.len()];
        let is_report = i % 4 == 0;

        let name = if is_dir {
            if is_hidden {
                format!(".hidden_folder_{num}")
            } else {
                format!("folder_{num}")
            }
        } else if is_report {
            if is_hidden {
                format!(".report_{num}_v2.{ext}")
            } else {
                format!("report_{num}_v2.{ext}")
            }
        } else if is_hidden {
            format!(".asset_{num}.{ext}")
        } else {
            format!("asset_{num}.{ext}")
        };

        let size = if is_dir {
            0
        } else {
            match i % 5 {
                0 => 512,
                1 => 1536,
                2 => 8192,
                3 => 65_536,
                _ => 1_048_576,
            }
        };

        if !is_hidden {
            expected_visible_count += 1;
        }
        if !is_hidden && !is_dir && ext == "txt" && size > 1024 && is_report {
            expected_filtered_count += 1;
        }

        snap.push_entry(
            &name,
            "",
            size,
            133_000_000_000 + (i as u64),
            132_000_000_000 + (i as u64),
            attrs,
            -1,
            flags,
        );
    }
    let build_elapsed = build_start.elapsed();
    assert_eq!(snap.len(), SNAPSHOT_ENTRY_COUNT);
    assert!(expected_visible_count < SNAPSHOT_ENTRY_COUNT);

    // Measure build_view_indices + natural sort over all 50,000 entries (folders first).
    let sort_start = Instant::now();
    let sorted_indices = build_view_indices(
        &snap,
        true,
        None,
        SortColumn::Name,
        SortOrder::Ascending,
        true,
    );
    let sort_elapsed = sort_start.elapsed();

    assert_eq!(sorted_indices.len(), SNAPSHOT_ENTRY_COUNT);
    // Verify folders-first and natural ordering across boundary & sample positions.
    let first_file_pos = sorted_indices
        .iter()
        .position(|&idx| !snap.entry(idx as usize).flags.contains(EntryFlags::DIR))
        .expect("expected at least one file");
    assert!(first_file_pos > 0, "expected directories before files");
    assert!(
        sorted_indices[..first_file_pos]
            .iter()
            .all(|&idx| snap.entry(idx as usize).flags.contains(EntryFlags::DIR)),
        "all leading entries must be directories"
    );
    assert!(
        sorted_indices[first_file_pos..]
            .iter()
            .all(|&idx| !snap.entry(idx as usize).flags.contains(EntryFlags::DIR)),
        "all trailing entries must be files"
    );
    for pair in sorted_indices[..first_file_pos].windows(2) {
        let a = snap.name_str(pair[0] as usize);
        let b = snap.name_str(pair[1] as usize);
        assert!(
            cmp_natural(a, b).is_le(),
            "directories out of natural order: {a} vs {b}"
        );
    }
    for pair in sorted_indices[first_file_pos..].windows(2) {
        let a = snap.name_str(pair[0] as usize);
        let b = snap.name_str(pair[1] as usize);
        assert!(
            cmp_natural(a, b).is_le(),
            "files out of natural order: {a} vs {b}"
        );
    }

    // Measure parse_search_query + filtered build_view_indices (hiding hidden entries) + natural sort.
    let filter_start = Instant::now();
    let query = parse_search_query("ext:txt size:>1KB kind:file report");
    let filtered_indices = build_view_indices(
        &snap,
        false,
        Some(&query),
        SortColumn::Name,
        SortOrder::Ascending,
        true,
    );
    let filter_elapsed = filter_start.elapsed();
    let total_sort_and_filter = sort_elapsed + filter_elapsed;

    assert_eq!(filtered_indices.len(), expected_filtered_count);
    assert!(expected_filtered_count > 0);
    for &idx in &filtered_indices {
        let entry = snap.entry(idx as usize);
        assert!(!entry.flags.contains(EntryFlags::HIDDEN));
        assert!(!entry.flags.contains(EntryFlags::DIR));
        assert_eq!(snap.ext_str(idx as usize), "txt");
        assert!(entry.size > 1024);
        assert!(snap.name_str(idx as usize).contains("report"));
    }

    eprintln!(
        "[perf] 50k snapshot build: {:?} | sort (50k): {:?} | parse+filter+sort (hidden=false): {:?} | combined sort+filter: {:?}",
        build_elapsed, sort_elapsed, filter_elapsed, total_sort_and_filter
    );

    #[cfg(not(debug_assertions))]
    assert!(
        total_sort_and_filter < Duration::from_millis(150),
        "50k build_view_indices + natural sort + parse_search_query filter exceeded 150ms budget: {:?}",
        total_sort_and_filter
    );

    #[cfg(debug_assertions)]
    assert!(
        total_sort_and_filter < Duration::from_millis(2000),
        "debug-mode 50k sort+filter unexpectedly slow: {:?}",
        total_sort_and_filter
    );

    // 2. Create 5,000 real files inside tempfile::tempdir(), run scan_directory,
    //    and assert exact entry counts.
    let temp = tempfile::tempdir().expect("create tempdir");
    let scan_dir = temp.path().join("flat_5000");
    fs::create_dir_all(&scan_dir).expect("create flat_5000 directory");

    let create_start = Instant::now();
    for i in 0..REAL_SCAN_FILE_COUNT {
        let file_path = scan_dir.join(format!("item_{i:04}.dat"));
        fs::write(&file_path, b"rust-explorer-bench").expect("write real temp file");
    }
    let create_elapsed = create_start.elapsed();

    let real_scan_start = Instant::now();
    let real_snap = scan_directory(&scan_dir, None).expect("scan_directory over 5,000 files");
    let real_scan_elapsed = real_scan_start.elapsed();

    assert_eq!(real_snap.len(), REAL_SCAN_FILE_COUNT);
    for i in 0..real_snap.len() {
        let entry = real_snap.entry(i);
        assert!(!entry.flags.contains(EntryFlags::DIR));
        assert_eq!(entry.size, 19);
        assert_eq!(real_snap.ext_str(i), "dat");
    }

    eprintln!(
        "[perf] 5k real NTFS files create: {:?} | scan_directory: {:?}",
        create_elapsed, real_scan_elapsed
    );

    // 3. Run start_recursive_search over a nested subset and verify expected matches arrive cleanly.
    let subset_root = temp.path().join("search_subset");
    let sub_a = subset_root.join("alpha");
    let sub_b = subset_root.join("beta").join("deep");
    fs::create_dir_all(&sub_a).expect("create subset alpha dir");
    fs::create_dir_all(&sub_b).expect("create subset beta/deep dir");

    let large_payload = vec![b'a'; 2048];
    let small_payload = vec![b'b'; 256];

    let mut expected_matches = Vec::new();
    for i in 0..150 {
        let name = format!("target_hit_{i:03}.rs");
        let (dir, rel_prefix) = if i % 2 == 0 {
            (&sub_a, "alpha")
        } else {
            (&sub_b, "beta\\deep")
        };
        fs::write(dir.join(&name), &large_payload).expect("write matching file");
        expected_matches.push(format!("{rel_prefix}\\{name}"));
    }
    // Non-matching files (too small, wrong ext, or missing term).
    for i in 0..100 {
        fs::write(sub_a.join(format!("target_small_{i:03}.rs")), &small_payload)
            .expect("write small non-matching file");
        fs::write(sub_b.join(format!("target_wrong_{i:03}.txt")), &large_payload)
            .expect("write wrong-ext non-matching file");
        fs::write(sub_b.join(format!("other_{i:03}.rs")), &large_payload)
            .expect("write non-matching stem file");
    }
    expected_matches.sort();

    let search_query = parse_search_query("ext:rs size:>1KB kind:file *target*");
    let cancel = Arc::new(AtomicBool::new(false));
    let batches: Arc<Mutex<Vec<(u64, DirSnapshot, bool)>>> = Arc::new(Mutex::new(Vec::new()));
    let batches_cb = Arc::clone(&batches);

    let search_start = Instant::now();
    let handle = start_recursive_search(
        subset_root,
        search_query,
        42,
        cancel,
        Box::new(move |gen, snap, done| {
            batches_cb.lock().unwrap().push((gen, snap, done));
        }),
    );
    handle.join();
    let search_elapsed = search_start.elapsed();

    let locked = batches.lock().unwrap();
    assert!(!locked.is_empty(), "expected at least one search batch");
    assert!(locked.iter().all(|(gen, _, _)| *gen == 42));
    assert!(
        locked.last().unwrap().2,
        "final recursive search batch must have done=true"
    );

    let mut actual_matches = Vec::new();
    for (_, batch_snap, _) in locked.iter() {
        for i in 0..batch_snap.len() {
            actual_matches.push(batch_snap.rel_path_str(i).to_string());
        }
    }
    actual_matches.sort();
    assert_eq!(actual_matches, expected_matches);

    eprintln!(
        "[perf] recursive search subset (450 files, 150 hits): {:?}",
        search_elapsed
    );
}
