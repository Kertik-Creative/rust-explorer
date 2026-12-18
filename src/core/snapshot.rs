use std::fmt;
use std::ops::{BitAnd, BitOr, BitOrAssign};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// Represents a navigable location in Rust Explorer.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Location {
    Home,
    ThisPc,
    RecycleBin,
    Network,
    LanShare {
        addr: String,
        host_name: String,
        share_id: String,
        share_name: String,
        rel_path: String,
    },
    Path(PathBuf),
}

/// Supported folder presentation modes matching Windows 11 Explorer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum ViewMode {
    ExtraLargeIcons,
    LargeIcons,
    MediumIcons,
    SmallIcons,
    List,
    #[default]
    Details,
    Tiles,
}

/// Supported sort columns across filesystem and Recycle Bin views.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SortColumn {
    #[default]
    Name,
    DateModified,
    ItemType,
    Size,
    OriginalLocation,
    DateDeleted,
}

/// Sort direction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
pub enum SortOrder {
    #[default]
    Ascending,
    Descending,
}

/// Compact bitflags describing file attributes needed for rendering and sorting.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct EntryFlags(pub u8);

impl EntryFlags {
    pub const NONE: Self = Self(0);
    pub const DIR: Self = Self(1 << 0);
    pub const HIDDEN: Self = Self(1 << 1);
    pub const SYSTEM: Self = Self(1 << 2);
    pub const READONLY: Self = Self(1 << 3);
    pub const ARCHIVE: Self = Self(1 << 4);
    pub const REPARSE: Self = Self(1 << 5);

    #[inline]
    pub const fn empty() -> Self {
        Self(0)
    }

    #[inline]
    pub const fn bits(self) -> u8 {
        self.0
    }

    #[inline]
    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    #[inline]
    pub fn from_win32_attributes(attrs: u32) -> Self {
        let mut flags = Self::NONE;
        if attrs & 0x0000_0010 != 0 {
            flags |= Self::DIR;
        }
        if attrs & 0x0000_0002 != 0 {
            flags |= Self::HIDDEN;
        }
        if attrs & 0x0000_0004 != 0 {
            flags |= Self::SYSTEM;
        }
        if attrs & 0x0000_0001 != 0 {
            flags |= Self::READONLY;
        }
        if attrs & 0x0000_0020 != 0 {
            flags |= Self::ARCHIVE;
        }
        if attrs & 0x0000_0400 != 0 {
            flags |= Self::REPARSE;
        }
        flags
    }
}

impl BitOr for EntryFlags {
    type Output = Self;

    #[inline]
    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

impl BitOrAssign for EntryFlags {
    #[inline]
    fn bitor_assign(&mut self, rhs: Self) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for EntryFlags {
    type Output = Self;

    #[inline]
    fn bitand(self, rhs: Self) -> Self::Output {
        Self(self.0 & rhs.0)
    }
}

/// Fixed-size metadata record for a single file or directory inside a [`DirSnapshot`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileEntry {
    pub size: u64,
    pub modified_ft: u64,
    pub created_ft: u64,
    pub name_off: u32,
    pub ext_off: u32,
    pub utf16_off: u32,
    pub rel_path_off: u32,
    pub rel_path_len: u32,
    pub attributes: u32,
    pub icon_index: i32,
    pub name_len: u16,
    pub ext_len: u16,
    pub utf16_len: u16,
    pub flags: EntryFlags,
}

/// Contiguous packed-arena snapshot of directory entries and string slabs.
#[derive(Debug, Clone)]
pub struct DirSnapshot {
    entries: Vec<FileEntry>,
    utf8_slab: Vec<u8>,
    utf16_slab: Vec<u16>,
    all_ascii: bool,
}

impl Default for DirSnapshot {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            utf8_slab: Vec::new(),
            utf16_slab: Vec::new(),
            all_ascii: true,
        }
    }
}

