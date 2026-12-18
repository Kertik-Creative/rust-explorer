use std::collections::HashSet;
use std::ops::Range;
use std::path::{Path, PathBuf};

use windows::core::PCWSTR;
use windows::Win32::Foundation::{FILETIME, HWND, SYSTEMTIME};
use windows::Win32::Globalization::{GetDateFormatEx, GetTimeFormatEx, DATE_SHORTDATE, TIME_NOSECONDS};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_PARAGRAPH_ALIGNMENT_NEAR,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_EMERGENCY_BREAK,
};
use windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows::Win32::System::Time::FileTimeToSystemTime;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    VK_DOWN, VK_END, VK_HOME, VK_LEFT, VK_NEXT, VK_PRIOR, VK_RIGHT, VK_UP,
};

use crate::core::snapshot::{
    split_stem_ext, DirSnapshot, EntryFlags, Location, SortColumn, SortOrder, ViewMode,
};
use crate::shell::icons::{IconAndThumbCache, IconSizeBucket};
use crate::ui::controls::status_bar::format_byte_size;
use crate::ui::controls::FluentScrollbar;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const DETAILS_HEADER_H_DIP: f32 = 30.0;
const DETAILS_ROW_H_DIP: f32 = 28.0;
const SCROLLBAR_RESERVE_DIP: f32 = 14.0;
const MIN_COL_WIDTH_DIP: f32 = 48.0;

#[derive(Debug, Clone, Copy)]
struct GridSpec {
    cols: usize,
    cell_w: f32,
    cell_h: f32,
    icon_dip: f32,
    gap_x: f32,
    gap_y: f32,
    pad_x: f32,
    pad_y: f32,
}

#[derive(Debug, Clone)]
struct MarqueeState {
    start_x: f32,
    start_y: f32,
    cur_x: f32,
    cur_y: f32,
    ctrl: bool,
    initial_selection: HashSet<usize>,
}

/// Interactive hit target inside [`ViewportState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewportHit {
    Item(usize),
    ColumnHeader(usize),
    ColumnDivider(usize),
    Scrollbar,
    Background,
}

/// Formats a Win32 `FILETIME` (`u64` 100-ns intervals since 1601) in the user's locale short date/time.
pub fn format_filetime(ft_u64: u64) -> String {
    if ft_u64 == 0 {
        return String::new();
    }
    let ft = FILETIME {
        dwLowDateTime: (ft_u64 & 0xFFFF_FFFF) as u32,
        dwHighDateTime: (ft_u64 >> 32) as u32,
    };
    let mut local_ft = FILETIME::default();
    let mut st = SYSTEMTIME::default();
    unsafe {
        if FileTimeToLocalFileTime(&ft, &mut local_ft).is_err() {
            return String::new();
        }
        if FileTimeToSystemTime(&local_ft, &mut st).is_err() {
            return String::new();
        }
    }
    let mut date_buf = [0u16; 64];
    let mut time_buf = [0u16; 64];
    let dlen = unsafe {
        GetDateFormatEx(
            PCWSTR::null(),
            DATE_SHORTDATE,
            Some(&st),
            PCWSTR::null(),
            Some(&mut date_buf),
            PCWSTR::null(),
        )
    };
    let tlen = unsafe {
        GetTimeFormatEx(
            PCWSTR::null(),
            TIME_NOSECONDS,
            Some(&st),
            PCWSTR::null(),
            Some(&mut time_buf),
        )
    };
    if dlen > 1 && tlen > 1 {
        let d = String::from_utf16_lossy(&date_buf[..(dlen as usize - 1)]);
        let t = String::from_utf16_lossy(&time_buf[..(tlen as usize - 1)]);
        return format!("{d} {t}");
    }
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute
    )
}

/// Formats a file byte count matching Windows Explorer Details view (`ceil(bytes / 1024)` in KB).
pub fn format_details_kb_size(bytes: u64) -> String {
    let kb = if bytes == 0 { 0 } else { bytes.div_ceil(1024) };
    let digits = kb.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3 + 3);
    for (idx, ch) in digits.chars().enumerate() {
        if idx > 0 && (digits.len() - idx).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out.push_str(" KB");
    out
}

/// Formats a concise Windows Explorer item type string from extension and directory flag.
pub fn format_entry_type(ext: &str, is_dir: bool) -> String {
    if is_dir {
        "File folder".to_string()
    } else if ext.is_empty() {
        "File".to_string()
    } else {
        format!("{} File", ext.to_ascii_uppercase())
    }
}

/// Walks up from `deleted_path` to the nearest existing ancestor directory, falling back to
/// `Location::ThisPc` if no ancestor exists.
pub fn resolve_fallback_location(deleted_path: &Path) -> Location {
    let mut current = deleted_path.parent();
    while let Some(parent) = current {
        if !parent.as_os_str().is_empty() && parent.is_dir() {
            return Location::Path(parent.to_path_buf());
        }
        current = parent.parent();
    }
    Location::ThisPc
}

/// Virtualized content viewport supporting all 7 Windows 11 Explorer view modes, column header
/// resizing/sorting, `Shift`/`Ctrl`/`Ctrl+A` selection, rubberband marquee, keyboard navigation,
/// Recycle Bin rendering, and bounded thumbnail prefetching.
#[derive(Debug, Clone)]
pub struct ViewportState {
    pub view_mode: ViewMode,
    pub sort_col: SortColumn,
    pub sort_order: SortOrder,
    pub scroll_offset: f32,
    pub rect: Rect,
    pub col_widths: [f32; 4],
    pub is_recycle_bin: bool,
    pub show_extensions: bool,
    pub anchor_idx: Option<usize>,
    pub focused_idx: Option<usize>,
    pub hovered_idx: Option<usize>,
    pub hovered_header: Option<usize>,
    pub hovered_divider: Option<usize>,
    pub scrollbar: FluentScrollbar,
    resizing_col: Option<(usize, f32, f32)>,
    marquee: Option<MarqueeState>,
}

impl Default for ViewportState {
    fn default() -> Self {
        Self::new()
    }
}

