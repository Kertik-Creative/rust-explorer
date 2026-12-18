use std::collections::HashSet;
use std::path::Path;

use crate::core::snapshot::{DirSnapshot, EntryFlags, Location};
use crate::shell::icons::{IconAndThumbCache, IconSizeBucket};
use crate::ui::controls::home_view::{HomeCardId, HomeViewState};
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

fn drive_type_label(drive_type: u32) -> &'static str {
    match drive_type {
        2 => "Removable Disk",
        3 => "Local Disk",
        4 => "Network Drive",
        5 => "CD/DVD Drive",
        6 => "RAM Disk",
        _ => "Drive",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DetailsPreview {
    Glyph {
        glyph: &'static str,
        accent: bool,
    },
    EntryIcon {
        entry_idx: usize,
        is_dir: bool,
        icon_index: i32,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetailsContent {
    pub heading: String,
    pub preview: DetailsPreview,
    pub fields: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CachedDetailsKey {
    location: Location,
    generation: u64,
    selection_version: u64,
    home_selected: Option<HomeCardId>,
    item_count: usize,
}

/// Right-hand Details pane displaying a large thumbnail/icon preview and metadata for the
/// current location or selected item(s).
#[derive(Debug, Clone, Default)]
pub struct DetailsPaneState {
    pub rect: Rect,
    pub scroll_offset: f32,
    pub content_height: f32,
    pub scrollbar: FluentScrollbar,
    cached: Option<(CachedDetailsKey, DetailsContent)>,
    #[cfg(test)]
    cache_build_count: usize,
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

    pub fn on_mouse_leave(&mut self) -> bool {
        if self.scrollbar.hovered {
            self.scrollbar.hovered = false;
            return true;
        }
        false
    }

    pub fn compute_content_height(field_count: usize) -> f32 {
        DETAILS_PAD_DIP
            + PREVIEW_BOX_H_DIP
            + 14.0
            + 32.0
            + 10.0
            + field_count as f32 * FIELD_ROW_H_DIP
            + DETAILS_PAD_DIP
    }

    pub fn sync_content_height(&mut self, field_count: usize) {
        self.content_height = Self::compute_content_height(field_count);
        let max_s = FluentScrollbar::max_scroll(self.content_height, self.rect.height);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    pub fn build_content(
        location: &Location,
        snap: &DirSnapshot,
        view_indices: &[u32],
        selection: &HashSet<usize>,
        home_view: Option<&HomeViewState>,
    ) -> DetailsContent {
        if matches!(location, Location::Home | Location::ThisPc) {
            if let Some(hv) = home_view {
                match hv.selected {
                    Some(HomeCardId::QuickAccess(idx)) => {
                        if let Some(card) = hv.quick_cards.get(idx) {
                            return DetailsContent {
                                heading: card.label.clone(),
                                preview: DetailsPreview::Glyph {
                                    glyph: card.glyph,
                                    accent: true,
                                },
                                fields: vec![
                                    ("Type".to_string(), "Folder".to_string()),
                                    (
                                        "Location".to_string(),
                                        card.path.to_string_lossy().into_owned(),
                                    ),
                                ],
                            };
                        }
                    }
                    Some(HomeCardId::Drive(idx)) => {
                        if let Some(card) = hv.drive_cards.get(idx) {
                            let mut fields = vec![
                                (
                                    "Type".to_string(),
                                    drive_type_label(card.drive.drive_type).to_string(),
                                ),
                                ("Location".to_string(), card.drive.root.clone()),
                            ];
                            if card.drive.total_bytes > 0 {
                                let used = card
                                    .drive
                                    .total_bytes
                                    .saturating_sub(card.drive.free_bytes);
                                fields.push((
                                    "Capacity".to_string(),
                                    format_byte_size(card.drive.total_bytes),
                                ));
                                fields.push(("Used space".to_string(), format_byte_size(used)));
                                fields.push((
                                    "Free space".to_string(),
                                    format_byte_size(card.drive.free_bytes),
                                ));
                            } else {
                                fields.push((
                                    "Status".to_string(),
                                    "Removable / Unmounted".to_string(),
                                ));
                            }
                            return DetailsContent {
                                heading: card.label.clone(),
                                preview: DetailsPreview::Glyph {
                                    glyph: "\u{EDA2}",
                                    accent: false,
                                },
                                fields,
                            };
                        }
                    }
                    None => {}
                }
                let heading = location_title(location);
                return DetailsContent {
                    heading: heading.clone(),
                    preview: DetailsPreview::Glyph {
                        glyph: location_glyph(location),
                        accent: true,
                    },
                    fields: vec![
                        ("Location".to_string(), heading),
                        ("Items".to_string(), format!("{}", hv.total_items())),
                    ],
                };
            }
        }

        let is_recycle = matches!(location, Location::RecycleBin);
        let mut selected_count = 0usize;
        let mut first_entry_idx = 0usize;
        let mut total_bytes: u64 = 0;
        let mut dirs = 0usize;
        let mut files = 0usize;
        for &vi in selection {
            let Some(&ei) = view_indices.get(vi) else {
                continue;
            };
            let entry_idx = ei as usize;
            if selected_count == 0 {
                first_entry_idx = entry_idx;
            }
            selected_count += 1;
            let entry = snap.entry(entry_idx);
            if entry.flags.contains(EntryFlags::DIR) {
                dirs += 1;
            } else {
                files += 1;
                total_bytes = total_bytes.saturating_add(entry.size);
            }
        }

        if selected_count == 0 {
            let heading = location_title(location);
            let mut fields = Vec::new();
            match location {
                Location::Path(p) => {
                    fields.push(("Location".to_string(), p.to_string_lossy().into_owned()));
                }
                Location::LanShare {
                    addr,
                    host_name,
                    share_id,
                    rel_path,
                    ..
                } => {
                    fields.push(("Host".to_string(), format!("{host_name} ({addr})")));
                    fields.push((
                        "Address".to_string(),
                        if rel_path.is_empty() {
                            format!("lan://{addr}/{share_id}")
                        } else {
                            format!("lan://{addr}/{share_id}/{rel_path}")
                        },
                    ));
                }
                _ => {
                    fields.push(("Location".to_string(), heading.clone()));
                }
            }
            fields.push(("Items".to_string(), format!("{}", view_indices.len())));
            return DetailsContent {
                heading,
                preview: DetailsPreview::Glyph {
                    glyph: location_glyph(location),
                    accent: true,
                },
                fields,
            };
        }

        if selected_count == 1 {
            let entry_idx = first_entry_idx;
            let entry = snap.entry(entry_idx);
            let is_dir = entry.flags.contains(EntryFlags::DIR);
            let heading = snap.name_str(entry_idx).to_string();
            let mut fields = Vec::new();
            fields.push((
                "Type".to_string(),
                format_entry_type(snap.ext_str(entry_idx), is_dir),
            ));
            if !is_dir || entry.size > 0 {
                fields.push(("Size".to_string(), format_byte_size(entry.size)));
            }
            if is_recycle {
                let orig = snap.rel_path_str(entry_idx);
                if !orig.is_empty() {
                    fields.push(("Original location".to_string(), orig.to_string()));
                }
                let deleted = format_filetime(entry.modified_ft);
                if !deleted.is_empty() {
                    fields.push(("Date deleted".to_string(), deleted));
                }
            } else {
                let modified = format_filetime(entry.modified_ft);
                if !modified.is_empty() {
                    fields.push(("Date modified".to_string(), modified));
                }
                let created = format_filetime(entry.created_ft);
                if !created.is_empty() {
                    fields.push(("Date created".to_string(), created));
                }
            }
            fields.push(("Attributes".to_string(), format_attributes(entry.flags)));
            return DetailsContent {
                heading,
                preview: DetailsPreview::EntryIcon {
                    entry_idx,
                    is_dir,
                    icon_index: entry.icon_index,
                },
                fields,
            };
        }

        DetailsContent {
            heading: format!("{selected_count} items selected"),
            preview: DetailsPreview::Glyph {
                glyph: "\u{E8B3}",
                accent: true,
            },
            fields: vec![
                (
                    "Selection".to_string(),
                    format!("{dirs} folders, {files} files"),
                ),
                ("Total size".to_string(), format_byte_size(total_bytes)),
            ],
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn get_or_build_content(
        &mut self,
        location: &Location,
        snap: &DirSnapshot,
        view_indices: &[u32],
        selection: &HashSet<usize>,
        home_view: Option<&HomeViewState>,
        generation: u64,
        selection_version: u64,
    ) -> &DetailsContent {
        let home_selected = home_view.and_then(|hv| hv.selected);
        let item_count = if matches!(location, Location::Home | Location::ThisPc) {
            home_view.map_or(0, HomeViewState::total_items)
        } else {
            view_indices.len()
        };
        let cache_hit = self.cached.as_ref().is_some_and(|(k, _)| {
            k.location == *location
                && k.generation == generation
                && k.selection_version == selection_version
                && k.home_selected == home_selected
                && k.item_count == item_count
        });
        if !cache_hit {
            let key = CachedDetailsKey {
                location: location.clone(),
                generation,
                selection_version,
                home_selected,
                item_count,
            };
            let content = Self::build_content(location, snap, view_indices, selection, home_view);
            #[cfg(test)]
            {
                self.cache_build_count += 1;
            }
            self.cached = Some((key, content));
        }
        &self.cached.as_ref().expect("details cache populated").1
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
        home_view: Option<&HomeViewState>,
    ) {
        self.render_cached(
            rt,
            graphics,
            theme,
            location,
            snap,
            view_indices,
            selection,
            base_dir,
            icon_cache,
            dpi,
            home_view,
            0,
            0,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_cached(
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
        home_view: Option<&HomeViewState>,
        generation: u64,
        selection_version: u64,
    ) {
        if self.rect.width <= 0.0 || self.rect.height <= 0.0 {
            return;
        }

        let content = self
            .get_or_build_content(
                location,
                snap,
                view_indices,
                selection,
                home_view,
                generation,
                selection_version,
            )
            .clone();
        self.sync_content_height(content.fields.len());

        rt.push_clip(self.rect);

        let inner_w = (self.rect.width - DETAILS_PAD_DIP * 2.0 - 10.0).max(40.0);
        let x = self.rect.x + DETAILS_PAD_DIP;
        let mut y = self.rect.y + DETAILS_PAD_DIP - self.scroll_offset;

        // Preview card
        let preview_rect = Rect::new(x, y, inner_w, PREVIEW_BOX_H_DIP);
        rt.fill_rounded_rect(preview_rect, 8.0, 8.0, theme.surface_base);
        rt.draw_rounded_rect(preview_rect, 8.0, 8.0, theme.border_hairline, 1.0);

        match content.preview {
            DetailsPreview::Glyph { glyph, accent } => {
                let icon_rect = Rect::new(
                    preview_rect.x + (preview_rect.width - 48.0) * 0.5,
                    preview_rect.y + (preview_rect.height - 48.0) * 0.5,
                    48.0,
                    48.0,
                );
                let color = if accent {
                    theme.accent
                } else {
                    theme.text_secondary
                };
                rt.draw_text(glyph, &graphics.icon_glyph_large, icon_rect, color);
            }
            DetailsPreview::EntryIcon {
                entry_idx,
                is_dir,
                icon_index,
            } => {
                let bucket = IconSizeBucket::from_dip_and_dpi(96.0, dpi);
                let full_path = ViewportState::entry_full_path(base_dir, snap, entry_idx);
                let thumb = full_path
                    .as_deref()
                    .and_then(|p| icon_cache.get_cached_thumbnail(p, bucket))
                    .or_else(|| {
                        full_path
                            .as_deref()
                            .and_then(|p| icon_cache.get_cached_icon_for_path(p, bucket))
                    })
                    .or_else(|| {
                        (icon_index >= 0)
                            .then(|| icon_cache.get_cached_icon(icon_index, bucket))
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
            }
        }

        y += PREVIEW_BOX_H_DIP + 14.0;
        let title_rect = Rect::new(x, y, inner_w, 26.0);
        rt.draw_text(
            &content.heading,
            &graphics.text_body_bold,
            title_rect,
            theme.text_primary,
        );
        y += 32.0;

        rt.draw_line(x, y, x + inner_w, y, theme.border_hairline, 1.0);
        y += 10.0;

        for (label, value) in &content.fields {
            let lbl_rect = Rect::new(x, y, inner_w, 16.0);
            let val_rect = Rect::new(x, y + 17.0, inner_w, 20.0);
            rt.draw_text(label, &graphics.text_small, lbl_rect, theme.text_secondary);
            rt.draw_text(value, &graphics.text_body, val_rect, theme.text_primary);
            y += FIELD_ROW_H_DIP;
        }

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::scanner::DriveInfo;
    use crate::shell::known_folders::KnownFolders;
    use crate::ui::controls::home_view::{HomeCardId, HomeViewState};
    use std::path::PathBuf;

    #[test]
    fn test_details_pane_clamps_scroll_before_render_and_resets_hover_on_leave() {
        let mut dp = DetailsPaneState::new();
        dp.set_rect(Rect::new(900.0, 136.0, 280.0, 240.0));

        let mut snap = DirSnapshot::new();
        snap.push_entry(
            "report.txt",
            "",
            4096,
            133_500_000_000_000_000,
            133_400_000_000_000_000,
            0x20,
            -1,
            EntryFlags::ARCHIVE,
        );
        snap.push_entry("other.txt", "", 1024, 0, 0, 0x20, -1, EntryFlags::ARCHIVE);
        let view = vec![0, 1];

        // 5-field single item overflows 240px height -> scrollable
        let single_sel = HashSet::from([0]);
        let single_content = DetailsPaneState::build_content(
            &Location::Path(PathBuf::from(r"C:\Test")),
            &snap,
            &view,
            &single_sel,
            None,
        );
        dp.sync_content_height(single_content.fields.len());
        assert!(dp.content_height > 240.0);
        assert!(dp.on_mouse_wheel(-10.0));
        assert!(dp.scroll_offset > 0.0);

        // Hover scrollbar then leave -> hovered must reset
        let strip = FluentScrollbar::hit_strip(dp.rect);
        assert!(dp.on_mouse_move(strip.x + 2.0, strip.y + 10.0));
        assert!(dp.scrollbar.hovered);
        assert!(dp.on_mouse_leave());
        assert!(!dp.scrollbar.hovered);

        // Switch to shorter 2-field multi-selection -> scroll_offset must immediately clamp
        let multi_sel = HashSet::from([0, 1]);
        let multi_content = DetailsPaneState::build_content(
            &Location::Path(PathBuf::from(r"C:\Test")),
            &snap,
            &view,
            &multi_sel,
            None,
        );
        dp.sync_content_height(multi_content.fields.len());
        let max_s = FluentScrollbar::max_scroll(dp.content_height, dp.rect.height);
        assert!(
            dp.scroll_offset <= max_s,
            "expected scroll_offset {} <= max_scroll {}",
            dp.scroll_offset,
            max_s
        );
    }

    #[test]
    fn test_details_pane_home_and_this_pc_selection() {
        let kf = KnownFolders {
            desktop: Some(PathBuf::from(r"C:\Users\Test\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Test\Downloads")),
            documents: None,
            pictures: None,
            music: None,
            videos: None,
            onedrive: None,
        };
        let drives = vec![DriveInfo {
            root: r"C:\".to_string(),
            label: "OS".to_string(),
            drive_type: 3,
            total_bytes: 500_000_000_000,
            free_bytes: 120_000_000_000,
        }];
        let mut home = HomeViewState::new();
        home.update_data(false, &kf, &[], &drives);

        let empty_snap = DirSnapshot::new();
        let empty_sel = HashSet::new();

        let no_sel_content =
            DetailsPaneState::build_content(&Location::Home, &empty_snap, &[], &empty_sel, Some(&home));
        assert_eq!(no_sel_content.heading, "Home");
        assert!(no_sel_content
            .fields
            .iter()
            .any(|(k, v)| k == "Items" && v == &home.total_items().to_string()));

        home.selected = Some(HomeCardId::QuickAccess(0));
        let qa_content =
            DetailsPaneState::build_content(&Location::Home, &empty_snap, &[], &empty_sel, Some(&home));
        assert_eq!(qa_content.heading, "Desktop");
        assert!(qa_content
            .fields
            .iter()
            .any(|(k, v)| k == "Location" && v == r"C:\Users\Test\Desktop"));

        home.selected = Some(HomeCardId::Drive(0));
        let drive_content = DetailsPaneState::build_content(
            &Location::ThisPc,
            &empty_snap,
            &[],
            &empty_sel,
            Some(&home),
        );
        assert_eq!(drive_content.heading, "OS (C:)");
        assert!(drive_content
            .fields
            .iter()
            .any(|(k, v)| k == "Type" && v == "Local Disk"));
        assert!(drive_content.fields.iter().any(|(k, _)| k == "Capacity"));
        assert!(drive_content.fields.iter().any(|(k, _)| k == "Free space"));
    }

    #[test]
    fn test_details_pane_caches_content_for_large_selection() {
        let mut snap = DirSnapshot::with_capacity(200);
        let mut view = Vec::with_capacity(200);
        let mut sel = HashSet::with_capacity(200);
        for i in 0..200u32 {
            snap.push_entry(
                &format!("f_{i}.txt"),
                "",
                100,
                1,
                1,
                0x20,
                -1,
                EntryFlags::ARCHIVE,
            );
            view.push(i);
            sel.insert(i as usize);
        }
        let loc = Location::Path(PathBuf::from(r"C:\Test"));
        let mut dp = DetailsPaneState::new();
        let c1 = dp.get_or_build_content(&loc, &snap, &view, &sel, None, 1, 1).clone();
        assert_eq!(c1.heading, "200 items selected");
        assert_eq!(dp.cache_build_count, 1);

        // Repeated calls with same version must reuse cached content without rebuilding.
        let c2 = dp.get_or_build_content(&loc, &snap, &view, &sel, None, 1, 1).clone();
        assert_eq!(c1, c2);
        assert_eq!(dp.cache_build_count, 1);

        // Bumping selection_version invalidates the cache.
        sel.remove(&0);
        let c3 = dp.get_or_build_content(&loc, &snap, &view, &sel, None, 1, 2).clone();
        assert_eq!(c3.heading, "199 items selected");
        assert_eq!(dp.cache_build_count, 2);
    }
}