impl DirSnapshot {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_capacity(entry_cap: usize) -> Self {
        Self {
            entries: Vec::with_capacity(entry_cap),
            utf8_slab: Vec::with_capacity(entry_cap * 24),
            utf16_slab: Vec::with_capacity(entry_cap * 24),
            all_ascii: true,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn push_entry(
        &mut self,
        name: &str,
        rel_path: &str,
        size: u64,
        modified_ft: u64,
        created_ft: u64,
        attributes: u32,
        icon_index: i32,
        flags: EntryFlags,
    ) -> usize {
        self.all_ascii &= name.is_ascii() && rel_path.is_ascii();

        let name_off =
            u32::try_from(self.utf8_slab.len()).expect("UTF-8 slab exceeded u32::MAX");
        let name_bytes = name.as_bytes();
        let name_len =
            u16::try_from(name_bytes.len()).expect("entry name exceeded u16::MAX bytes");
        self.utf8_slab.extend_from_slice(name_bytes);

        let is_dir = flags.contains(EntryFlags::DIR);
        let (_, stem_end) = split_stem_ext(name, is_dir);
        let (ext_off, ext_len) = if !is_dir && stem_end + 1 < name_bytes.len() {
            let ext_start = stem_end + 1;
            let len = name_bytes.len() - ext_start;
            (
                name_off + u32::try_from(ext_start).expect("ext offset overflow"),
                u16::try_from(len).expect("ext length overflow"),
            )
        } else {
            (name_off, 0)
        };

        let utf16_off =
            u32::try_from(self.utf16_slab.len()).expect("UTF-16 slab exceeded u32::MAX");
        let start_u16 = self.utf16_slab.len();
        self.utf16_slab.extend(name.encode_utf16());
        let utf16_len = u16::try_from(self.utf16_slab.len() - start_u16)
            .expect("entry UTF-16 name exceeded u16::MAX code units");

        let (rel_path_off, rel_path_len) = if rel_path.is_empty() {
            (name_off, 0)
        } else {
            let off = u32::try_from(self.utf8_slab.len())
                .expect("UTF-8 slab exceeded u32::MAX");
            let rel_bytes = rel_path.as_bytes();
            let len = u32::try_from(rel_bytes.len())
                .expect("relative path exceeded u32::MAX bytes");
            self.utf8_slab.extend_from_slice(rel_bytes);
            (off, len)
        };

        let idx = self.entries.len();
        self.entries.push(FileEntry {
            size,
            modified_ft,
            created_ft,
            name_off,
            ext_off,
            utf16_off,
            rel_path_off,
            rel_path_len,
            attributes,
            icon_index,
            name_len,
            ext_len,
            utf16_len,
            flags,
        });
        idx
    }

    #[inline]
    pub fn all_ascii(&self) -> bool {
        self.all_ascii
    }

    #[inline]
    fn slice_bytes(&self, off: u32, len: u32) -> &[u8] {
        let start = off as usize;
        let end = start + len as usize;
        &self.utf8_slab[start..end]
    }

    #[inline]
    fn slice_utf8(&self, off: u32, len: u32) -> &str {
        std::str::from_utf8(self.slice_bytes(off, len))
            .expect("DirSnapshot utf8_slab invariant violated")
    }

    #[inline]
    pub fn name_bytes(&self, idx: usize) -> &[u8] {
        let e = &self.entries[idx];
        self.slice_bytes(e.name_off, u32::from(e.name_len))
    }

    #[inline]
    pub fn name_str(&self, idx: usize) -> &str {
        let e = &self.entries[idx];
        self.slice_utf8(e.name_off, u32::from(e.name_len))
    }

    #[inline]
    pub fn name_utf16(&self, idx: usize) -> &[u16] {
        let e = &self.entries[idx];
        let start = e.utf16_off as usize;
        let end = start + usize::from(e.utf16_len);
        &self.utf16_slab[start..end]
    }

    #[inline]
    pub fn ext_bytes(&self, idx: usize) -> &[u8] {
        let e = &self.entries[idx];
        self.slice_bytes(e.ext_off, u32::from(e.ext_len))
    }

    #[inline]
    pub fn ext_str(&self, idx: usize) -> &str {
        let e = &self.entries[idx];
        self.slice_utf8(e.ext_off, u32::from(e.ext_len))
    }

    #[inline]
    pub fn rel_path_bytes(&self, idx: usize) -> &[u8] {
        let e = &self.entries[idx];
        self.slice_bytes(e.rel_path_off, e.rel_path_len)
    }

    #[inline]
    pub fn rel_path_str(&self, idx: usize) -> &str {
        let e = &self.entries[idx];
        self.slice_utf8(e.rel_path_off, e.rel_path_len)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn entries(&self) -> &[FileEntry] {
        &self.entries
    }

    pub fn entry(&self, idx: usize) -> &FileEntry {
        &self.entries[idx]
    }

    pub fn set_icon_index(&mut self, idx: usize, icon_index: i32) {
        self.entries[idx].icon_index = icon_index;
    }

    pub fn utf8_slab(&self) -> &[u8] {
        &self.utf8_slab
    }

    pub fn utf16_slab(&self) -> &[u16] {
        &self.utf16_slab
    }
}

/// Errors returned by [`validate_filename`] for illegal Windows filenames.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilenameError {
    Empty,
    IllegalChar(char),
    TrailingDotOrSpace,
    ReservedName(String),
    TooLong,
}

impl fmt::Display for FilenameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => write!(f, "A file name cannot be empty."),
            Self::IllegalChar(c) => write!(
                f,
                "A file name can't contain any of the following characters: \\ / : * ? \" < > | (found {c:?})"
            ),
            Self::TrailingDotOrSpace => {
                write!(f, "A file name cannot end with a space or period.")
            }
            Self::ReservedName(name) => {
                write!(f, "The specified device name '{name}' is invalid.")
            }
            Self::TooLong => write!(f, "The file name is too long (exceeds 255 characters)."),
        }
    }
}

