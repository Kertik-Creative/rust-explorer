use std::cmp::Ordering;

use crate::core::search::{matches_entry, SearchQuery};
use crate::core::snapshot::{DirSnapshot, EntryFlags, SortColumn, SortOrder};

/// Compares two ASCII digit slices by numeric value, then by original digit-run length.
#[inline]
fn cmp_digit_runs(run_a: &[u8], run_b: &[u8]) -> Ordering {
    let trim_a = match run_a.iter().position(|&b| b != b'0') {
        Some(pos) => &run_a[pos..],
        None => &[],
    };
    let trim_b = match run_b.iter().position(|&b| b != b'0') {
        Some(pos) => &run_b[pos..],
        None => &[],
    };

    trim_a
        .len()
        .cmp(&trim_b.len())
        .then_with(|| trim_a.cmp(trim_b))
        // Tie-breaker matching StrCmpLogicalW: longer digit run (more leading zeros) sorts first.
        .then_with(|| run_b.len().cmp(&run_a.len()))
}

#[inline]
fn scan_ascii_digits(bytes: &[u8], start: usize) -> usize {
    let mut end = start;
    while end < bytes.len() && bytes[end].is_ascii_digit() {
        end += 1;
    }
    end
}

pub(crate) fn cmp_natural_bytes_ascii(a: &[u8], b: &[u8]) -> Ordering {
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < a.len() && ib < b.len() {
        if a[ia].is_ascii_digit() && b[ib].is_ascii_digit() {
            let ea = scan_ascii_digits(a, ia);
            let eb = scan_ascii_digits(b, ib);
            let ord = cmp_digit_runs(&a[ia..ea], &b[ib..eb]);
            if ord != Ordering::Equal {
                return ord;
            }
            ia = ea;
            ib = eb;
        } else {
            let ca = a[ia].to_ascii_lowercase();
            let cb = b[ib].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            ia += 1;
            ib += 1;
        }
    }
    (a.len() - ia).cmp(&(b.len() - ib))
}

fn cmp_natural_unicode(a: &str, b: &str) -> Ordering {
    let (ba, bb) = (a.as_bytes(), b.as_bytes());
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < a.len() && ib < b.len() {
        if ba[ia].is_ascii_digit() && bb[ib].is_ascii_digit() {
            let ea = scan_ascii_digits(ba, ia);
            let eb = scan_ascii_digits(bb, ib);
            let ord = cmp_digit_runs(&ba[ia..ea], &bb[ib..eb]);
            if ord != Ordering::Equal {
                return ord;
            }
            ia = ea;
            ib = eb;
        } else {
            let ca = a[ia..].chars().next().expect("non-empty UTF-8 slice");
            let cb = b[ib..].chars().next().expect("non-empty UTF-8 slice");
            let ord = ca.to_lowercase().cmp(cb.to_lowercase());
            if ord != Ordering::Equal {
                return ord;
            }
            ia += ca.len_utf8();
            ib += cb.len_utf8();
        }
    }
    (a.len() - ia).cmp(&(b.len() - ib))
}

/// Compares two strings using natural numeric ordering (Windows `StrCmpLogicalW` style).
pub fn cmp_natural(a: &str, b: &str) -> Ordering {
    let (ba, bb) = (a.as_bytes(), b.as_bytes());
    let (mut ia, mut ib) = (0usize, 0usize);
    while ia < ba.len() && ib < bb.len() {
        if ba[ia] >= 0x80 || bb[ib] >= 0x80 {
            return cmp_natural_unicode(&a[ia..], &b[ib..]);
        }
        if ba[ia].is_ascii_digit() && bb[ib].is_ascii_digit() {
            let ea = scan_ascii_digits(ba, ia);
            let eb = scan_ascii_digits(bb, ib);
            let ord = cmp_digit_runs(&ba[ia..ea], &bb[ib..eb]);
            if ord != Ordering::Equal {
                return ord;
            }
            ia = ea;
            ib = eb;
        } else {
            let ca = ba[ia].to_ascii_lowercase();
            let cb = bb[ib].to_ascii_lowercase();
            if ca != cb {
                return ca.cmp(&cb);
            }
            ia += 1;
            ib += 1;
        }
    }
    (ba.len() - ia).cmp(&(bb.len() - ib))
}