impl ViewportState {
    pub fn new() -> Self {
        Self {
            view_mode: ViewMode::Details,
            sort_col: SortColumn::Name,
            sort_order: SortOrder::Ascending,
            scroll_offset: 0.0,
            rect: Rect::ZERO,
            col_widths: [320.0, 170.0, 140.0, 100.0],
            is_recycle_bin: false,
            show_extensions: true,
            anchor_idx: None,
            focused_idx: None,
            hovered_idx: None,
            hovered_header: None,
            hovered_divider: None,
            scrollbar: FluentScrollbar::new(),
            resizing_col: None,
            marquee: None,
        }
    }

    pub fn set_layout(&mut self, rect: Rect, view_mode: ViewMode) {
        self.rect = rect;
        self.view_mode = view_mode;
    }

    pub fn body_rect(&self) -> Rect {
        if self.view_mode == ViewMode::Details {
            Rect::new(
                self.rect.x,
                self.rect.y + DETAILS_HEADER_H_DIP,
                self.rect.width,
                (self.rect.height - DETAILS_HEADER_H_DIP).max(0.0),
            )
        } else {
            self.rect
        }
    }

    fn grid_spec(&self) -> GridSpec {
        let (cell_w, cell_h, icon_dip, gap_x, gap_y, pad_x, pad_y) = match self.view_mode {
            ViewMode::ExtraLargeIcons => (160.0, 186.0, 128.0, 10.0, 10.0, 12.0, 12.0),
            ViewMode::LargeIcons => (116.0, 136.0, 80.0, 8.0, 8.0, 12.0, 12.0),
            ViewMode::MediumIcons => (88.0, 104.0, 48.0, 8.0, 8.0, 12.0, 12.0),
            ViewMode::SmallIcons => (180.0, 26.0, 16.0, 8.0, 2.0, 10.0, 8.0),
            ViewMode::List => (220.0, 26.0, 16.0, 12.0, 2.0, 10.0, 8.0),
            ViewMode::Tiles => (240.0, 56.0, 40.0, 8.0, 8.0, 12.0, 12.0),
            ViewMode::Details => (
                (self.rect.width - SCROLLBAR_RESERVE_DIP).max(120.0),
                DETAILS_ROW_H_DIP,
                16.0,
                0.0,
                0.0,
                0.0,
                0.0,
            ),
        };

        let cols = if self.view_mode == ViewMode::Details {
            1
        } else {
            let inner_w = (self.rect.width - pad_x * 2.0 - SCROLLBAR_RESERVE_DIP).max(cell_w);
            ((inner_w + gap_x) / (cell_w + gap_x)).floor().max(1.0) as usize
        };

        GridSpec {
            cols,
            cell_w,
            cell_h,
            icon_dip,
            gap_x,
            gap_y,
            pad_x,
            pad_y,
        }
    }

    pub fn column_count(&self) -> usize {
        self.grid_spec().cols
    }

    pub fn content_height(&self, item_count: usize) -> f32 {
        if item_count == 0 {
            return 0.0;
        }
        if self.view_mode == ViewMode::Details {
            return item_count as f32 * DETAILS_ROW_H_DIP;
        }
        let spec = self.grid_spec();
        let rows = item_count.div_ceil(spec.cols);
        spec.pad_y * 2.0
            + rows as f32 * spec.cell_h
            + rows.saturating_sub(1) as f32 * spec.gap_y
    }

    pub fn max_scroll(&self, item_count: usize) -> f32 {
        FluentScrollbar::max_scroll(self.content_height(item_count), self.body_rect().height)
    }

    pub fn clamp_scroll(&mut self, item_count: usize) {
        let max_s = self.max_scroll(item_count);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    /// Computes the exact visible `[start..end)` item index slice in `O(1)` time.
    pub fn visible_range(&self, item_count: usize) -> Range<usize> {
        if item_count == 0 {
            return 0..0;
        }
        let body = self.body_rect();
        if body.height <= 0.0 || body.width <= 0.0 {
            return 0..0;
        }
        let scroll = self.scroll_offset.max(0.0);
        if self.view_mode == ViewMode::Details {
            let first = (scroll / DETAILS_ROW_H_DIP).floor() as usize;
            let last = ((scroll + body.height) / DETAILS_ROW_H_DIP).ceil() as usize;
            return first.min(item_count)..last.min(item_count);
        }

        let spec = self.grid_spec();
        let row_stride = (spec.cell_h + spec.gap_y).max(1.0);
        let first_row = ((scroll - spec.pad_y).max(0.0) / row_stride).floor() as usize;
        let last_row = ((scroll + body.height - spec.pad_y).max(0.0) / row_stride).ceil() as usize;
        let start = first_row.saturating_mul(spec.cols).min(item_count);
        let end = last_row.saturating_mul(spec.cols).min(item_count);
        start..end
    }

    /// Computes `[first_visible - page .. last_visible + page]` for background icon/thumbnail loading.
    pub fn prefetch_range(&self, item_count: usize) -> Range<usize> {
        if item_count == 0 {
            return 0..0;
        }
        let vis = self.visible_range(item_count);
        let page = vis.len().max(16);
        vis.start.saturating_sub(page)..(vis.end.saturating_add(page)).min(item_count)
    }

    /// Returns the item's rectangle in virtual content coordinates (`0, 0` at top-left of body).
    pub fn item_content_rect(&self, idx: usize) -> Rect {
        if self.view_mode == ViewMode::Details {
            let w = (self.rect.width - SCROLLBAR_RESERVE_DIP).max(120.0);
            return Rect::new(0.0, idx as f32 * DETAILS_ROW_H_DIP, w, DETAILS_ROW_H_DIP);
        }
        let spec = self.grid_spec();
        let row = idx / spec.cols;
        let col = idx % spec.cols;
        let x = spec.pad_x + col as f32 * (spec.cell_w + spec.gap_x);
        let y = spec.pad_y + row as f32 * (spec.cell_h + spec.gap_y);
        Rect::new(x, y, spec.cell_w, spec.cell_h)
    }

    /// Returns the item's rectangle in screen/window DIP coordinates.
    pub fn item_rect(&self, idx: usize) -> Rect {
        let c = self.item_content_rect(idx);
        let body = self.body_rect();
        Rect::new(
            body.x + c.x,
            body.y + c.y - self.scroll_offset,
            c.width,
            c.height,
        )
    }

    pub fn icon_bucket_for_view(&self, dpi: u32) -> IconSizeBucket {
        let icon_dip = self.grid_spec().icon_dip;
        IconSizeBucket::from_dip_and_dpi(icon_dip, dpi)
    }

    pub fn column_header_rects(&self) -> [(Rect, Rect, SortColumn); 4] {
        let cols = if self.is_recycle_bin {
            [
                SortColumn::Name,
                SortColumn::OriginalLocation,
                SortColumn::DateDeleted,
                SortColumn::Size,
            ]
        } else {
            [
                SortColumn::Name,
                SortColumn::DateModified,
                SortColumn::ItemType,
                SortColumn::Size,
            ]
        };

        let mut x = self.rect.x + 8.0;
        let y = self.rect.y;
        let h = DETAILS_HEADER_H_DIP;
        let mut out = [(Rect::ZERO, Rect::ZERO, SortColumn::Name); 4];
        for i in 0..4 {
            let w = self.col_widths[i].max(MIN_COL_WIDTH_DIP);
            let hdr_rect = Rect::new(x, y, w, h);
            let div_rect = Rect::new(x + w - 4.0, y, 8.0, h);
            out[i] = (hdr_rect, div_rect, cols[i]);
            x += w;
        }
        out
    }

    pub fn column_for_index(&self, col_idx: usize) -> SortColumn {
        if self.is_recycle_bin {
            match col_idx {
                0 => SortColumn::Name,
                1 => SortColumn::OriginalLocation,
                2 => SortColumn::DateDeleted,
                _ => SortColumn::Size,
            }
        } else {
            match col_idx {
                0 => SortColumn::Name,
                1 => SortColumn::DateModified,
                2 => SortColumn::ItemType,
                _ => SortColumn::Size,
            }
        }
    }

    pub fn column_title(&self, col_idx: usize) -> &'static str {
        if self.is_recycle_bin {
            match col_idx {
                0 => "Name",
                1 => "Original location",
                2 => "Date deleted",
                _ => "Size",
            }
        } else {
            match col_idx {
                0 => "Name",
                1 => "Date modified",
                2 => "Type",
                _ => "Size",
            }
        }
    }