impl std::error::Error for FilenameError {}

/// Returns the byte range `(start, end)` of the stem for inline rename (`F2`) selection.
pub fn split_stem_ext(name: &str, is_dir: bool) -> (usize, usize) {
    if is_dir || name.is_empty() || name == "." || name == ".." {
        return (0, name.len());
    }
    match name.rfind('.') {
        Some(dot_idx) if dot_idx > 0 => (0, dot_idx),
        _ => (0, name.len()),
    }
}

/// Validates a single filename component against Windows NTFS/Win32 naming rules.
pub fn validate_filename(name: &str) -> Result<(), FilenameError> {
    if name.is_empty() {
        return Err(FilenameError::Empty);
    }

    if name.encode_utf16().count() > 255 {
        return Err(FilenameError::TooLong);
    }

    for ch in name.chars() {
        if (ch as u32) < 0x20
            || matches!(ch, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        {
            return Err(FilenameError::IllegalChar(ch));
        }
    }

    if name.ends_with('.') || name.ends_with(' ') {
        return Err(FilenameError::TrailingDotOrSpace);
    }

    let base = name.split('.').next().unwrap_or(name);
    let upper = base.to_ascii_uppercase();
    if matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    ) {
        return Err(FilenameError::ReservedName(base.to_string()));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_snapshot_arena_packing_and_lookup() {
        let mut snap = DirSnapshot::with_capacity(100);
        for i in 0..100usize {
            let (name, rel_path, flags) = match i {
                0 => ("report.pdf".to_string(), "".to_string(), EntryFlags::ARCHIVE),
                1 => (".gitignore".to_string(), ".gitignore".to_string(), EntryFlags::HIDDEN),
                2 => ("my.folder".to_string(), "sub\\my.folder".to_string(), EntryFlags::DIR),
                _ => (format!("item_{i:03}.txt"), format!("sub\\item_{i:03}.txt"), EntryFlags::NONE),
            };
            let idx = snap.push_entry(
                &name,
                &rel_path,
                (i as u64) * 1024,
                133_000_000_000 + i as u64,
                132_000_000_000 + i as u64,
                0x20,
                i as i32,
                flags,
            );
            assert_eq!(idx, i);
        }

        assert_eq!(snap.len(), 100);
        assert!(!snap.is_empty());

        assert_eq!(snap.name_str(0), "report.pdf");
        assert_eq!(snap.ext_str(0), "pdf");
        assert_eq!(snap.rel_path_str(0), "");
        assert_eq!(
            snap.name_utf16(0),
            "report.pdf".encode_utf16().collect::<Vec<u16>>().as_slice()
        );

        assert_eq!(snap.name_str(1), ".gitignore");
        assert_eq!(snap.ext_str(1), "");
        assert_eq!(snap.rel_path_str(1), ".gitignore");

        assert_eq!(snap.name_str(2), "my.folder");
        assert_eq!(snap.ext_str(2), "");
        assert_eq!(snap.rel_path_str(2), "sub\\my.folder");

        assert_eq!(snap.name_str(99), "item_099.txt");
        assert_eq!(snap.ext_str(99), "txt");
        assert_eq!(snap.rel_path_str(99), "sub\\item_099.txt");

        snap.set_icon_index(0, 42);
        assert_eq!(snap.entry(0).icon_index, 42);

        // Verify contiguous slab offsets never overlap and respect slab bounds.
        assert!(snap.utf8_slab().len() >= 100 * 8);
        assert!(snap.utf16_slab().len() >= 100 * 8);
        for i in 0..99 {
            let cur = snap.entry(i);
            let next = snap.entry(i + 1);
            assert_eq!(
                cur.utf16_off + u32::from(cur.utf16_len),
                next.utf16_off,
                "UTF-16 slab entries must be packed contiguously"
            );
        }
    }

    #[test]
    fn test_split_stem_ext_dotfiles_and_dirs() {
        assert_eq!(split_stem_ext(".gitignore", false), (0, 10));
        assert_eq!(split_stem_ext("archive.tar.gz", false), (0, 11));
        assert_eq!(split_stem_ext("my.folder", true), (0, 9));
        assert_eq!(split_stem_ext("report.pdf", false), (0, 6));
        assert_eq!(split_stem_ext("README", false), (0, 6));
        assert_eq!(split_stem_ext(".env.local", false), (0, 4));
    }

    #[test]
    fn test_validate_filename_illegal_and_reserved() {
        assert!(validate_filename("foo:bar").is_err());
        assert!(validate_filename("CON").is_err());
        assert!(validate_filename("con.txt").is_err());
        assert!(validate_filename("nul").is_err());
        assert!(validate_filename("LPT1").is_err());
        assert!(validate_filename("").is_err());
        assert!(validate_filename("foo.").is_err());
        assert!(validate_filename("foo ").is_err());
        assert!(validate_filename("a/b").is_err());
        assert!(validate_filename("a\\b").is_err());
        assert!(validate_filename("valid_file-01.txt").is_ok());
        assert!(validate_filename(".gitignore").is_ok());
    }

    #[test]
    fn test_snapshot_all_ascii_and_byte_slices() {
        let mut default_snap = DirSnapshot::default();
        assert!(default_snap.all_ascii());
        assert!(DirSnapshot::new().all_ascii());

        default_snap.push_entry("report_2.pdf", "sub\\report_2.pdf", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        assert!(default_snap.all_ascii());
        assert_eq!(default_snap.name_bytes(0), b"report_2.pdf");
        assert_eq!(default_snap.ext_bytes(0), b"pdf");
        assert_eq!(default_snap.rel_path_bytes(0), b"sub\\report_2.pdf");

        let mut non_ascii_name = DirSnapshot::with_capacity(4);
        assert!(non_ascii_name.all_ascii());
        non_ascii_name.push_entry("café.txt", "sub\\cafe.txt", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        assert!(!non_ascii_name.all_ascii());
        assert_eq!(non_ascii_name.name_bytes(0), "café.txt".as_bytes());
        assert_eq!(non_ascii_name.ext_bytes(0), b"txt");
        assert_eq!(non_ascii_name.rel_path_bytes(0), b"sub\\cafe.txt");

        let mut non_ascii_rel = DirSnapshot::with_capacity(4);
        non_ascii_rel.push_entry("cafe.txt", "café\\cafe.txt", 10, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        assert!(!non_ascii_rel.all_ascii());
        assert_eq!(non_ascii_rel.rel_path_bytes(0), "café\\cafe.txt".as_bytes());
    }

    #[test]
    fn test_snapshot_rel_path_exceeding_u16_max() {
        assert!(std::mem::size_of::<FileEntry>() <= 64);
        let mut snap = DirSnapshot::new();
        let long_rel = "あ".repeat(25_000); // 75,000 UTF-8 bytes (> u16::MAX)
        assert!(long_rel.len() > u16::MAX as usize);
        let idx = snap.push_entry("leaf.txt", &long_rel, 42, 1, 1, 0x20, -1, EntryFlags::ARCHIVE);
        assert_eq!(snap.rel_path_str(idx), long_rel);
        assert_eq!(snap.rel_path_bytes(idx), long_rel.as_bytes());
    }
}
