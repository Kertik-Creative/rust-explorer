use std::collections::HashSet;
use std::path::PathBuf;

use crate::core::scanner::DriveInfo;
use crate::core::snapshot::Location;
use crate::shell::known_folders::KnownFolders;
use crate::ui::controls::status_bar::format_byte_size;
use crate::ui::controls::FluentScrollbar;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const SECTION_HEADER_H_DIP: f32 = 34.0;
const QA_CARD_W_DIP: f32 = 210.0;
const QA_CARD_H_DIP: f32 = 58.0;
const DRIVE_CARD_W_DIP: f32 = 248.0;
const DRIVE_CARD_H_DIP: f32 = 76.0;
const CARD_GAP_DIP: f32 = 12.0;
const VIEW_PAD_DIP: f32 = 20.0;
const SCROLLBAR_RESERVE_DIP: f32 = 14.0;

#[derive(Debug, Clone)]
pub struct QuickAccessCard {
    pub label: String,
    pub subtitle: String,
    pub glyph: &'static str,
    pub path: PathBuf,
    pub rect: Rect,
}

#[derive(Debug, Clone)]
pub struct DriveCard {
    pub label: String,
    pub subtitle: String,
    pub drive: DriveInfo,
    pub path: PathBuf,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeCardId {
    QuickAccess(usize),
    Drive(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HomeViewHit {
    Card(HomeCardId),
    Scrollbar,
}

/// Renders and manages interaction for `Location::Home` (Quick access + Drives) and
/// `Location::ThisPc` (Folders + Devices and drives with live capacity bars).
#[derive(Debug, Clone)]
pub struct HomeViewState {
    pub is_this_pc: bool,
    pub quick_cards: Vec<QuickAccessCard>,
    pub drive_cards: Vec<DriveCard>,
    pub rect: Rect,
    pub scroll_offset: f32,
    pub content_height: f32,
    pub hovered: Option<HomeCardId>,
    pub selected: Option<HomeCardId>,
    pub scrollbar: FluentScrollbar,
    quick_header_y: f32,
    drive_header_y: f32,
}

impl Default for HomeViewState {
    fn default() -> Self {
        Self::new()
    }
}

impl HomeViewState {
    pub fn new() -> Self {
        Self {
            is_this_pc: false,
            quick_cards: Vec::new(),
            drive_cards: Vec::new(),
            rect: Rect::ZERO,
            scroll_offset: 0.0,
            content_height: 0.0,
            hovered: None,
            selected: None,
            scrollbar: FluentScrollbar::new(),
            quick_header_y: 0.0,
            drive_header_y: 0.0,
        }
    }

    pub fn update_data(
        &mut self,
        is_this_pc: bool,
        known_folders: &KnownFolders,
        pinned_folders: &[PathBuf],
        drives: &[DriveInfo],
    ) {
        self.is_this_pc = is_this_pc;
        self.quick_cards.clear();
        self.drive_cards.clear();

        let mut seen = HashSet::new();
        let known_entries: [(&str, &'static str, &Option<PathBuf>); 6] = [
            ("Desktop", "\u{E8FC}", &known_folders.desktop),
            ("Downloads", "\u{E896}", &known_folders.downloads),
            ("Documents", "\u{E8A5}", &known_folders.documents),
            ("Pictures", "\u{EB9F}", &known_folders.pictures),
            ("Music", "\u{EC4F}", &known_folders.music),
            ("Videos", "\u{E714}", &known_folders.videos),
        ];
        for (label, glyph, opt_path) in known_entries {
            if let Some(p) = opt_path {
                seen.insert(p.to_string_lossy().to_ascii_lowercase());
                self.quick_cards.push(QuickAccessCard {
                    label: label.to_string(),
                    subtitle: p.to_string_lossy().into_owned(),
                    glyph,
                    path: p.clone(),
                    rect: Rect::ZERO,
                });
            }
        }
        if !is_this_pc {
            if let Some(ref od) = known_folders.onedrive {
                let key = od.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    self.quick_cards.push(QuickAccessCard {
                        label: "OneDrive".to_string(),
                        subtitle: od.to_string_lossy().into_owned(),
                        glyph: "\u{E753}",
                        path: od.clone(),
                        rect: Rect::ZERO,
                    });
                }
            }
            for p in pinned_folders {
                let key = p.to_string_lossy().to_ascii_lowercase();
                if seen.insert(key) {
                    let label = p
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| p.to_string_lossy().into_owned());
                    self.quick_cards.push(QuickAccessCard {
                        label,
                        subtitle: p.to_string_lossy().into_owned(),
                        glyph: "\u{E8B7}",
                        path: p.clone(),
                        rect: Rect::ZERO,
                    });
                }
            }
        }

        for d in drives {
            let letter = d.root.trim_end_matches('\\');
            let label = if d.label.is_empty() {
                format!("Local Disk ({letter})")
            } else {
                format!("{} ({letter})", d.label)
            };
            let subtitle = if d.total_bytes > 0 {
                format!(
                    "{} free of {}",
                    format_byte_size(d.free_bytes),
                    format_byte_size(d.total_bytes)
                )
            } else {
                "Removable / Unmounted".to_string()
            };
            self.drive_cards.push(DriveCard {
                label,
                subtitle,
                drive: d.clone(),
                path: PathBuf::from(&d.root),
                rect: Rect::ZERO,
            });
        }
    }

    pub fn total_items(&self) -> usize {
        self.quick_cards.len() + self.drive_cards.len()
    }

    pub fn card_path(&self, id: HomeCardId) -> Option<&PathBuf> {
        match id {
            HomeCardId::QuickAccess(i) => self.quick_cards.get(i).map(|c| &c.path),
            HomeCardId::Drive(i) => self.drive_cards.get(i).map(|c| &c.path),
        }
    }

    pub fn selected_path(&self) -> Option<PathBuf> {
        self.selected.and_then(|id| self.card_path(id).cloned())
    }

    pub fn compute_layout(&mut self, rect: Rect) {
        self.rect = rect;
        if rect.width <= 0.0 || rect.height <= 0.0 {
            self.content_height = 0.0;
            return;
        }
        let inner_w = (rect.width - VIEW_PAD_DIP * 2.0 - SCROLLBAR_RESERVE_DIP).max(QA_CARD_W_DIP);
        let mut y = VIEW_PAD_DIP;

        self.quick_header_y = y;
        if !self.quick_cards.is_empty() {
            y += SECTION_HEADER_H_DIP;
            let cols = ((inner_w + CARD_GAP_DIP) / (QA_CARD_W_DIP + CARD_GAP_DIP))
                .floor()
                .max(1.0) as usize;
            for (idx, card) in self.quick_cards.iter_mut().enumerate() {
                let row = idx / cols;
                let col = idx % cols;
                let cx = VIEW_PAD_DIP + col as f32 * (QA_CARD_W_DIP + CARD_GAP_DIP);
                let cy = y + row as f32 * (QA_CARD_H_DIP + CARD_GAP_DIP);
                card.rect = Rect::new(cx, cy, QA_CARD_W_DIP, QA_CARD_H_DIP);
            }
            let rows = self.quick_cards.len().div_ceil(cols);
            y += rows as f32 * (QA_CARD_H_DIP + CARD_GAP_DIP) + 12.0;
        }

        self.drive_header_y = y;
        if !self.drive_cards.is_empty() {
            y += SECTION_HEADER_H_DIP;
            let cols = ((inner_w + CARD_GAP_DIP) / (DRIVE_CARD_W_DIP + CARD_GAP_DIP))
                .floor()
                .max(1.0) as usize;
            for (idx, card) in self.drive_cards.iter_mut().enumerate() {
                let row = idx / cols;
                let col = idx % cols;
                let cx = VIEW_PAD_DIP + col as f32 * (DRIVE_CARD_W_DIP + CARD_GAP_DIP);
                let cy = y + row as f32 * (DRIVE_CARD_H_DIP + CARD_GAP_DIP);
                card.rect = Rect::new(cx, cy, DRIVE_CARD_W_DIP, DRIVE_CARD_H_DIP);
            }
            let rows = self.drive_cards.len().div_ceil(cols);
            y += rows as f32 * (DRIVE_CARD_H_DIP + CARD_GAP_DIP);
        }

        self.content_height = y + VIEW_PAD_DIP;
        let max_s = FluentScrollbar::max_scroll(self.content_height, rect.height);
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    fn to_screen_rect(&self, content_rect: Rect) -> Rect {
        Rect::new(
            self.rect.x + content_rect.x,
            self.rect.y + content_rect.y - self.scroll_offset,
            content_rect.width,
            content_rect.height,
        )
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> Option<HomeViewHit> {
        if !self.rect.contains(x_dip, y_dip) {
            return None;
        }
        if FluentScrollbar::max_scroll(self.content_height, self.rect.height) > 0.5
            && FluentScrollbar::hit_strip(self.rect).contains(x_dip, y_dip)
        {
            return Some(HomeViewHit::Scrollbar);
        }
        for (i, c) in self.quick_cards.iter().enumerate() {
            if self.to_screen_rect(c.rect).contains(x_dip, y_dip) {
                return Some(HomeViewHit::Card(HomeCardId::QuickAccess(i)));
            }
        }
        for (i, c) in self.drive_cards.iter().enumerate() {
            if self.to_screen_rect(c.rect).contains(x_dip, y_dip) {
                return Some(HomeViewHit::Card(HomeCardId::Drive(i)));
            }
        }
        None
    }

    pub fn on_mouse_wheel(&mut self, delta_y: f32) -> bool {
        let max_s = FluentScrollbar::max_scroll(self.content_height, self.rect.height);
        if max_s <= 0.0 {
            return false;
        }
        let prev = self.scroll_offset;
        self.scroll_offset = (self.scroll_offset - delta_y * 48.0).clamp(0.0, max_s);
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
        let next_hover = if self.scrollbar.dragging {
            None
        } else {
            match self.hit_test(x_dip, y_dip) {
                Some(HomeViewHit::Card(id)) => Some(id),
                _ => None,
            }
        };
        if self.hovered != next_hover {
            self.hovered = next_hover;
            changed = true;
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
        let next_sel = match self.hit_test(x_dip, y_dip) {
            Some(HomeViewHit::Card(id)) => Some(id),
            _ => None,
        };
        let changed = self.selected != next_sel;
        self.selected = next_sel;
        changed
    }

    pub fn on_mouse_up(&mut self) -> bool {
        self.scrollbar.on_mouse_up()
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let mut changed = false;
        if self.hovered.take().is_some() {
            changed = true;
        }
        if self.scrollbar.hovered {
            self.scrollbar.hovered = false;
            changed = true;
        }
        changed
    }

    pub fn card_location(&self, id: HomeCardId) -> Option<Location> {
        self.card_path(id).cloned().map(Location::Path)
    }

    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
    ) {
        if self.rect.width <= 0.0 || self.rect.height <= 0.0 {
            return;
        }
        rt.push_clip(self.rect);

        if !self.quick_cards.is_empty() {
            let hdr_title = if self.is_this_pc {
                "Folders"
            } else {
                "Quick access"
            };
            let hdr_rect = Rect::new(
                self.rect.x + VIEW_PAD_DIP,
                self.rect.y + self.quick_header_y - self.scroll_offset,
                (self.rect.width - VIEW_PAD_DIP * 2.0).max(0.0),
                SECTION_HEADER_H_DIP,
            );
            rt.draw_text(hdr_title, &graphics.text_body_bold, hdr_rect, theme.text_primary);

            for (i, card) in self.quick_cards.iter().enumerate() {
                let r = self.to_screen_rect(card.rect);
                if r.bottom() < self.rect.y || r.y > self.rect.bottom() {
                    continue;
                }
                let id = HomeCardId::QuickAccess(i);
                let is_sel = self.selected == Some(id);
                let is_hov = self.hovered == Some(id);
                let bg = if is_sel {
                    theme.row_selected
                } else if is_hov {
                    theme.row_hover
                } else {
                    theme.surface_secondary
                };
                rt.fill_rounded_rect(r, 6.0, 6.0, bg);
                rt.draw_rounded_rect(r, 6.0, 6.0, theme.border_hairline, 1.0);

                let icon_rect = Rect::new(r.x + 12.0, r.y + (r.height - 28.0) * 0.5, 28.0, 28.0);
                rt.draw_text(
                    card.glyph,
                    &graphics.icon_glyph_large,
                    icon_rect,
                    theme.accent,
                );
                let tx = icon_rect.right() + 10.0;
                let tw = (r.right() - tx - 10.0).max(0.0);
                rt.draw_text(
                    &card.label,
                    &graphics.text_body_bold,
                    Rect::new(tx, r.y + 10.0, tw, 20.0),
                    theme.text_primary,
                );
                rt.draw_text(
                    &card.subtitle,
                    &graphics.text_small,
                    Rect::new(tx, r.y + 30.0, tw, 18.0),
                    theme.text_secondary,
                );
            }
        }

        if !self.drive_cards.is_empty() {
            let hdr_title = if self.is_this_pc {
                "Devices and drives"
            } else {
                "Drives"
            };
            let hdr_rect = Rect::new(
                self.rect.x + VIEW_PAD_DIP,
                self.rect.y + self.drive_header_y - self.scroll_offset,
                (self.rect.width - VIEW_PAD_DIP * 2.0).max(0.0),
                SECTION_HEADER_H_DIP,
            );
            rt.draw_text(hdr_title, &graphics.text_body_bold, hdr_rect, theme.text_primary);

            for (i, card) in self.drive_cards.iter().enumerate() {
                let r = self.to_screen_rect(card.rect);
                if r.bottom() < self.rect.y || r.y > self.rect.bottom() {
                    continue;
                }
                let id = HomeCardId::Drive(i);
                let is_sel = self.selected == Some(id);
                let is_hov = self.hovered == Some(id);
                let bg = if is_sel {
                    theme.row_selected
                } else if is_hov {
                    theme.row_hover
                } else {
                    theme.surface_secondary
                };
                rt.fill_rounded_rect(r, 6.0, 6.0, bg);
                rt.draw_rounded_rect(r, 6.0, 6.0, theme.border_hairline, 1.0);

                let icon_rect = Rect::new(r.x + 12.0, r.y + 12.0, 32.0, 32.0);
                rt.draw_text(
                    "\u{EDA2}",
                    &graphics.icon_glyph_large,
                    icon_rect,
                    theme.text_secondary,
                );

                let tx = icon_rect.right() + 10.0;
                let tw = (r.right() - tx - 12.0).max(0.0);
                rt.draw_text(
                    &card.label,
                    &graphics.text_body_bold,
                    Rect::new(tx, r.y + 10.0, tw, 20.0),
                    theme.text_primary,
                );

                let bar_rect = Rect::new(tx, r.y + 34.0, tw, 8.0);
                rt.fill_rounded_rect(bar_rect, 4.0, 4.0, theme.drive_bar_track);
                if card.drive.total_bytes > 0 {
                    let used = card
                        .drive
                        .total_bytes
                        .saturating_sub(card.drive.free_bytes) as f32;
                    let frac = (used / card.drive.total_bytes as f32).clamp(0.0, 1.0);
                    let fill_color = if frac >= 0.90 {
                        theme.drive_bar_critical
                    } else {
                        theme.drive_bar_fill
                    };
                    let fill_w = (bar_rect.width * frac).max(if frac > 0.0 { 3.0 } else { 0.0 });
                    rt.fill_rounded_rect(
                        Rect::new(bar_rect.x, bar_rect.y, fill_w, bar_rect.height),
                        4.0,
                        4.0,
                        fill_color,
                    );
                }

                rt.draw_text(
                    &card.subtitle,
                    &graphics.text_small,
                    Rect::new(tx, r.y + 48.0, tw, 18.0),
                    theme.text_secondary,
                );
            }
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

    #[test]
    fn test_home_view_cards_layout_and_scroll() {
        let kf = KnownFolders {
            desktop: Some(PathBuf::from(r"C:\Users\Test\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Test\Downloads")),
            documents: Some(PathBuf::from(r"C:\Users\Test\Documents")),
            pictures: Some(PathBuf::from(r"C:\Users\Test\Pictures")),
            music: Some(PathBuf::from(r"C:\Users\Test\Music")),
            videos: Some(PathBuf::from(r"C:\Users\Test\Videos")),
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
        home.update_data(false, &kf, &[PathBuf::from(r"D:\Projects")], &drives);
        assert_eq!(home.quick_cards.len(), 7);
        assert_eq!(home.drive_cards.len(), 1);

        home.compute_layout(Rect::new(224.0, 136.0, 600.0, 220.0));
        assert!(home.content_height > 220.0);

        let first_card = home.quick_cards[0].rect;
        let hit_x = home.rect.x + first_card.x + 10.0;
        let hit_y = home.rect.y + first_card.y + 10.0;
        assert!(home.on_mouse_move(hit_x, hit_y));
        assert_eq!(home.hovered, Some(HomeCardId::QuickAccess(0)));
        assert!(home.on_mouse_down(hit_x, hit_y));
        assert_eq!(home.selected, Some(HomeCardId::QuickAccess(0)));
        assert!(home.on_mouse_wheel(-1.0));
        assert!(home.scroll_offset > 0.0);
    }
}