fn sort_view_indices<const ALL_ASCII: bool>(
    snap: &DirSnapshot,
    indices: &mut [u32],
    col: SortColumn,
    order: SortOrder,
    folders_first: bool,
) {
    indices.sort_unstable_by(|&a_u32, &b_u32| {
        let ia = a_u32 as usize;
        let ib = b_u32 as usize;
        let ea = snap.entry(ia);
        let eb = snap.entry(ib);

        if folders_first {
            let dir_a = ea.flags.contains(EntryFlags::DIR);
            let dir_b = eb.flags.contains(EntryFlags::DIR);
            if dir_a != dir_b {
                return dir_b.cmp(&dir_a);
            }
        }

        let mut ord = match col {
            SortColumn::Name => {
                if ALL_ASCII {
                    cmp_natural_bytes_ascii(snap.name_bytes(ia), snap.name_bytes(ib))
                } else {
                    cmp_natural(snap.name_str(ia), snap.name_str(ib))
                }
            }
            SortColumn::DateModified | SortColumn::DateDeleted => ea.modified_ft.cmp(&eb.modified_ft),
            SortColumn::ItemType => {
                if ALL_ASCII {
                    cmp_natural_bytes_ascii(snap.ext_bytes(ia), snap.ext_bytes(ib))
                } else {
                    cmp_natural(snap.ext_str(ia), snap.ext_str(ib))
                }
            }
            SortColumn::Size => ea.size.cmp(&eb.size),
            SortColumn::OriginalLocation => {
                if ALL_ASCII {
                    cmp_natural_bytes_ascii(snap.rel_path_bytes(ia), snap.rel_path_bytes(ib))
                } else {
                    cmp_natural(snap.rel_path_str(ia), snap.rel_path_str(ib))
                }
            }
        };

        if order == SortOrder::Descending {
            ord = ord.reverse();
        }
        if ord != Ordering::Equal {
            return ord;
        }

        if ALL_ASCII {
            cmp_natural_bytes_ascii(snap.name_bytes(ia), snap.name_bytes(ib))
                .then_with(|| snap.name_bytes(ia).cmp(snap.name_bytes(ib)))
                .then_with(|| ia.cmp(&ib))
        } else {
            cmp_natural(snap.name_str(ia), snap.name_str(ib))
                .then_with(|| snap.name_str(ia).cmp(snap.name_str(ib)))
                .then_with(|| ia.cmp(&ib))
        }
    });
}

/// Builds a filtered and sorted list of row indices into `snap` without cloning entries.
pub fn build_view_indices(
    snap: &DirSnapshot,
    show_hidden: bool,
    filter: Option<&SearchQuery>,
    col: SortColumn,
    order: SortOrder,
    folders_first: bool,
) -> Vec<u32> {
    let mut indices = Vec::with_capacity(snap.len());
    for idx in 0..snap.len() {
        let entry = snap.entry(idx);
        if !show_hidden && entry.flags.contains(EntryFlags::HIDDEN) {
            continue;
        }
        if let Some(query) = filter {
            let is_dir = entry.flags.contains(EntryFlags::DIR);
            if !matches_entry(
                query,
                snap.name_str(idx),
                snap.ext_str(idx),
                entry.size,
                is_dir,
            ) {
                continue;
            }
        }
        indices.push(u32::try_from(idx).expect("DirSnapshot index exceeded u32::MAX"));
    }

    if snap.all_ascii() {
        sort_view_indices::<true>(snap, &mut indices, col, order, folders_first);
    } else {
        sort_view_indices::<false>(snap, &mut indices, col, order, folders_first);
    }

    indices
}

#[inline]
fn starts_with_ignore_case(name: &str, query: &str, query_lower: &mut Option<String>) -> bool {
    if name.is_ascii() && query.is_ascii() {
        name.len() >= query.len()
            && name.as_bytes()[..query.len()].eq_ignore_ascii_case(query.as_bytes())
    } else {
        let q_lower = query_lower.get_or_insert_with(|| query.to_lowercase());
        name.to_lowercase().starts_with(q_lower.as_str())
    }
}