    /// `O(1)` hit test across scrollbar, column headers/dividers, and virtualized items.
    pub fn hit_test(&self, x_dip: f32, y_dip: f32, item_count: usize) -> Option<ViewportHit> {
        if !self.rect.contains(x_dip, y_dip) {
            return None;
        }
        let body = self.body_rect();
        if FluentScrollbar::max_scroll(self.content_height(item_count), body.height) > 0.5
            && FluentScrollbar::hit_strip(body).contains(x_dip, y_dip)
        {
            return Some(ViewportHit::Scrollbar);
        }

        if self.view_mode == ViewMode::Details && y_dip < body.y {
            let headers = self.column_header_rects();
            for (i, (hdr, div, _)) in headers.iter().enumerate() {
                if div.contains(x_dip, y_dip) {
                    return Some(ViewportHit::ColumnDivider(i));
                }
                if hdr.contains(x_dip, y_dip) {
                    return Some(ViewportHit::ColumnHeader(i));
                }
            }
            return Some(ViewportHit::Background);
        }

        if let Some(idx) = self.hit_test_item(x_dip, y_dip, item_count) {
            Some(ViewportHit::Item(idx))
        } else {
            Some(ViewportHit::Background)
        }
    }

    pub fn hit_test_item(&self, x_dip: f32, y_dip: f32, item_count: usize) -> Option<usize> {
        let body = self.body_rect();
        if item_count == 0 || !body.contains(x_dip, y_dip) {
            return None;
        }
        let cx = x_dip - body.x;
        let cy = y_dip - body.y + self.scroll_offset.max(0.0);
        if cx < 0.0 || cy < 0.0 {
            return None;
        }

        if self.view_mode == ViewMode::Details {
            let row = (cy / DETAILS_ROW_H_DIP).floor() as usize;
            if row < item_count && cx < (body.width - SCROLLBAR_RESERVE_DIP).max(120.0) {
                return Some(row);
            }
            return None;
        }

        let spec = self.grid_spec();
        let rel_x = cx - spec.pad_x;
        let rel_y = cy - spec.pad_y;
        if rel_x < 0.0 || rel_y < 0.0 {
            return None;
        }
        let col = (rel_x / (spec.cell_w + spec.gap_x)).floor() as usize;
        let row = (rel_y / (spec.cell_h + spec.gap_y)).floor() as usize;
        if col >= spec.cols {
            return None;
        }
        let idx = row.checked_mul(spec.cols)?.checked_add(col)?;
        if idx < item_count && self.item_content_rect(idx).contains(cx, cy) {
            Some(idx)
        } else {
            None
        }
    }

    pub fn click_item(
        &mut self,
        idx: usize,
        ctrl: bool,
        shift: bool,
        selection: &mut HashSet<usize>,
    ) {
        if shift {
            let anchor = self.anchor_idx.unwrap_or(idx);
            let (lo, hi) = if anchor <= idx {
                (anchor, idx)
            } else {
                (idx, anchor)
            };
            if !ctrl {
                selection.clear();
            }
            for i in lo..=hi {
                selection.insert(i);
            }
            if self.anchor_idx.is_none() {
                self.anchor_idx = Some(idx);
            }
            self.focused_idx = Some(idx);
        } else if ctrl {
            if !selection.remove(&idx) {
                selection.insert(idx);
            }
            self.anchor_idx = Some(idx);
            self.focused_idx = Some(idx);
        } else {
            selection.clear();
            selection.insert(idx);
            self.anchor_idx = Some(idx);
            self.focused_idx = Some(idx);
        }
    }

    pub fn select_all(&mut self, item_count: usize, selection: &mut HashSet<usize>) {
        selection.clear();
        selection.extend(0..item_count);
        if item_count > 0 && self.focused_idx.is_none() {
            self.focused_idx = Some(0);
            self.anchor_idx = Some(0);
        }
    }

    pub fn begin_column_resize(&mut self, col_idx: usize, x_dip: f32) {
        if col_idx < self.col_widths.len() {
            self.resizing_col = Some((col_idx, x_dip, self.col_widths[col_idx]));
        }
    }

    pub fn update_column_resize(&mut self, x_dip: f32) -> bool {
        if let Some((col_idx, start_x, orig_w)) = self.resizing_col {
            self.col_widths[col_idx] = (orig_w + (x_dip - start_x)).max(MIN_COL_WIDTH_DIP);
            return true;
        }
        false
    }

    pub fn end_column_resize(&mut self) -> bool {
        self.resizing_col.take().is_some()
    }

