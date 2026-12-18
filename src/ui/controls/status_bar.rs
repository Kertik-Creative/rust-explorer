use crate::core::snapshot::ViewMode;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const TOGGLE_BTN_W_DIP: f32 = 26.0;
const TOGGLE_BTN_H_DIP: f32 = 20.0;
const TOGGLE_GAP_DIP: f32 = 2.0;

/// Formats a byte count using Windows Explorer 1024-base units (`B`, `KB`, `MB`, `GB`, `TB`)
/// with 3 significant digits (`1.50 MB`, `12.4 GB`, `512 MB`).
pub fn format_byte_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut val = bytes as f64 / 1024.0;
    let mut unit_idx = 0usize;
    while val >= 1024.0 && unit_idx + 1 < UNITS.len() {
        val /= 1024.0;
        unit_idx += 1;
    }
    if val >= 1023.5 && unit_idx + 1 < UNITS.len() {
        val /= 1024.0;
        unit_idx += 1;
    }
    let unit = UNITS[unit_idx];
    if val < 10.0 {
        format!("{val:.2} {unit}")
    } else if val < 100.0 {
        format!("{val:.1} {unit}")
    } else {
        format!("{val:.0} {unit}")
    }
}

/// Interactive controls inside the bottom status bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusBarHit {
    DetailsView,
    LargeIconsView,
}

/// State, formatting, layout, hit-testing, and rendering for Tier 4 (`Status Bar`).
#[derive(Debug, Clone)]
pub struct StatusBarState {
    pub item_count: usize,
    pub selected_count: usize,
    pub selected_bytes: u64,
    pub active_view: ViewMode,
    pub details_btn_rect: Rect,
    pub large_icons_btn_rect: Rect,
    pub hovered: Option<StatusBarHit>,
    pub pressed: Option<StatusBarHit>,
}

impl Default for StatusBarState {
    fn default() -> Self {
        Self::new()
    }
}

impl StatusBarState {
    pub fn new() -> Self {
        Self {
            item_count: 0,
            selected_count: 0,
            selected_bytes: 0,
            active_view: ViewMode::Details,
            details_btn_rect: Rect::ZERO,
            large_icons_btn_rect: Rect::ZERO,
            hovered: None,
            pressed: None,
        }
    }

    pub fn update(
        &mut self,
        item_count: usize,
        selected_count: usize,
        selected_bytes: u64,
        active_view: ViewMode,
    ) {
        self.item_count = item_count;
        self.selected_count = selected_count;
        self.selected_bytes = selected_bytes;
        self.active_view = active_view;
    }

    pub fn format_item_count(count: usize) -> String {
        if count == 1 {
            "1 item".to_string()
        } else {
            format!("{count} items")
        }
    }

    pub fn format_selection(selected_count: usize, selected_bytes: u64) -> String {
        if selected_count == 0 {
            return String::new();
        }
        let noun = if selected_count == 1 { "item" } else { "items" };
        if selected_bytes == 0 {
            format!("{selected_count} {noun} selected")
        } else {
            format!(
                "{selected_count} {noun} selected  {}",
                format_byte_size(selected_bytes)
            )
        }
    }

    pub fn summary_text(&self) -> String {
        let count_str = Self::format_item_count(self.item_count);
        if self.selected_count == 0 {
            count_str
        } else {
            let sel_str = Self::format_selection(self.selected_count, self.selected_bytes);
            format!("{count_str}   |   {sel_str}")
        }
    }

    pub fn compute_layout(&mut self, bar_rect: Rect) {
        if bar_rect.width < 80.0 || bar_rect.height <= 0.0 {
            self.details_btn_rect = Rect::ZERO;
            self.large_icons_btn_rect = Rect::ZERO;
            return;
        }
        let btn_y = bar_rect.y + (bar_rect.height - TOGGLE_BTN_H_DIP) * 0.5;
        let large_x = bar_rect.right() - 10.0 - TOGGLE_BTN_W_DIP;
        let details_x = large_x - TOGGLE_GAP_DIP - TOGGLE_BTN_W_DIP;
        self.details_btn_rect = Rect::new(details_x, btn_y, TOGGLE_BTN_W_DIP, TOGGLE_BTN_H_DIP);
        self.large_icons_btn_rect = Rect::new(large_x, btn_y, TOGGLE_BTN_W_DIP, TOGGLE_BTN_H_DIP);
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> Option<StatusBarHit> {
        if self.details_btn_rect.contains(x_dip, y_dip) {
            Some(StatusBarHit::DetailsView)
        } else if self.large_icons_btn_rect.contains(x_dip, y_dip) {
            Some(StatusBarHit::LargeIconsView)
        } else {
            None
        }
    }

    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        bar_rect: Rect,
    ) {
        if bar_rect.width <= 0.0 || bar_rect.height <= 0.0 {
            return;
        }
        let text_right = if self.details_btn_rect.width > 0.0 {
            self.details_btn_rect.x - 10.0
        } else {
            bar_rect.right() - 10.0
        };
        let text_left = bar_rect.x + 12.0;
        if text_right > text_left {
            let text_rect = Rect::new(text_left, bar_rect.y, text_right - text_left, bar_rect.height);
            rt.draw_text(
                &self.summary_text(),
                &graphics.text_small,
                text_rect,
                theme.text_secondary,
            );
        }

        self.render_toggle(
            rt,
            graphics,
            theme,
            self.details_btn_rect,
            "\u{E8FD}",
            self.active_view == ViewMode::Details,
            StatusBarHit::DetailsView,
        );
        self.render_toggle(
            rt,
            graphics,
            theme,
            self.large_icons_btn_rect,
            "\u{E8A9}",
            matches!(
                self.active_view,
                ViewMode::ExtraLargeIcons | ViewMode::LargeIcons | ViewMode::MediumIcons
            ),
            StatusBarHit::LargeIconsView,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn render_toggle(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        rect: Rect,
        glyph: &str,
        is_active: bool,
        hit: StatusBarHit,
    ) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let hovered = self.hovered == Some(hit);
        let pressed = self.pressed == Some(hit);
        if is_active || hovered || pressed {
            rt.fill_rounded_rect(rect, 3.0, 3.0, theme.control_hover);
        }
        let color = if is_active {
            theme.accent
        } else {
            theme.text_secondary
        };
        rt.draw_text(glyph, &graphics.icon_glyph_small, rect, color);
        if is_active {
            let underline = Rect::new(rect.x + 6.0, rect.bottom() - 2.0, rect.width - 12.0, 2.0);
            rt.fill_rounded_rect(underline, 1.0, 1.0, theme.accent);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_status_bar_formatting() {
        assert_eq!(StatusBarState::format_item_count(42), "42 items");
        assert_eq!(StatusBarState::format_item_count(1), "1 item");
        assert_eq!(
            StatusBarState::format_selection(1, 1_572_864),
            "1 item selected  1.50 MB"
        );
        assert_eq!(
            StatusBarState::format_selection(
                3,
                (12.4_f64 * 1024.0 * 1024.0 * 1024.0).round() as u64
            ),
            "3 items selected  12.4 GB"
        );
        assert_eq!(format_byte_size(1024 * 1024 - 1), "1.00 MB");
    }
}
