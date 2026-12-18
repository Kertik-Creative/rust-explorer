use std::collections::HashSet;
use std::path::Path;

use crate::core::snapshot::{DirSnapshot, EntryFlags, Location};
use crate::shell::icons::{IconAndThumbCache, IconSizeBucket};
use crate::ui::controls::status_bar::format_byte_size;
use crate::ui::controls::tab_bar::{location_glyph, location_title};
use crate::ui::controls::viewport::{
    draw_item_icon, format_entry_type, format_filetime, ViewportState,
};
use crate::ui::controls::FluentScrollbar;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const DETAILS_PAD_DIP: f32 = 16.0;
const PREVIEW_BOX_H_DIP: f32 = 124.0;
const FIELD_ROW_H_DIP: f32 = 42.0;

fn format_attributes(flags: EntryFlags) -> String {
    let mut parts = Vec::new();
    if flags.contains(EntryFlags::READONLY) {
        parts.push("Read-only");
    }
    if flags.contains(EntryFlags::HIDDEN) {
        parts.push("Hidden");
    }
    if flags.contains(EntryFlags::SYSTEM) {
        parts.push("System");
    }
    if flags.contains(EntryFlags::ARCHIVE) {
        parts.push("Archive");
    }
    if parts.is_empty() {
        "Normal".to_string()
    } else {
        parts.join(", ")
    }
}

/// Right-hand Details pane displaying a large thumbnail/icon preview and metadata for the
/// current location or selected item(s).
#[derive(Debug, Clone, Default)]
pub struct DetailsPaneState {
    pub rect: Rect,
    pub scroll_offset: f32,
    pub content_height: f32,
    pub scrollbar: FluentScrollbar,
}