    pub fn is_resizing_column(&self) -> bool {
        self.resizing_col.is_some()
    }

    pub fn begin_marquee(
        &mut self,
        x_dip: f32,
        y_dip: f32,
        ctrl: bool,
        selection: &HashSet<usize>,
    ) {
        let body = self.body_rect();
        let cx = (x_dip - body.x).max(0.0);
        let cy = (y_dip - body.y + self.scroll_offset.max(0.0)).max(0.0);
        self.marquee = Some(MarqueeState {
            start_x: cx,
            start_y: cy,
            cur_x: cx,
            cur_y: cy,
            ctrl,
            initial_selection: if ctrl {
                selection.clone()
            } else {
                HashSet::new()
            },
        });
    }

    pub fn is_marquee_active(&self) -> bool {
        self.marquee.is_some()
    }

    pub fn update_marquee(
        &mut self,
        x_dip: f32,
        y_dip: f32,
        item_count: usize,
        selection: &mut HashSet<usize>,
    ) {
        let body = self.body_rect();
        let cx = (x_dip - body.x).clamp(0.0, body.width.max(0.0));
        let cy = (y_dip - body.y + self.scroll_offset.max(0.0)).max(0.0);
        let (min_x, max_x, min_y, max_y, ctrl, initial) = {
            let Some(m) = self.marquee.as_mut() else {
                return;
            };
            m.cur_x = cx;
            m.cur_y = cy;
            (
                m.start_x.min(m.cur_x),
                m.start_x.max(m.cur_x),
                m.start_y.min(m.cur_y),
                m.start_y.max(m.cur_y),
                m.ctrl,
                m.initial_selection.clone(),
            )
        };

        selection.clear();
        if ctrl {
            selection.extend(initial);
        }
        if item_count == 0 {
            return;
        }

        if self.view_mode == ViewMode::Details {
            let first_row = (min_y / DETAILS_ROW_H_DIP).floor() as usize;
            let last_row = (max_y / DETAILS_ROW_H_DIP).floor() as usize;
            let end = last_row.min(item_count.saturating_sub(1));
            for row in first_row..=end {
                let r = self.item_content_rect(row);
                if rects_intersect(min_x, min_y, max_x, max_y, r) {
                    selection.insert(row);
                }
            }
            return;
        }

        let spec = self.grid_spec();
        let row_stride = (spec.cell_h + spec.gap_y).max(1.0);
        let col_stride = (spec.cell_w + spec.gap_x).max(1.0);
        let first_row = ((min_y - spec.pad_y).max(0.0) / row_stride).floor() as usize;
        let last_row = ((max_y - spec.pad_y).max(0.0) / row_stride).floor() as usize;
        let first_col = ((min_x - spec.pad_x).max(0.0) / col_stride).floor() as usize;
        let last_col = ((max_x - spec.pad_x).max(0.0) / col_stride)
            .floor()
            .min((spec.cols.saturating_sub(1)) as f32) as usize;

        for row in first_row..=last_row {
            let row_base = row.saturating_mul(spec.cols);
            if row_base >= item_count {
                break;
            }
            for col in first_col..=last_col {
                let idx = row_base + col;
                if idx >= item_count {
                    break;
                }
                let r = self.item_content_rect(idx);
                if rects_intersect(min_x, min_y, max_x, max_y, r) {
                    selection.insert(idx);
                }
            }
        }
    }

    pub fn end_marquee(&mut self) -> bool {
        self.marquee.take().is_some()
    }

    pub fn ensure_visible(&mut self, idx: usize, item_count: usize) {
        if idx >= item_count {
            return;
        }
        let body = self.body_rect();
        if body.height <= 0.0 {
            return;
        }
        let c = self.item_content_rect(idx);
        if c.y < self.scroll_offset {
            self.scroll_offset = c.y;
        } else if c.bottom() > self.scroll_offset + body.height {
            self.scroll_offset = c.bottom() - body.height;
        }
        self.clamp_scroll(item_count);
    }

    /// Handles arrow/Home/End/PageUp/PageDown keyboard navigation and updates selection.
    pub fn navigate_key(
        &mut self,
        vk: u16,
        shift: bool,
        ctrl: bool,
        item_count: usize,
        selection: &mut HashSet<usize>,
    ) -> bool {
        if item_count == 0 {
            return false;
        }
        let cols = self.column_count().max(1);
        let was_none = self.focused_idx.is_none();
        let cur = self.focused_idx.unwrap_or(0).min(item_count - 1);
        let page_items = self.visible_range(item_count).len().max(cols);

        let next = if was_none {
            match vk {
                x if x == VK_UP.0
                    || x == VK_DOWN.0
                    || x == VK_LEFT.0
                    || x == VK_RIGHT.0
                    || x == VK_HOME.0
                    || x == VK_PRIOR.0 =>
                {
                    0
                }
                x if x == VK_END.0 || x == VK_NEXT.0 => item_count - 1,
                _ => return false,
            }
        } else {
            match vk {
                x if x == VK_UP.0 => {
                    if cols > 1 && cur < cols {
                        cur
                    } else {
                        cur.saturating_sub(cols)
                    }
                }
                x if x == VK_DOWN.0 => {
                    if cols > 1 && (cur / cols) == ((item_count - 1) / cols) {
                        cur
                    } else {
                        (cur + cols).min(item_count - 1)
                    }
                }
                x if x == VK_LEFT.0 => cur.saturating_sub(1),
                x if x == VK_RIGHT.0 => (cur + 1).min(item_count - 1),
                x if x == VK_HOME.0 => 0,
                x if x == VK_END.0 => item_count - 1,
                x if x == VK_PRIOR.0 => cur.saturating_sub(page_items),
                x if x == VK_NEXT.0 => (cur + page_items).min(item_count - 1),
                _ => return false,
            }
        };

        if shift {
            let anchor = self.anchor_idx.unwrap_or(cur);
            self.anchor_idx = Some(anchor);
            let (lo, hi) = if anchor <= next {
                (anchor, next)
            } else {
                (next, anchor)
            };
            if !ctrl {
                selection.clear();
            }
            for i in lo..=hi {
                selection.insert(i);
            }
        } else if !ctrl {
            selection.clear();
            selection.insert(next);
            self.anchor_idx = Some(next);
        }
        self.focused_idx = Some(next);
        self.ensure_visible(next, item_count);
        true
    }

