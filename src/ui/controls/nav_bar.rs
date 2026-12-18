use std::path::{Component, PathBuf};

use crate::core::snapshot::Location;
use crate::ui::controls::tab_bar::{location_glyph, TabState};
use crate::ui::layout::{LayoutMetrics, Rect};
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const NAV_BUTTON_SIZE_DIP: f32 = 32.0;
const NAV_BUTTON_GAP_DIP: f32 = 2.0;
const BREADCRUMB_CHEVRON_W_DIP: f32 = 16.0;
const BREADCRUMB_OVERFLOW_W_DIP: f32 = 24.0;
const ADDRESS_ICON_PAD_DIP: f32 = 30.0;
const SEARCH_CLEAR_SIZE_DIP: f32 = 24.0;

/// Single segment inside the Explorer address breadcrumb bar.
#[derive(Debug, Clone, PartialEq)]
pub struct BreadcrumbSegment {
    pub label: String,
    pub target: Location,
    pub rect: Rect,
    pub chevron_rect: Rect,
}

/// Hit-test target inside the navigation/breadcrumb/search bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavHit {
    Back,
    Forward,
    Up,
    Refresh,
    BreadcrumbLabel(usize),
    BreadcrumbChevron(usize),
    BreadcrumbOverflow,
    AddressBarBackground,
    SearchBox,
    SearchClear,
}

/// State, geometry, hit testing, and rendering for Tier 2 (navigation buttons, breadcrumb pill,
/// progress indicator, and search box).
pub struct NavBarState {
    pub back_enabled: bool,
    pub forward_enabled: bool,
    pub up_enabled: bool,
    pub back_rect: Rect,
    pub forward_rect: Rect,
    pub up_rect: Rect,
    pub refresh_rect: Rect,
    pub address_bar_rect: Rect,
    pub search_box_rect: Rect,
    pub search_clear_rect: Rect,
    pub overflow_rect: Rect,
    pub has_overflow: bool,
    pub segments: Vec<BreadcrumbSegment>,
    pub overflow_segments: Vec<BreadcrumbSegment>,
    pub current_location: Location,
    pub search_query: String,
    pub progress: Option<f32>,
    pub address_editing: bool,
    pub search_editing: bool,
    pub hovered: Option<NavHit>,
    pub pressed: Option<NavHit>,
}

impl Default for NavBarState {
    fn default() -> Self {
        Self::new()
    }
}

impl NavBarState {
    pub fn new() -> Self {
        Self {
            back_enabled: false,
            forward_enabled: false,
            up_enabled: false,
            back_rect: Rect::ZERO,
            forward_rect: Rect::ZERO,
            up_rect: Rect::ZERO,
            refresh_rect: Rect::ZERO,
            address_bar_rect: Rect::ZERO,
            search_box_rect: Rect::ZERO,
            search_clear_rect: Rect::ZERO,
            overflow_rect: Rect::ZERO,
            has_overflow: false,
            segments: Vec::new(),
            overflow_segments: Vec::new(),
            current_location: Location::Home,
            search_query: String::new(),
            progress: None,
            address_editing: false,
            search_editing: false,
            hovered: None,
            pressed: None,
        }
    }

    pub fn sync_from_tab(&mut self, tab: &TabState) {
        self.back_enabled = tab.can_go_back();
        self.forward_enabled = tab.can_go_forward();
        self.up_enabled = tab.can_go_up();
        self.current_location = tab.location.clone();
        self.search_query = tab.search_query.clone();
    }