/// Finds the next view-row index matching `query` as a case-insensitive prefix, wrapping around.
pub fn find_typeahead_index(
    snap: &DirSnapshot,
    indices: &[u32],
    query: &str,
    start_after: usize,
) -> Option<usize> {
    if indices.is_empty() || query.is_empty() {
        return None;
    }

    let mut query_lower: Option<String> = None;

    let len = indices.len();
    let start = start_after.checked_add(1).filter(|&s| s < len).unwrap_or(0);

    for offset in 0..len {
        let pos = (start + offset) % len;
        let name = snap.name_str(indices[pos] as usize);
        if starts_with_ignore_case(name, query, &mut query_lower) {
            return Some(pos);
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::search::parse_search_query;
    use crate::core::snapshot::EntryFlags;

    #[test]
    fn test_cmp_natural_numeric_and_case() {
        assert_eq!(cmp_natural("file2.txt", "file10.txt"), Ordering::Less);
        assert_eq!(cmp_natural("file10.txt", "file2.txt"), Ordering::Greater);
        assert_eq!(cmp_natural("Img001", "img2"), Ordering::Less);
        assert_eq!(cmp_natural("alpha", "ALPHA"), Ordering::Equal);
        assert_eq!(cmp_natural("über", "ÜBER"), Ordering::Equal);

        // Numeric digit-count tie-breaker must be deterministic and antisymmetric.
        let ab = cmp_natural("a001", "a1");
        let ba = cmp_natural("a1", "a001");
        assert_ne!(ab, Ordering::Equal);
        assert_eq!(ab, ba.reverse());

        // Very long numeric runs must not overflow u64.
        assert_eq!(
            cmp_natural("item99999999999999999999999999999", "item2"),
            Ordering::Greater
        );
    }

    #[test]
    fn test_build_view_indices_folders_first_and_hidden() {
        let mut snap = DirSnapshot::new();
        snap.push_entry("file10.txt", "", 100, 10, 10, 0x20, -1, EntryFlags::ARCHIVE);
        snap.push_entry("b_dir", "", 0, 20, 20, 0x10, -1, EntryFlags::DIR);
        snap.push_entry(
            ".hidden_file",
            "",
            50,
            30,
            30,
            0x02,
            -1,
            EntryFlags::HIDDEN,
        );
        snap.push_entry("file2.txt", "", 200, 40, 40, 0x20, -1, EntryFlags::ARCHIVE);
        snap.push_entry("a_dir", "", 0, 50, 50, 0x10, -1, EntryFlags::DIR);
        snap.push_entry(
            ".hidden_dir",
            "",
            0,
            60,
            60,
            0x12,
            -1,
            EntryFlags::DIR | EntryFlags::HIDDEN,
        );

        let asc = build_view_indices(
            &snap,
            false,
            None,
            SortColumn::Name,
            SortOrder::Ascending,
            true,
        );
        let asc_names: Vec<&str> = asc.iter().map(|&i| snap.name_str(i as usize)).collect();
        assert_eq!(asc_names, vec!["a_dir", "b_dir", "file2.txt", "file10.txt"]);

        let desc = build_view_indices(
            &snap,
            false,
            None,
            SortColumn::Name,
            SortOrder::Descending,
            true,
        );
        let desc_names: Vec<&str> = desc.iter().map(|&i| snap.name_str(i as usize)).collect();
        assert_eq!(desc_names, vec!["b_dir", "a_dir", "file10.txt", "file2.txt"]);

        let with_hidden = build_view_indices(
            &snap,
            true,
            None,
            SortColumn::Name,
            SortOrder::Ascending,
            true,
        );
        let hidden_names: Vec<&str> = with_hidden
            .iter()
            .map(|&i| snap.name_str(i as usize))
            .collect();
        assert_eq!(
            hidden_names,
            vec![
                ".hidden_dir",
                "a_dir",
                "b_dir",
                ".hidden_file",
                "file2.txt",
                "file10.txt"
            ]
        );

        let q = parse_search_query("ext:txt");
        let filtered = build_view_indices(
            &snap,
            false,
            Some(&q),
            SortColumn::Name,
            SortOrder::Ascending,
            true,
        );
        let filtered_names: Vec<&str> = filtered
            .iter()
            .map(|&i| snap.name_str(i as usize))
            .collect();
        assert_eq!(filtered_names, vec!["file2.txt", "file10.txt"]);
    }

    #[test]
    fn test_typeahead_wraparound() {
        let mut snap = DirSnapshot::new();
        for name in ["alpha.txt", "beta.txt", "readme.md", "report.docx", "zeta.txt"] {
            snap.push_entry(name, "", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        }
        let indices = build_view_indices(
            &snap,
            false,
            None,
            SortColumn::Name,
            SortOrder::Ascending,
            true,
        );

        assert_eq!(find_typeahead_index(&snap, &indices, "re", 0), Some(2));
        assert_eq!(find_typeahead_index(&snap, &indices, "re", 2), Some(3));
        assert_eq!(find_typeahead_index(&snap, &indices, "RE", 3), Some(2));
        assert_eq!(find_typeahead_index(&snap, &indices, "al", 3), Some(0));
        assert_eq!(find_typeahead_index(&snap, &indices, "zzz", 0), None);
        assert_eq!(find_typeahead_index(&snap, &indices, "", 0), None);
    }

    #[test]
    fn test_typeahead_ascii_query_with_non_ascii_names() {
        let mut snap = DirSnapshot::new();
        for name in ["café.txt", "readme.md", "über.txt", "日本語.txt"] {
            snap.push_entry(name, "", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        }
        let indices = build_view_indices(
            &snap,
            false,
            None,
            SortColumn::Name,
            SortOrder::Ascending,
            true,
        );

        assert_eq!(find_typeahead_index(&snap, &indices, "zzz", 0), None);
        assert_eq!(find_typeahead_index(&snap, &indices, "re", 2), Some(1));
        assert_eq!(find_typeahead_index(&snap, &indices, "CA", 1), Some(0));
        assert_eq!(find_typeahead_index(&snap, &indices, "Ü", 0), Some(2));
    }

    #[test]
    fn test_cmp_natural_matches_unicode_on_mixed_ascii_and_unicode() {
        let pairs = [
            ("file2_café.txt", "file10_café.txt"),
            ("abc_Über", "abc_über"),
            ("abc_Über", "abc_über_2"),
            ("a001_é", "a1_é"),
            ("2é", "10é"),
            ("1é", "1"),
            ("a", "é"),
            ("é", "e"),
            ("file2.txt", "file10.txt"),
            ("Img001", "img2"),
        ];
        for (a, b) in pairs {
            assert_eq!(
                cmp_natural(a, b),
                cmp_natural_unicode(a, b),
                "mismatch for ({a:?}, {b:?})"
            );
            assert_eq!(
                cmp_natural(b, a),
                cmp_natural_unicode(b, a),
                "mismatch for ({b:?}, {a:?})"
            );
        }
        assert_eq!(cmp_natural("file2_café.txt", "file10_café.txt"), Ordering::Less);
        assert_eq!(cmp_natural("abc_Über", "abc_über"), Ordering::Equal);
        assert_eq!(
            cmp_natural_bytes_ascii(b"file2.txt", b"file10.txt"),
            Ordering::Less
        );
    }

    #[test]
    fn test_build_view_indices_columns_ascii_and_unicode() {
        let mut ascii_snap = DirSnapshot::new();
        ascii_snap.push_entry("b2.txt", "z\\b2.txt", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        ascii_snap.push_entry("b10.log", "a\\b10.log", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        ascii_snap.push_entry("a1.md", "m\\a1.md", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        assert!(ascii_snap.all_ascii());

        let by_ext = build_view_indices(
            &ascii_snap,
            true,
            None,
            SortColumn::ItemType,
            SortOrder::Ascending,
            false,
        );
        let ext_names: Vec<&str> = by_ext.iter().map(|&i| ascii_snap.name_str(i as usize)).collect();
        assert_eq!(ext_names, vec!["b10.log", "a1.md", "b2.txt"]);

        let by_rel = build_view_indices(
            &ascii_snap,
            true,
            None,
            SortColumn::OriginalLocation,
            SortOrder::Ascending,
            false,
        );
        let rel_names: Vec<&str> = by_rel.iter().map(|&i| ascii_snap.name_str(i as usize)).collect();
        assert_eq!(rel_names, vec!["b10.log", "a1.md", "b2.txt"]);

        let mut unicode_snap = DirSnapshot::new();
        unicode_snap.push_entry("file10_café.txt", "b\\1", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        unicode_snap.push_entry("file2_café.txt", "a\\2", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        assert!(!unicode_snap.all_ascii());

        let u_names: Vec<&str> = build_view_indices(
            &unicode_snap,
            true,
            None,
            SortColumn::Name,
            SortOrder::Ascending,
            false,
        )
        .into_iter()
        .map(|i| unicode_snap.name_str(i as usize))
        .collect();
        assert_eq!(u_names, vec!["file2_café.txt", "file10_café.txt"]);
    }
}