impl DetailsPaneState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
        let max_s = FluentScrollbar::max_scroll(self.content_height, rect.height);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    pub fn on_mouse_wheel(&mut self, delta_y: f32) -> bool {
        let max_s = FluentScrollbar::max_scroll(self.content_height, self.rect.height);
        if max_s <= 0.0 {
            return false;
        }
        let prev = self.scroll_offset;
        self.scroll_offset = (self.scroll_offset - delta_y * 40.0).clamp(0.0, max_s);
        (self.scroll_offset - prev).abs() > 0.01
    }

    pub fn on_mouse_move(&mut self, x_dip: f32, y_dip: f32) -> bool {
        let (sb_changed, next_scroll) = self.scrollbar.on_mouse_move(
            self.rect,
            x_dip,
            y_dip,
            self.content_height,
            self.rect.height,
            self.scroll_offset,
        );
        let mut changed = sb_changed;
        if let Some(s) = next_scroll {
            if (self.scroll_offset - s).abs() > 0.01 {
                self.scroll_offset = s;
                changed = true;
            }
        }
        changed
    }

    pub fn on_mouse_down(&mut self, x_dip: f32, y_dip: f32) -> bool {
        if let Some(next_scroll) = self.scrollbar.on_mouse_down(
            self.rect,
            x_dip,
            y_dip,
            self.content_height,
            self.rect.height,
            self.scroll_offset,
        ) {
            self.scroll_offset = next_scroll;
            return true;
        }
        false
    }

    pub fn on_mouse_up(&mut self) -> bool {
        self.scrollbar.on_mouse_up()
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        rt: &mut WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        location: &Location,
        snap: &DirSnapshot,
        view_indices: &[u32],
        selection: &HashSet<usize>,
        base_dir: Option<&Path>,
        icon_cache: &IconAndThumbCache,
        dpi: u32,
    ) {
        if self.rect.width <= 0.0 || self.rect.height <= 0.0 {
            return;
        }

        rt.push_clip(self.rect);

        let inner_w = (self.rect.width - DETAILS_PAD_DIP * 2.0 - 10.0).max(40.0);
        let x = self.rect.x + DETAILS_PAD_DIP;
        let mut y = self.rect.y + DETAILS_PAD_DIP - self.scroll_offset;

        // Preview card
        let preview_rect = Rect::new(x, y, inner_w, PREVIEW_BOX_H_DIP);
        rt.fill_rounded_rect(preview_rect, 8.0, 8.0, theme.surface_base);
        rt.draw_rounded_rect(preview_rect, 8.0, 8.0, theme.border_hairline, 1.0);

        let is_recycle = matches!(location, Location::RecycleBin);
        let selected_entries: Vec<usize> = selection
            .iter()
            .filter_map(|&vi| view_indices.get(vi).map(|&ei| ei as usize))
            .collect();

        let mut fields: Vec<(&str, String)> = Vec::new();
        let heading: String;

        if selected_entries.is_empty() {
            heading = location_title(location);
            let icon_rect = Rect::new(
                preview_rect.x + (preview_rect.width - 48.0) * 0.5,
                preview_rect.y + (preview_rect.height - 48.0) * 0.5,
                48.0,
                48.0,
            );
            rt.draw_text(
                location_glyph(location),
                &graphics.icon_glyph_large,
                icon_rect,
                theme.accent,
            );
            fields.push((
                "Location",
                match location {
                    Location::Path(p) => p.to_string_lossy().into_owned(),
                    _ => heading.clone(),
                },
            ));
            fields.push(("Items", format!("{}", view_indices.len())));
        } else if selected_entries.len() == 1 {
            let entry_idx = selected_entries[0];
            let entry = snap.entry(entry_idx);
            let is_dir = entry.flags.contains(EntryFlags::DIR);
            heading = snap.name_str(entry_idx).to_string();

            let bucket = IconSizeBucket::from_dip_and_dpi(96.0, dpi);
            let full_path = ViewportState::entry_full_path(base_dir, snap, entry_idx);
            let thumb = full_path
                .as_deref()
                .and_then(|p| icon_cache.get_cached_thumbnail(p, bucket))
                .or_else(|| {
                    (entry.icon_index >= 0)
                        .then(|| icon_cache.get_cached_icon(entry.icon_index, bucket))
                        .flatten()
                });
            let icon_rect = Rect::new(
                preview_rect.x + (preview_rect.width - 80.0) * 0.5,
                preview_rect.y + (preview_rect.height - 80.0) * 0.5,
                80.0,
                80.0,
            );
            draw_item_icon(
                rt,
                graphics,
                theme,
                is_dir,
                icon_rect,
                thumb.as_deref(),
                bucket,
                1.0,
                true,
            );

            fields.push(("Type", format_entry_type(snap.ext_str(entry_idx), is_dir)));
            if !is_dir || entry.size > 0 {
                fields.push(("Size", format_byte_size(entry.size)));
            }
            if is_recycle {
                let orig = snap.rel_path_str(entry_idx);
                if !orig.is_empty() {
                    fields.push(("Original location", orig.to_string()));
                }
                let deleted = format_filetime(entry.modified_ft);
                if !deleted.is_empty() {
                    fields.push(("Date deleted", deleted));
                }
            } else {
                let modified = format_filetime(entry.modified_ft);
                if !modified.is_empty() {
                    fields.push(("Date modified", modified));
                }
                let created = format_filetime(entry.created_ft);
                if !created.is_empty() {
                    fields.push(("Date created", created));
                }
            }
            fields.push(("Attributes", format_attributes(entry.flags)));
        } else {
            let count = selected_entries.len();
            heading = format!("{count} items selected");
            let icon_rect = Rect::new(
                preview_rect.x + (preview_rect.width - 48.0) * 0.5,
                preview_rect.y + (preview_rect.height - 48.0) * 0.5,
                48.0,
                48.0,
            );
            rt.draw_text(
                "\u{E8B3}",
                &graphics.icon_glyph_large,
                icon_rect,
                theme.accent,
            );

            let mut total_bytes: u64 = 0;
            let mut dirs = 0usize;
            let mut files = 0usize;
            for entry_idx in selected_entries {
                let entry = snap.entry(entry_idx);
                if entry.flags.contains(EntryFlags::DIR) {
                    dirs += 1;
                } else {
                    files += 1;
                    total_bytes = total_bytes.saturating_add(entry.size);
                }
            }
            fields.push(("Selection", format!("{dirs} folders, {files} files")));
            fields.push(("Total size", format_byte_size(total_bytes)));
        }

        y += PREVIEW_BOX_H_DIP + 14.0;
        let title_rect = Rect::new(x, y, inner_w, 26.0);
        rt.draw_text(&heading, &graphics.text_body_bold, title_rect, theme.text_primary);
        y += 32.0;

        rt.draw_line(x, y, x + inner_w, y, theme.border_hairline, 1.0);
        y += 10.0;

        for (label, value) in &fields {
            let lbl_rect = Rect::new(x, y, inner_w, 16.0);
            let val_rect = Rect::new(x, y + 17.0, inner_w, 20.0);
            rt.draw_text(label, &graphics.text_small, lbl_rect, theme.text_secondary);
            rt.draw_text(value, &graphics.text_body, val_rect, theme.text_primary);
            y += FIELD_ROW_H_DIP;
        }

        self.content_height = (y + self.scroll_offset - self.rect.y) + DETAILS_PAD_DIP;
        rt.pop_clip();

        self.scrollbar.render(
            rt,
            theme,
            self.rect,
            self.content_height,
            self.rect.height,
            self.scroll_offset,
        );
    }
}