    /// Builds the full breadcrumb chain for `location` without layout rects assigned.
    pub fn build_segments(location: &Location) -> Vec<BreadcrumbSegment> {
        match location {
            Location::Home => vec![BreadcrumbSegment {
                label: "Home".to_string(),
                target: Location::Home,
                rect: Rect::ZERO,
                chevron_rect: Rect::ZERO,
            }],
            Location::ThisPc => vec![BreadcrumbSegment {
                label: "This PC".to_string(),
                target: Location::ThisPc,
                rect: Rect::ZERO,
                chevron_rect: Rect::ZERO,
            }],
            Location::RecycleBin => vec![BreadcrumbSegment {
                label: "Recycle Bin".to_string(),
                target: Location::RecycleBin,
                rect: Rect::ZERO,
                chevron_rect: Rect::ZERO,
            }],
            Location::Network => vec![BreadcrumbSegment {
                label: "Network".to_string(),
                target: Location::Network,
                rect: Rect::ZERO,
                chevron_rect: Rect::ZERO,
            }],
            Location::LanShare {
                addr,
                host_name,
                share_id,
                share_name,
                rel_path,
            } => {
                let mut segs = vec![
                    BreadcrumbSegment {
                        label: "Network".to_string(),
                        target: Location::Network,
                        rect: Rect::ZERO,
                        chevron_rect: Rect::ZERO,
                    },
                    BreadcrumbSegment {
                        label: format!("{share_name} ({host_name})"),
                        target: Location::LanShare {
                            addr: addr.clone(),
                            host_name: host_name.clone(),
                            share_id: share_id.clone(),
                            share_name: share_name.clone(),
                            rel_path: String::new(),
                        },
                        rect: Rect::ZERO,
                        chevron_rect: Rect::ZERO,
                    },
                ];
                let mut acc = String::new();
                for part in rel_path.split(['/', '\\']).filter(|s| !s.is_empty()) {
                    if !acc.is_empty() {
                        acc.push('/');
                    }
                    acc.push_str(part);
                    segs.push(BreadcrumbSegment {
                        label: part.to_string(),
                        target: Location::LanShare {
                            addr: addr.clone(),
                            host_name: host_name.clone(),
                            share_id: share_id.clone(),
                            share_name: share_name.clone(),
                            rel_path: acc.clone(),
                        },
                        rect: Rect::ZERO,
                        chevron_rect: Rect::ZERO,
                    });
                }
                segs
            }
            Location::Path(path) => {
                let mut segs = vec![BreadcrumbSegment {
                    label: "This PC".to_string(),
                    target: Location::ThisPc,
                    rect: Rect::ZERO,
                    chevron_rect: Rect::ZERO,
                }];

                let mut acc = PathBuf::new();
                let mut has_prefix = false;
                for comp in path.components() {
                    match comp {
                        Component::Prefix(prefix) => {
                            acc.push(prefix.as_os_str());
                            has_prefix = true;
                            segs.push(BreadcrumbSegment {
                                label: prefix.as_os_str().to_string_lossy().into_owned(),
                                target: Location::Path(acc.clone()),
                                rect: Rect::ZERO,
                                chevron_rect: Rect::ZERO,
                            });
                        }
                        Component::RootDir => {
                            acc.push(Component::RootDir.as_os_str());
                            if has_prefix {
                                if let Some(last) = segs.last_mut() {
                                    last.target = Location::Path(acc.clone());
                                }
                            } else {
                                segs.push(BreadcrumbSegment {
                                    label: "\\".to_string(),
                                    target: Location::Path(acc.clone()),
                                    rect: Rect::ZERO,
                                    chevron_rect: Rect::ZERO,
                                });
                            }
                        }
                        Component::Normal(part) => {
                            acc.push(part);
                            segs.push(BreadcrumbSegment {
                                label: part.to_string_lossy().into_owned(),
                                target: Location::Path(acc.clone()),
                                rect: Rect::ZERO,
                                chevron_rect: Rect::ZERO,
                            });
                        }
                        Component::CurDir | Component::ParentDir => {}
                    }
                }
                segs
            }
        }
    }

    /// Estimates the DIP width of a breadcrumb label pill.
    fn estimate_label_width(label: &str) -> f32 {
        (label.chars().count() as f32 * 7.2 + 14.0).clamp(28.0, 200.0)
    }