    pub fn on_mouse_wheel(&mut self, delta_y: f32, item_count: usize) -> bool {
        let max_s = self.max_scroll(item_count);
        if max_s <= 0.0 {
            return false;
        }
        let prev = self.scroll_offset;
        self.scroll_offset = (self.scroll_offset - delta_y * 48.0).clamp(0.0, max_s);
        (self.scroll_offset - prev).abs() > 0.01
    }

    pub fn entry_full_path(
        base_dir: Option<&Path>,
        snap: &DirSnapshot,
        entry_idx: usize,
    ) -> Option<PathBuf> {
        let dir = base_dir?;
        let rel = snap.rel_path_str(entry_idx);
        if rel.is_empty() {
            Some(dir.join(snap.name_str(entry_idx)))
        } else {
            Some(dir.join(rel))
        }
    }

    pub fn uses_system_icon_only(&self) -> bool {
        matches!(
            self.view_mode,
            ViewMode::Details | ViewMode::List | ViewMode::SmallIcons
        )
    }

    pub fn empty_state_message<'a>(&self, status_error: Option<&'a str>) -> &'a str {
        if let Some(err) = status_error.filter(|s| !s.is_empty()) {
            err
        } else if self.is_recycle_bin {
            "Recycle Bin is empty."
        } else {
            "This folder is empty."
        }
    }

    /// Requests icons/thumbnails ONLY for the `[first_visible - page .. last_visible + page]` window.
    #[allow(clippy::too_many_arguments)]
    pub fn request_visible_thumbnails(
        &self,
        base_dir: Option<&Path>,
        snap: &DirSnapshot,
        view_indices: &[u32],
        icon_cache: &IconAndThumbCache,
        scope_id: u64,
        generation: u64,
        hwnd: HWND,
        notify_msg: u32,
        dpi: u32,
    ) {
        let Some(dir) = base_dir else {
            return;
        };
        let bucket = self.icon_bucket_for_view(dpi);
        let prefetch = self.prefetch_range(view_indices.len());
        let icon_only = self.uses_system_icon_only();
        for view_idx in prefetch {
            let entry_idx = view_indices[view_idx] as usize;
            let Some(full) = Self::entry_full_path(Some(dir), snap, entry_idx) else {
                continue;
            };
            if icon_only {
                let entry = snap.entry(entry_idx);
                let is_dir = entry.flags.contains(EntryFlags::DIR);
                let sys_idx = (entry.icon_index >= 0).then_some(entry.icon_index);
                icon_cache.request_icon_for_path_scoped(
                    &full,
                    is_dir,
                    sys_idx,
                    bucket,
                    scope_id,
                    generation,
                    Some(hwnd),
                    notify_msg,
                );
            } else {
                icon_cache.request_thumbnail_scoped(
                    &full,
                    bucket,
                    scope_id,
                    generation,
                    Some(hwnd),
                    notify_msg,
                );
            }
        }
    }

    fn display_name<'a>(&self, snap: &'a DirSnapshot, entry_idx: usize, is_dir: bool) -> &'a str {
        let name = snap.name_str(entry_idx);
        if self.show_extensions || is_dir || self.is_recycle_bin {
            name
        } else {
            let (s, e) = split_stem_ext(name, false);
            &name[s..e]
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &self,
        rt: &mut WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        snap: &DirSnapshot,
        view_indices: &[u32],
        selection: &HashSet<usize>,
        base_dir: Option<&Path>,
        icon_cache: &IconAndThumbCache,
        dpi: u32,
        window_focused: bool,
        status_error: Option<&str>,
    ) {
        if self.rect.width <= 0.0 || self.rect.height <= 0.0 {
            return;
        }

        if self.view_mode == ViewMode::Details {
            self.render_details_header(rt, graphics, theme);
        }

        let body = self.body_rect();
        if body.width <= 0.0 || body.height <= 0.0 {
            return;
        }

        rt.push_clip(body);

        if view_indices.is_empty() {
            let empty_msg = self.empty_state_message(status_error);
            let msg_color = if status_error.is_some_and(|s| !s.is_empty()) {
                theme.text_primary
            } else {
                theme.text_secondary
            };
            let msg_rect = Rect::new(
                body.x + 16.0,
                body.y + 24.0,
                (body.width - 32.0).max(0.0),
                48.0,
            );
            if msg_rect.width > 0.0 {
                if let Ok(layout) = graphics.create_text_layout(
                    empty_msg,
                    &graphics.text_body,
                    msg_rect.width,
                    msg_rect.height,
                ) {
                    unsafe {
                        let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                        let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
                    }
                    rt.draw_text_layout(msg_rect.x, msg_rect.y, &layout, msg_color);
                } else {
                    rt.draw_text(empty_msg, &graphics.text_body, msg_rect, msg_color);
                }
            }
            rt.pop_clip();
            return;
        }

        let bucket = self.icon_bucket_for_view(dpi);
        let vis = self.visible_range(view_indices.len());
        let icon_only = self.uses_system_icon_only();

        for view_idx in vis {
            let entry_idx = view_indices[view_idx] as usize;
            let item_rect = self.item_rect(view_idx);
            let is_selected = selection.contains(&view_idx);
            let is_hovered = self.hovered_idx == Some(view_idx);

            if is_selected {
                let sel_bg = if window_focused {
                    theme.row_selected
                } else {
                    theme.row_selected_inactive
                };
                rt.fill_rounded_rect(item_rect.inset(2.0, 1.0), 4.0, 4.0, sel_bg);
            } else if is_hovered {
                rt.fill_rounded_rect(item_rect.inset(2.0, 1.0), 4.0, 4.0, theme.row_hover);
            }

            let entry = snap.entry(entry_idx);
            let is_dir = entry.flags.contains(EntryFlags::DIR);
            let is_hidden = entry.flags.contains(EntryFlags::HIDDEN);
            let opacity = if is_hidden { 0.55 } else { 1.0 };
            let name = self.display_name(snap, entry_idx, is_dir);
            let full_path = Self::entry_full_path(base_dir, snap, entry_idx);
            let thumb = full_path.as_deref().and_then(|p| {
                if icon_only {
                    icon_cache.get_cached_icon_for_path(p, bucket).or_else(|| {
                        (entry.icon_index >= 0)
                            .then(|| icon_cache.get_cached_icon(entry.icon_index, bucket))
                            .flatten()
                    })
                } else {
                    icon_cache
                        .get_cached_thumbnail(p, bucket)
                        .or_else(|| icon_cache.get_cached_icon_for_path(p, bucket))
                        .or_else(|| {
                            (entry.icon_index >= 0)
                                .then(|| icon_cache.get_cached_icon(entry.icon_index, bucket))
                                .flatten()
                        })
                }
            });

            match self.view_mode {
                ViewMode::Details => {
                    self.render_details_row(
                        rt,
                        graphics,
                        theme,
                        snap,
                        entry_idx,
                        name,
                        is_dir,
                        item_rect,
                        thumb.as_deref(),
                        bucket,
                        opacity,
                    );
                }
                ViewMode::ExtraLargeIcons | ViewMode::LargeIcons | ViewMode::MediumIcons => {
                    self.render_icon_grid_cell(
                        rt,
                        graphics,
                        theme,
                        name,
                        is_dir,
                        item_rect,
                        thumb.as_deref(),
                        bucket,
                        opacity,
                    );
                }
                ViewMode::SmallIcons | ViewMode::List => {
                    self.render_compact_cell(
                        rt,
                        graphics,
                        theme,
                        name,
                        is_dir,
                        item_rect,
                        thumb.as_deref(),
                        bucket,
                        opacity,
                    );
                }
                ViewMode::Tiles => {
                    self.render_tile_cell(
                        rt,
                        graphics,
                        theme,
                        snap,
                        entry_idx,
                        name,
                        is_dir,
                        item_rect,
                        thumb.as_deref(),
                        bucket,
                        opacity,
                    );
                }
            }
        }

        if let Some(ref m) = self.marquee {
            let x1 = body.x + m.start_x.min(m.cur_x);
            let y1 = body.y + m.start_y.min(m.cur_y) - self.scroll_offset;
            let x2 = body.x + m.start_x.max(m.cur_x);
            let y2 = body.y + m.start_y.max(m.cur_y) - self.scroll_offset;
            let mrect = Rect::new(x1, y1, (x2 - x1).max(1.0), (y2 - y1).max(1.0));
            let mut fill = theme.accent;
            fill.a = 0.20;
            rt.fill_rect(mrect, fill);
            rt.draw_rect(mrect, theme.accent, 1.0);
        }

        rt.pop_clip();

        self.scrollbar.render(
            rt,
            theme,
            body,
            self.content_height(view_indices.len()),
            body.height,
            self.scroll_offset,
        );
    }

    fn render_details_header(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
    ) {
        let hdr_band = Rect::new(self.rect.x, self.rect.y, self.rect.width, DETAILS_HEADER_H_DIP);
        rt.push_clip(hdr_band);

        let headers = self.column_header_rects();
        for (i, (hdr, _, col_enum)) in headers.iter().enumerate() {
            if self.hovered_header == Some(i) {
                rt.fill_rect(*hdr, theme.row_hover);
            }
            let title = self.column_title(i);
            let label_rect = hdr.inset(8.0, 0.0);
            rt.draw_text(title, &graphics.text_small, label_rect, theme.text_secondary);

            if self.sort_col == *col_enum {
                let chev = if self.sort_order == SortOrder::Ascending {
                    "\u{E70E}"
                } else {
                    "\u{E70D}"
                };
                let chev_rect = Rect::new(hdr.right() - 20.0, hdr.y, 16.0, hdr.height);
                rt.draw_text(chev, &graphics.icon_glyph_small, chev_rect, theme.text_secondary);
            }

            let sep_color = if self.hovered_divider == Some(i) {
                theme.accent
            } else {
                theme.border_hairline
            };
            rt.draw_line(
                hdr.right(),
                hdr.y + 6.0,
                hdr.right(),
                hdr.bottom() - 6.0,
                sep_color,
                1.0,
            );
        }
        rt.draw_line(
            self.rect.x,
            hdr_band.bottom(),
            self.rect.right(),
            hdr_band.bottom(),
            theme.border_hairline,
            1.0,
        );
        rt.pop_clip();
    }

    #[allow(clippy::too_many_arguments)]
    fn render_details_row(
        &self,
        rt: &mut WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        snap: &DirSnapshot,
        entry_idx: usize,
        name: &str,
        is_dir: bool,
        row_rect: Rect,
        thumb: Option<&crate::shell::icons::BgraImage>,
        bucket: IconSizeBucket,
        opacity: f32,
    ) {
        let entry = snap.entry(entry_idx);
        let mut x = row_rect.x + 8.0;

        // Col 0: Icon + Name
        let w0 = self.col_widths[0].max(MIN_COL_WIDTH_DIP);
        let icon_rect = Rect::new(x + 6.0, row_rect.y + (row_rect.height - 16.0) * 0.5, 16.0, 16.0);
        draw_item_icon(rt, graphics, theme, is_dir, icon_rect, thumb, bucket, opacity, false);
        let name_rect = Rect::new(x + 28.0, row_rect.y, (w0 - 34.0).max(0.0), row_rect.height);
        rt.draw_text(name, &graphics.text_body, name_rect, theme.text_primary);
        x += w0;

        // Col 1: Date modified (or Original location in Recycle Bin)
        let w1 = self.col_widths[1].max(MIN_COL_WIDTH_DIP);
        let col1_text = if self.is_recycle_bin {
            snap.rel_path_str(entry_idx).to_string()
        } else {
            format_filetime(entry.modified_ft)
        };
        let col1_rect = Rect::new(x + 8.0, row_rect.y, (w1 - 14.0).max(0.0), row_rect.height);
        rt.draw_text(&col1_text, &graphics.text_small, col1_rect, theme.text_secondary);
        x += w1;

        // Col 2: Type (or Date deleted in Recycle Bin)
        let w2 = self.col_widths[2].max(MIN_COL_WIDTH_DIP);
        let col2_text = if self.is_recycle_bin {
            format_filetime(entry.modified_ft)
        } else {
            format_entry_type(snap.ext_str(entry_idx), is_dir)
        };
        let col2_rect = Rect::new(x + 8.0, row_rect.y, (w2 - 14.0).max(0.0), row_rect.height);
        rt.draw_text(&col2_text, &graphics.text_small, col2_rect, theme.text_secondary);
        x += w2;

        // Col 3: Size
        let w3 = self.col_widths[3].max(MIN_COL_WIDTH_DIP);
        if !is_dir || entry.size > 0 {
            let size_str = format_details_kb_size(entry.size);
            let col3_rect = Rect::new(x + 8.0, row_rect.y, (w3 - 14.0).max(0.0), row_rect.height);
            rt.draw_text(&size_str, &graphics.text_small, col3_rect, theme.text_secondary);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_icon_grid_cell(
        &self,
        rt: &mut WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        name: &str,
        is_dir: bool,
        cell_rect: Rect,
        thumb: Option<&crate::shell::icons::BgraImage>,
        bucket: IconSizeBucket,
        opacity: f32,
    ) {
        let icon_dip = self.grid_spec().icon_dip;
        let icon_rect = Rect::new(
            cell_rect.x + (cell_rect.width - icon_dip) * 0.5,
            cell_rect.y + 8.0,
            icon_dip,
            icon_dip,
        );
        draw_item_icon(rt, graphics, theme, is_dir, icon_rect, thumb, bucket, opacity, true);

        let label_y = icon_rect.bottom() + 4.0;
        let label_rect = Rect::new(
            cell_rect.x + 6.0,
            label_y,
            (cell_rect.width - 12.0).max(0.0),
            (cell_rect.bottom() - label_y - 4.0).max(0.0),
        );
        if let Ok(layout) =
            graphics.create_text_layout(name, &graphics.text_small, label_rect.width, label_rect.height)
        {
            unsafe {
                let _ = layout.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK);
                let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
                let _ = layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_NEAR);
            }
            rt.push_clip(label_rect);
            rt.draw_text_layout(label_rect.x, label_rect.y, &layout, theme.text_primary);
            rt.pop_clip();
        } else {
            rt.draw_text(name, &graphics.text_small, label_rect, theme.text_primary);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_compact_cell(
        &self,
        rt: &mut WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        name: &str,
        is_dir: bool,
        cell_rect: Rect,
        thumb: Option<&crate::shell::icons::BgraImage>,
        bucket: IconSizeBucket,
        opacity: f32,
    ) {
        let icon_rect = Rect::new(
            cell_rect.x + 8.0,
            cell_rect.y + (cell_rect.height - 16.0) * 0.5,
            16.0,
            16.0,
        );
        draw_item_icon(rt, graphics, theme, is_dir, icon_rect, thumb, bucket, opacity, false);
        let text_rect = Rect::new(
            icon_rect.right() + 6.0,
            cell_rect.y,
            (cell_rect.width - 34.0).max(0.0),
            cell_rect.height,
        );
        rt.draw_text(name, &graphics.text_small, text_rect, theme.text_primary);
    }

    #[allow(clippy::too_many_arguments)]
    fn render_tile_cell(
        &self,
        rt: &mut WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        snap: &DirSnapshot,
        entry_idx: usize,
        name: &str,
        is_dir: bool,
        cell_rect: Rect,
        thumb: Option<&crate::shell::icons::BgraImage>,
        bucket: IconSizeBucket,
        opacity: f32,
    ) {
        let entry = snap.entry(entry_idx);
        let icon_rect = Rect::new(
            cell_rect.x + 8.0,
            cell_rect.y + (cell_rect.height - 40.0) * 0.5,
            40.0,
            40.0,
        );
        draw_item_icon(rt, graphics, theme, is_dir, icon_rect, thumb, bucket, opacity, true);
        let tx = icon_rect.right() + 10.0;
        let tw = (cell_rect.right() - tx - 8.0).max(0.0);
        let name_rect = Rect::new(tx, cell_rect.y + 8.0, tw, 20.0);
        rt.draw_text(name, &graphics.text_body, name_rect, theme.text_primary);
        let sub = if is_dir {
            "File folder".to_string()
        } else {
            format!(
                "{}  {}",
                format_entry_type(snap.ext_str(entry_idx), false),
                format_byte_size(entry.size)
            )
        };
        let sub_rect = Rect::new(tx, cell_rect.y + 28.0, tw, 18.0);
        rt.draw_text(&sub, &graphics.text_small, sub_rect, theme.text_secondary);
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn draw_item_icon(
    rt: &mut WindowRenderTarget,
    graphics: &SharedGraphics,
    theme: &ThemeTokens,
    is_dir: bool,
    rect: Rect,
    thumb: Option<&crate::shell::icons::BgraImage>,
    bucket: IconSizeBucket,
    opacity: f32,
    large: bool,
) {
    if let Some(img) = thumb {
        rt.draw_bgra_image(img, bucket, rect, opacity);
        return;
    }
    let glyph = if is_dir { "\u{E8B7}" } else { "\u{E8A5}" };
    let mut color = if is_dir {
        crate::ui::theme::argb_to_color_f(0xFFFF_B900)
    } else {
        theme.text_secondary
    };
    color.a *= opacity;
    let fmt = if large {
        &graphics.icon_glyph_large
    } else {
        &graphics.icon_glyph
    };
    rt.draw_text(glyph, fmt, rect, color);
}

fn rects_intersect(min_x: f32, min_y: f32, max_x: f32, max_y: f32, r: Rect) -> bool {
    r.width > 0.0
        && r.height > 0.0
        && min_x < r.right()
        && max_x > r.x
        && min_y < r.bottom()
        && max_y > r.y
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_viewport_virtualized_visible_range_100k_items() {
        let mut vp = ViewportState::new();
        vp.set_layout(Rect::new(224.0, 136.0, 1000.0, 720.0), ViewMode::Details);
        let range = vp.visible_range(100_000);
        assert_eq!(range.start, 0);
        assert!(
            (20..=30).contains(&range.len()),
            "expected ~25 visible items in 720px Details viewport, got {} ({range:?})",
            range.len()
        );

        vp.scroll_offset = 28_000.0;
        let mid_range = vp.visible_range(100_000);
        assert!(mid_range.start > 900);
        assert!((20..=30).contains(&mid_range.len()));

        vp.scroll_offset = 0.0;
        vp.set_layout(Rect::new(224.0, 136.0, 1000.0, 720.0), ViewMode::LargeIcons);
        let grid_range = vp.visible_range(100_000);
        assert_eq!(grid_range.start, 0);
        assert!(
            !grid_range.is_empty() && grid_range.len() <= 80,
            "expected O(1) visible slice in LargeIcons, got {} ({grid_range:?})",
            grid_range.len()
        );

        let prefetch = vp.prefetch_range(100_000);
        assert_eq!(prefetch.start, 0);
        assert!(prefetch.end > grid_range.end);
    }

    #[test]
    fn test_viewport_marquee_and_shift_ctrl_selection() {
        let mut vp = ViewportState::new();
        vp.set_layout(Rect::new(224.0, 136.0, 800.0, 600.0), ViewMode::LargeIcons);
        let mut sel = HashSet::new();

        vp.click_item(1, false, false, &mut sel);
        assert_eq!(sel, HashSet::from([1]));

        // Shift+Click selects contiguous range 1..=4
        vp.click_item(4, false, true, &mut sel);
        assert_eq!(sel, HashSet::from([1, 2, 3, 4]));

        // Ctrl+Click toggles item 2 off and item 6 on
        vp.click_item(2, true, false, &mut sel);
        vp.click_item(6, true, false, &mut sel);
        assert_eq!(sel, HashSet::from([1, 3, 4, 6]));

        // Marquee rectangle intersecting items 0 and 1 in content space
        let r0 = vp.item_content_rect(0);
        let r1 = vp.item_content_rect(1);
        let start_x = vp.rect.x + r0.x + 2.0;
        let start_y = vp.rect.y + r0.y + 2.0;
        let end_x = vp.rect.x + r1.right() - 2.0;
        let end_y = vp.rect.y + r1.bottom() - 2.0;

        vp.begin_marquee(start_x, start_y, false, &sel);
        vp.update_marquee(end_x, end_y, 20, &mut sel);
        vp.end_marquee();
        assert!(sel.contains(&0));
        assert!(sel.contains(&1));
        assert!(!sel.contains(&6));
    }

    #[test]
    fn test_deleted_dir_fallback_location() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let existing = tmp.path().join("existing_parent");
        std::fs::create_dir_all(&existing).expect("create existing");
        let deleted = existing.join("removed_a").join("removed_b");
        assert_eq!(
            resolve_fallback_location(&deleted),
            Location::Path(existing.clone())
        );

        let missing_drive = Path::new(r"Q:\nonexistent_drive_folder_xyz\sub");
        if !Path::new(r"Q:\").exists() {
            assert_eq!(resolve_fallback_location(missing_drive), Location::ThisPc);
        }
    }

    #[test]
    fn test_viewport_recycle_bin_columns_and_keyboard_navigation() {
        let mut vp = ViewportState::new();
        vp.is_recycle_bin = true;
        vp.set_layout(Rect::new(224.0, 136.0, 900.0, 400.0), ViewMode::Details);
        assert_eq!(vp.column_title(1), "Original location");
        assert_eq!(vp.column_title(2), "Date deleted");
        assert_eq!(vp.column_for_index(1), SortColumn::OriginalLocation);
        assert_eq!(vp.column_for_index(2), SortColumn::DateDeleted);

        let mut sel = HashSet::new();
        assert!(vp.navigate_key(VK_DOWN.0, false, false, 50, &mut sel));
        assert_eq!(sel, HashSet::from([0]));
        assert!(vp.navigate_key(VK_DOWN.0, true, false, 50, &mut sel));
        assert_eq!(sel, HashSet::from([0, 1]));
        assert!(vp.navigate_key(VK_END.0, false, false, 50, &mut sel));
        assert_eq!(sel, HashSet::from([49]));
        assert!(vp.scroll_offset > 0.0);
    }

    #[test]
    fn test_viewport_status_error_banner_message() {
        let mut vp = ViewportState::new();
        assert_eq!(vp.empty_state_message(None), "This folder is empty.");
        assert_eq!(
            vp.empty_state_message(Some("Access to the specified path was denied.")),
            "Access to the specified path was denied."
        );
        vp.is_recycle_bin = true;
        assert_eq!(vp.empty_state_message(None), "Recycle Bin is empty.");
        assert_eq!(
            vp.empty_state_message(Some("Custom error")),
            "Custom error"
        );
    }

    #[test]
    fn test_viewport_ctrl_shift_arrow_and_grid_boundaries() {
        let mut vp = ViewportState::new();
        // 800px width in LargeIcons => multiple columns
        vp.set_layout(Rect::new(0.0, 0.0, 800.0, 600.0), ViewMode::LargeIcons);
        let cols = vp.column_count();
        assert!(cols >= 4, "expected >= 4 grid cols, got {cols}");

        // Initial VK_RIGHT with focused_idx == None lands on 0 (not 1).
        let mut sel = HashSet::new();
        assert!(vp.navigate_key(VK_RIGHT.0, false, false, 10, &mut sel));
        assert_eq!(vp.focused_idx, Some(0));
        assert_eq!(sel, HashSet::from([0]));

        // Move to col 2 in row 0 -> VK_UP must stay on col 2 (not jump to 0).
        assert!(vp.navigate_key(VK_RIGHT.0, false, false, 10, &mut sel));
        assert!(vp.navigate_key(VK_RIGHT.0, false, false, 10, &mut sel));
        assert_eq!(vp.focused_idx, Some(2));
        assert!(vp.navigate_key(VK_UP.0, false, false, 10, &mut sel));
        assert_eq!(vp.focused_idx, Some(2));

        // On last row item (cols), VK_DOWN must stay on item (cols) instead of jumping to 9.
        vp.click_item(cols, false, false, &mut sel);
        assert!(vp.navigate_key(VK_DOWN.0, false, false, cols + 2, &mut sel));
        assert_eq!(vp.focused_idx, Some(cols));

        // Ctrl+Shift+Arrow preserves non-contiguous selections.
        let mut sel2 = HashSet::from([0]);
        vp.click_item(2, true, false, &mut sel2); // anchor=2, sel2={0,2}
        assert!(vp.navigate_key(VK_RIGHT.0, true, true, 10, &mut sel2));
        assert!(sel2.contains(&0));
        assert!(sel2.contains(&2));
        assert!(sel2.contains(&3));
    }

    #[test]
    fn test_viewport_explorer_kb_size_and_filetime() {
        assert_eq!(format_details_kb_size(0), "0 KB");
        assert_eq!(format_details_kb_size(1), "1 KB");
        assert_eq!(format_details_kb_size(500), "1 KB");
        assert_eq!(format_details_kb_size(1_572_864), "1,536 KB");
        let ft = format_filetime(133_500_000_000_000_000);
        assert!(!ft.is_empty());
    }
}