    /// Recomputes DIP rectangles for nav buttons, breadcrumbs (truncating leftmost segments when
    /// narrow), and search box controls.
    pub fn compute_layout(&mut self, layout: &LayoutMetrics, location: &Location) {
        self.current_location = location.clone();
        self.address_bar_rect = layout.address_bar;
        self.search_box_rect = layout.search_box;

        // 4 navigation buttons inside [0 .. layout.address_bar.x]
        let btn_area_w = layout.address_bar.x.max(0.0);
        let left_pad = 8.0_f32.min(btn_area_w * 0.1);
        let avail_btns_w = (btn_area_w - left_pad - 6.0).max(0.0);
        let natural_total = 4.0 * NAV_BUTTON_SIZE_DIP + 3.0 * NAV_BUTTON_GAP_DIP;
        let btn_scale = if natural_total > 0.0 && avail_btns_w < natural_total {
            avail_btns_w / natural_total
        } else {
            1.0
        };
        let btn_w = NAV_BUTTON_SIZE_DIP * btn_scale;
        let btn_h = NAV_BUTTON_SIZE_DIP * btn_scale.max(0.75);
        let gap = NAV_BUTTON_GAP_DIP * btn_scale;
        let btn_y = layout.nav_bar.y + (layout.nav_bar.height - btn_h) * 0.5;

        let mut bx = left_pad;
        self.back_rect = Rect::new(bx, btn_y, btn_w, btn_h);
        bx += btn_w + gap;
        self.forward_rect = Rect::new(bx, btn_y, btn_w, btn_h);
        bx += btn_w + gap;
        self.up_rect = Rect::new(bx, btn_y, btn_w, btn_h);
        bx += btn_w + gap;
        self.refresh_rect = Rect::new(bx, btn_y, btn_w, btn_h);

        // Search clear button on right inside search_box_rect
        if !self.search_query.is_empty() && layout.search_box.width > SEARCH_CLEAR_SIZE_DIP + 28.0 {
            self.search_clear_rect = Rect::new(
                layout.search_box.right() - SEARCH_CLEAR_SIZE_DIP - 4.0,
                layout.search_box.y + (layout.search_box.height - SEARCH_CLEAR_SIZE_DIP) * 0.5,
                SEARCH_CLEAR_SIZE_DIP,
                SEARCH_CLEAR_SIZE_DIP,
            );
        } else {
            self.search_clear_rect = Rect::ZERO;
        }

        // Breadcrumbs inside address_bar_rect
        self.segments.clear();
        self.overflow_segments.clear();
        self.overflow_rect = Rect::ZERO;
        self.has_overflow = false;

        let all_segs = Self::build_segments(location);
        if all_segs.is_empty() || layout.address_bar.width <= ADDRESS_ICON_PAD_DIP + 8.0 {
            return;
        }

        let inner_h = (layout.address_bar.height - 6.0).max(0.0);
        let inner_y = layout.address_bar.y + 3.0;
        let max_w = (layout.address_bar.width - ADDRESS_ICON_PAD_DIP - 8.0).max(0.0);

        let segment_total_width = |slice: &[BreadcrumbSegment]| -> f32 {
            slice
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    Self::estimate_label_width(&s.label)
                        + if i + 1 < slice.len() {
                            BREADCRUMB_CHEVRON_W_DIP
                        } else {
                            0.0
                        }
                })
                .sum()
        };

        let mut start_idx = 0usize;
        if segment_total_width(&all_segs) > max_w && all_segs.len() > 1 {
            self.has_overflow = true;
            let avail_after_overflow = (max_w - BREADCRUMB_OVERFLOW_W_DIP).max(0.0);
            start_idx = 1;
            while start_idx + 1 < all_segs.len()
                && segment_total_width(&all_segs[start_idx..]) > avail_after_overflow
            {
                start_idx += 1;
            }
        }

        self.overflow_segments = all_segs[..start_idx].to_vec();
        let mut cursor_x = layout.address_bar.x + ADDRESS_ICON_PAD_DIP;
        if self.has_overflow {
            self.overflow_rect =
                Rect::new(cursor_x, inner_y, BREADCRUMB_OVERFLOW_W_DIP, inner_h);
            cursor_x += BREADCRUMB_OVERFLOW_W_DIP;
        }

        let visible_slice = &all_segs[start_idx..];
        let remaining_right = layout.address_bar.right() - 8.0;
        for (idx, seg) in visible_slice.iter().enumerate() {
            let is_last = idx + 1 == visible_slice.len();
            let est_w = Self::estimate_label_width(&seg.label);
            let avail = (remaining_right - cursor_x).max(0.0);
            let label_w = if is_last {
                est_w.min(avail)
            } else {
                est_w.min((avail - BREADCRUMB_CHEVRON_W_DIP).max(0.0))
            };
            let rect = Rect::new(cursor_x, inner_y, label_w, inner_h);
            cursor_x += label_w;

            let chevron_rect = if !is_last && cursor_x + BREADCRUMB_CHEVRON_W_DIP <= remaining_right
            {
                let cr = Rect::new(cursor_x, inner_y, BREADCRUMB_CHEVRON_W_DIP, inner_h);
                cursor_x += BREADCRUMB_CHEVRON_W_DIP;
                cr
            } else {
                Rect::ZERO
            };

            self.segments.push(BreadcrumbSegment {
                label: seg.label.clone(),
                target: seg.target.clone(),
                rect,
                chevron_rect,
            });
        }
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> Option<NavHit> {
        if self.back_rect.contains(x_dip, y_dip) {
            return Some(NavHit::Back);
        }
        if self.forward_rect.contains(x_dip, y_dip) {
            return Some(NavHit::Forward);
        }
        if self.up_rect.contains(x_dip, y_dip) {
            return Some(NavHit::Up);
        }
        if self.refresh_rect.contains(x_dip, y_dip) {
            return Some(NavHit::Refresh);
        }
        if self.search_clear_rect.contains(x_dip, y_dip) {
            return Some(NavHit::SearchClear);
        }
        if self.search_box_rect.contains(x_dip, y_dip) {
            return Some(NavHit::SearchBox);
        }
        if self.has_overflow && self.overflow_rect.contains(x_dip, y_dip) {
            return Some(NavHit::BreadcrumbOverflow);
        }
        for (idx, seg) in self.segments.iter().enumerate() {
            if seg.rect.contains(x_dip, y_dip) {
                return Some(NavHit::BreadcrumbLabel(idx));
            }
            if seg.chevron_rect.contains(x_dip, y_dip) {
                return Some(NavHit::BreadcrumbChevron(idx));
            }
        }
        if self.address_bar_rect.contains(x_dip, y_dip) {
            return Some(NavHit::AddressBarBackground);
        }
        None
    }

    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        _layout: &LayoutMetrics,
    ) {
        self.render_nav_button(
            rt,
            graphics,
            theme,
            self.back_rect,
            "\u{E72B}",
            self.back_enabled,
            NavHit::Back,
        );
        self.render_nav_button(
            rt,
            graphics,
            theme,
            self.forward_rect,
            "\u{E72A}",
            self.forward_enabled,
            NavHit::Forward,
        );
        self.render_nav_button(
            rt,
            graphics,
            theme,
            self.up_rect,
            "\u{E74A}",
            self.up_enabled,
            NavHit::Up,
        );
        self.render_nav_button(
            rt,
            graphics,
            theme,
            self.refresh_rect,
            "\u{E72C}",
            true,
            NavHit::Refresh,
        );

        // Address bar pill
        let addr_hovered = matches!(self.hovered, Some(NavHit::AddressBarBackground));
        let addr_bg = if addr_hovered && !self.address_editing {
            theme.address_pill_hover
        } else {
            theme.address_pill
        };
        rt.fill_rounded_rect(self.address_bar_rect, 6.0, 6.0, addr_bg);
        let addr_border = if self.address_editing {
            theme.accent
        } else {
            theme.border_hairline
        };
        rt.draw_rounded_rect(self.address_bar_rect, 6.0, 6.0, addr_border, 1.0);

        if !self.address_editing {
            let icon_rect = Rect::new(
                self.address_bar_rect.x + 8.0,
                self.address_bar_rect.y,
                20.0,
                self.address_bar_rect.height,
            );
            rt.draw_text(
                location_glyph(&self.current_location),
                &graphics.icon_glyph_small,
                icon_rect,
                theme.accent,
            );

            if self.has_overflow {
                if self.hovered == Some(NavHit::BreadcrumbOverflow)
                    || self.pressed == Some(NavHit::BreadcrumbOverflow)
                {
                    rt.fill_rounded_rect(self.overflow_rect, 4.0, 4.0, theme.control_hover);
                }
                rt.draw_text(
                    "\u{E76B}",
                    &graphics.icon_glyph_small,
                    self.overflow_rect,
                    theme.text_secondary,
                );
            }

            for (idx, seg) in self.segments.iter().enumerate() {
                if self.hovered == Some(NavHit::BreadcrumbLabel(idx))
                    || self.pressed == Some(NavHit::BreadcrumbLabel(idx))
                {
                    rt.fill_rounded_rect(seg.rect, 4.0, 4.0, theme.control_hover);
                }
                let text_rect = seg.rect.inset(6.0, 0.0);
                let is_last = idx + 1 == self.segments.len();
                let color = if is_last {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                rt.draw_text(&seg.label, &graphics.text_small, text_rect, color);

                if seg.chevron_rect.width > 0.0 {
                    if self.hovered == Some(NavHit::BreadcrumbChevron(idx))
                        || self.pressed == Some(NavHit::BreadcrumbChevron(idx))
                    {
                        rt.fill_rounded_rect(seg.chevron_rect, 4.0, 4.0, theme.control_hover);
                    }
                    rt.draw_text(
                        "\u{E76C}",
                        &graphics.icon_glyph_small,
                        seg.chevron_rect,
                        theme.text_secondary,
                    );
                }
            }
        }

        // Progress bar along bottom edge of address pill when active
        if let Some(frac) = self.progress {
            let clamped = frac.clamp(0.0, 1.0);
            let bar_w = (self.address_bar_rect.width - 8.0).max(0.0) * clamped;
            if bar_w > 0.0 {
                let bar_rect = Rect::new(
                    self.address_bar_rect.x + 4.0,
                    self.address_bar_rect.bottom() - 2.5,
                    bar_w,
                    2.0,
                );
                rt.fill_rounded_rect(bar_rect, 1.0, 1.0, theme.accent);
            }
        }

        // Search box pill
        let search_hovered = matches!(
            self.hovered,
            Some(NavHit::SearchBox) | Some(NavHit::SearchClear)
        );
        let search_bg = if search_hovered && !self.search_editing {
            theme.address_pill_hover
        } else {
            theme.address_pill
        };
        rt.fill_rounded_rect(self.search_box_rect, 6.0, 6.0, search_bg);
        let search_border = if self.search_editing {
            theme.accent
        } else {
            theme.border_hairline
        };
        rt.draw_rounded_rect(self.search_box_rect, 6.0, 6.0, search_border, 1.0);

        let glass_rect = Rect::new(
            self.search_box_rect.x + 8.0,
            self.search_box_rect.y,
            18.0,
            self.search_box_rect.height,
        );
        rt.draw_text(
            "\u{E721}",
            &graphics.icon_glyph_small,
            glass_rect,
            theme.text_secondary,
        );

        if !self.search_editing {
            let text_right = if self.search_clear_rect.width > 0.0 {
                self.search_clear_rect.x - 4.0
            } else {
                self.search_box_rect.right() - 8.0
            };
            let text_left = glass_rect.right() + 4.0;
            if text_right > text_left {
                let text_rect = Rect::new(
                    text_left,
                    self.search_box_rect.y,
                    text_right - text_left,
                    self.search_box_rect.height,
                );
                if self.search_query.is_empty() {
                    rt.draw_text(
                        "Search",
                        &graphics.text_small,
                        text_rect,
                        theme.text_secondary,
                    );
                } else {
                    rt.draw_text(
                        &self.search_query,
                        &graphics.text_small,
                        text_rect,
                        theme.text_primary,
                    );
                }
            }
        }

        if self.search_clear_rect.width > 0.0 {
            if self.hovered == Some(NavHit::SearchClear)
                || self.pressed == Some(NavHit::SearchClear)
            {
                rt.fill_rounded_rect(self.search_clear_rect, 4.0, 4.0, theme.control_hover);
            }
            rt.draw_text(
                "\u{E711}",
                &graphics.icon_glyph_small,
                self.search_clear_rect,
                theme.text_secondary,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_nav_button(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        rect: Rect,
        glyph: &str,
        enabled: bool,
        hit: NavHit,
    ) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        if enabled && (self.hovered == Some(hit) || self.pressed == Some(hit)) {
            rt.fill_rounded_rect(rect, 4.0, 4.0, theme.control_hover);
        }
        let color = if enabled {
            theme.text_primary
        } else {
            theme.text_disabled
        };
        rt.draw_text(glyph, &graphics.icon_glyph, rect, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_breadcrumb_segments_truncation_and_targets() {
        let loc = Location::Path(PathBuf::from(r"C:\Program Files\Rust\Explorer"));
        let wide_layout = LayoutMetrics::compute(1280.0, 800.0, 220.0, 280.0, false);

        let mut nav = NavBarState::new();
        nav.compute_layout(&wide_layout, &loc);

        assert!(!nav.has_overflow);
        assert!(nav.overflow_segments.is_empty());
        let labels: Vec<&str> = nav.segments.iter().map(|s| s.label.as_str()).collect();
        let targets: Vec<&Location> = nav.segments.iter().map(|s| &s.target).collect();
        assert_eq!(
            labels,
            vec!["This PC", "C:", "Program Files", "Rust", "Explorer"]
        );
        assert_eq!(
            targets,
            vec![
                &Location::ThisPc,
                &Location::Path(PathBuf::from(r"C:\")),
                &Location::Path(PathBuf::from(r"C:\Program Files")),
                &Location::Path(PathBuf::from(r"C:\Program Files\Rust")),
                &Location::Path(PathBuf::from(r"C:\Program Files\Rust\Explorer")),
            ]
        );

        // Narrow window truncates leftmost segments into overflow while preserving rightmost tail.
        let narrow_layout = LayoutMetrics::compute(420.0, 400.0, 120.0, 200.0, false);
        nav.compute_layout(&narrow_layout, &loc);
        assert!(nav.has_overflow);
        assert!(!nav.overflow_segments.is_empty());
        assert!(!nav.segments.is_empty());
        assert_eq!(
            nav.segments.last().map(|s| s.label.as_str()),
            Some("Explorer")
        );
        assert_eq!(
            nav.segments.last().map(|s| &s.target),
            Some(&Location::Path(PathBuf::from(
                r"C:\Program Files\Rust\Explorer"
            )))
        );

        // RecycleBin produces a single virtual breadcrumb segment.
        nav.compute_layout(&wide_layout, &Location::RecycleBin);
        assert!(!nav.has_overflow);
        assert_eq!(nav.segments.len(), 1);
        assert_eq!(nav.segments[0].label, "Recycle Bin");
        assert_eq!(nav.segments[0].target, Location::RecycleBin);
    }
}
