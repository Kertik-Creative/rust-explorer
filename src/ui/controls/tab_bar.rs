use std::collections::HashSet;
use std::path::Component;

use windows::Win32::Foundation::POINT;

use crate::core::search::SearchHandle;
use crate::core::snapshot::{DirSnapshot, Location, SortColumn, SortOrder, ViewMode};
use crate::core::watcher::DirWatcher;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

pub const TAB_TEAR_OFF_THRESHOLD_DIP: f32 = 36.0;

const TAB_STRIP_LEFT_PAD_DIP: f32 = 8.0;
const TAB_TOP_PAD_DIP: f32 = 4.0;
const TAB_MAX_WIDTH_DIP: f32 = 220.0;
const TAB_GAP_DIP: f32 = 2.0;
const ADD_BUTTON_SIZE_DIP: f32 = 28.0;
const CLOSE_BUTTON_SIZE_DIP: f32 = 20.0;
const TAB_CORNER_RADIUS_DIP: f32 = 8.0;

/// Per-tab navigation history, directory snapshot, selection, search, and watcher state.
pub struct TabState {
    pub back: Vec<Location>,
    pub forward: Vec<Location>,
    pub location: Location,
    pub snapshot: DirSnapshot,
    pub view_indices: Vec<u32>,
    pub selection: HashSet<usize>,
    pub scroll_offset: f32,
    pub search_query: String,
    pub search_active: bool,
    pub search_handle: Option<SearchHandle>,
    pub watcher: Option<DirWatcher>,
    pub generation: u64,
    pub view_mode: ViewMode,
    pub sort_col: SortColumn,
    pub sort_order: SortOrder,
}

impl TabState {
    pub fn new(location: Location) -> Self {
        Self {
            back: Vec::new(),
            forward: Vec::new(),
            location,
            snapshot: DirSnapshot::new(),
            view_indices: Vec::new(),
            selection: HashSet::new(),
            scroll_offset: 0.0,
            search_query: String::new(),
            search_active: false,
            search_handle: None,
            watcher: None,
            generation: 1,
            view_mode: ViewMode::Details,
            sort_col: SortColumn::Name,
            sort_order: SortOrder::Ascending,
        }
    }

    /// Returns a concise display title for the tab strip.
    pub fn title(&self) -> String {
        location_title(&self.location)
    }

    pub fn can_go_back(&self) -> bool {
        !self.back.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.forward.is_empty()
    }

    pub fn can_go_up(&self) -> bool {
        Self::parent_location(&self.location).is_some()
    }

    /// Cancels any active background search or directory watcher for this tab.
    pub fn cancel_background_work(&mut self) {
        if let Some(handle) = self.search_handle.take() {
            handle.cancel();
        }
        self.watcher = None;
    }

    /// Increments and returns the monotonic async generation counter.
    pub fn next_generation(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }

    fn reset_view_for_navigation(&mut self) {
        self.cancel_background_work();
        self.selection.clear();
        self.scroll_offset = 0.0;
        self.search_query.clear();
        self.search_active = false;
        self.next_generation();
    }

    /// Navigates to `next`, pushing the current location onto `back` and truncating `forward`.
    pub fn navigate_to(&mut self, next: Location) {
        if next == self.location {
            return;
        }
        let prev = std::mem::replace(&mut self.location, next);
        self.back.push(prev);
        self.forward.clear();
        self.reset_view_for_navigation();
    }

    /// Navigates backward in history if possible.
    pub fn go_back(&mut self) -> Option<&Location> {
        let target = self.back.pop()?;
        let current = std::mem::replace(&mut self.location, target);
        self.forward.push(current);
        self.reset_view_for_navigation();
        Some(&self.location)
    }

    /// Navigates forward in history if possible.
    pub fn go_forward(&mut self) -> Option<&Location> {
        let target = self.forward.pop()?;
        let current = std::mem::replace(&mut self.location, target);
        self.back.push(current);
        self.reset_view_for_navigation();
        Some(&self.location)
    }

    /// Navigates to the parent location if one exists (`C:\Users` -> `C:\` -> `ThisPc`).
    pub fn go_up(&mut self) -> Option<&Location> {
        let parent = Self::parent_location(&self.location)?;
        self.navigate_to(parent);
        Some(&self.location)
    }

    /// Computes the logical parent of `loc`, mapping filesystem drive roots to `Location::ThisPc`.
    pub fn parent_location(loc: &Location) -> Option<Location> {
        match loc {
            Location::Path(p) => match p.parent() {
                Some(parent) if !parent.as_os_str().is_empty() => {
                    Some(Location::Path(parent.to_path_buf()))
                }
                _ => Some(Location::ThisPc),
            },
            Location::LanShare {
                addr,
                host_name,
                share_id,
                share_name,
                rel_path,
            } => match crate::core::lan_share::pop_rel_path(rel_path) {
                Some(parent_rel) => Some(Location::LanShare {
                    addr: addr.clone(),
                    host_name: host_name.clone(),
                    share_id: share_id.clone(),
                    share_name: share_name.clone(),
                    rel_path: parent_rel,
                }),
                None => Some(Location::Network),
            },
            Location::Home | Location::ThisPc | Location::RecycleBin | Location::Network => None,
        }
    }
}

pub fn location_title(loc: &Location) -> String {
    match loc {
        Location::Home => "Home".to_string(),
        Location::ThisPc => "This PC".to_string(),
        Location::RecycleBin => "Recycle Bin".to_string(),
        Location::Network => "Network".to_string(),
        Location::LanShare {
            host_name,
            share_name,
            rel_path,
            ..
        } => {
            let trimmed = rel_path.trim_matches(['/', '\\']);
            if trimmed.is_empty() {
                format!("{share_name} ({host_name})")
            } else {
                trimmed
                    .rsplit(['/', '\\'])
                    .next()
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .unwrap_or_else(|| format!("{share_name} ({host_name})"))
            }
        }
        Location::Path(p) => {
            if let Some(name) = p.file_name() {
                let s = name.to_string_lossy();
                if !s.is_empty() {
                    return s.into_owned();
                }
            }
            for comp in p.components() {
                if let Component::Prefix(prefix) = comp {
                    return prefix.as_os_str().to_string_lossy().into_owned();
                }
            }
            p.to_string_lossy().into_owned()
        }
    }
}

pub(crate) fn location_glyph(loc: &Location) -> &'static str {
    match loc {
        Location::Home => "\u{E80F}",
        Location::ThisPc => "\u{E7F4}",
        Location::RecycleBin => "\u{E74D}",
        Location::Network => "\u{E968}",
        Location::LanShare { .. } => "\u{E839}",
        Location::Path(_) => "\u{E8B7}",
    }
}

/// Result of updating an active tab-strip drag gesture.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TabDragAction {
    None,
    Reordered { from: usize, to: usize },
    TearOff(usize, POINT),
}

/// Hit-test target inside the tab strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabHit {
    Tab(usize),
    CloseButton(usize),
    AddButton,
    Empty,
}

#[derive(Debug, Clone, Copy)]
struct TabDragState {
    tab_idx: usize,
    start_y_dip: f32,
}

/// Manages open tabs, layout rectangles, drag reordering/tear-off, and Direct2D rendering.
pub struct TabBarState {
    pub tabs: Vec<TabState>,
    pub active_idx: usize,
    pub tab_rects: Vec<Rect>,
    pub close_rects: Vec<Rect>,
    pub add_button_rect: Rect,
    pub hovered: Option<TabHit>,
    pub pressed: Option<TabHit>,
    last_strip_rect: Rect,
    drag: Option<TabDragState>,
}

impl TabBarState {
    pub fn new(initial_location: Location) -> Self {
        Self {
            tabs: vec![TabState::new(initial_location)],
            active_idx: 0,
            tab_rects: Vec::new(),
            close_rects: Vec::new(),
            add_button_rect: Rect::ZERO,
            hovered: None,
            pressed: None,
            last_strip_rect: Rect::ZERO,
            drag: None,
        }
    }

    pub fn active_tab(&self) -> &TabState {
        &self.tabs[self.active_idx]
    }

    pub fn active_tab_mut(&mut self) -> &mut TabState {
        &mut self.tabs[self.active_idx]
    }

    /// Opens a new tab at `location`, activates it, and returns its index.
    pub fn add_tab(&mut self, location: Location) -> usize {
        self.tabs.push(TabState::new(location));
        let idx = self.tabs.len() - 1;
        self.active_idx = idx;
        idx
    }

    /// Closes the tab at `idx`. Returns `false` if only one tab remains (cannot close last tab).
    pub fn close_tab(&mut self, idx: usize) -> bool {
        if self.tabs.len() <= 1 || idx >= self.tabs.len() {
            return false;
        }
        let mut removed = self.tabs.remove(idx);
        removed.cancel_background_work();
        if self.active_idx >= self.tabs.len() {
            self.active_idx = self.tabs.len() - 1;
        } else if idx < self.active_idx {
            self.active_idx -= 1;
        }
        self.drag = None;
        true
    }

    pub fn switch_tab(&mut self, idx: usize) {
        if idx < self.tabs.len() {
            self.active_idx = idx;
        }
    }

    pub fn next_tab(&mut self) {
        if !self.tabs.is_empty() {
            self.active_idx = (self.active_idx + 1) % self.tabs.len();
        }
    }

    pub fn prev_tab(&mut self) {
        if !self.tabs.is_empty() {
            self.active_idx = (self.active_idx + self.tabs.len() - 1) % self.tabs.len();
        }
    }

    /// Recomputes DIP hit/render rectangles for all tabs, close buttons, and the `+` button.
    pub fn compute_layout(&mut self, strip_rect: Rect) {
        self.last_strip_rect = strip_rect;
        self.tab_rects.clear();
        self.close_rects.clear();

        let count = self.tabs.len();
        if count == 0 || strip_rect.width <= 0.0 || strip_rect.height <= 0.0 {
            self.add_button_rect = Rect::ZERO;
            return;
        }

        let left_pad = TAB_STRIP_LEFT_PAD_DIP.min(strip_rect.width * 0.1);
        let right_reserve = ADD_BUTTON_SIZE_DIP + 12.0;
        let avail_w = (strip_rect.width - left_pad - right_reserve).max(0.0);
        let total_gaps = TAB_GAP_DIP * count.saturating_sub(1) as f32;
        let raw_tab_w = ((avail_w - total_gaps) / count as f32).max(0.0);
        let tab_w = raw_tab_w.min(TAB_MAX_WIDTH_DIP);

        let active_y = strip_rect.y + TAB_TOP_PAD_DIP;
        let active_h = (strip_rect.height - TAB_TOP_PAD_DIP).max(0.0);
        let inactive_y = strip_rect.y + TAB_TOP_PAD_DIP + 1.0;
        let inactive_h = (strip_rect.height - TAB_TOP_PAD_DIP - 4.0).max(0.0);

        let mut x = strip_rect.x + left_pad;
        for idx in 0..count {
            let is_active = idx == self.active_idx;
            let (ty, th) = if is_active {
                (active_y, active_h)
            } else {
                (inactive_y, inactive_h)
            };
            let rect = Rect::new(x, ty, tab_w, th);
            self.tab_rects.push(rect);

            let close_rect = if tab_w >= 88.0 || is_active {
                let cx = (rect.right() - CLOSE_BUTTON_SIZE_DIP - 6.0).max(rect.x + 4.0);
                let cy = rect.y + (rect.height - CLOSE_BUTTON_SIZE_DIP) * 0.5;
                Rect::new(cx, cy, CLOSE_BUTTON_SIZE_DIP, CLOSE_BUTTON_SIZE_DIP)
            } else {
                Rect::ZERO
            };
            self.close_rects.push(close_rect);

            x += tab_w + TAB_GAP_DIP;
        }

        let add_x = (x + 4.0).min((strip_rect.right() - ADD_BUTTON_SIZE_DIP - 4.0).max(strip_rect.x));
        let add_y = strip_rect.y + (strip_rect.height - ADD_BUTTON_SIZE_DIP) * 0.5;
        self.add_button_rect = Rect::new(add_x, add_y, ADD_BUTTON_SIZE_DIP, ADD_BUTTON_SIZE_DIP);
    }

    /// Returns interactive tab-strip rectangles that should return `HTCLIENT` in `WM_NCHITTEST`.
    pub fn interactive_rects(&self) -> Vec<Rect> {
        let mut rects = Vec::with_capacity(self.tab_rects.len() + 1);
        rects.extend(self.tab_rects.iter().copied());
        if self.add_button_rect.width > 0.0 && self.add_button_rect.height > 0.0 {
            rects.push(self.add_button_rect);
        }
        rects
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> TabHit {
        for (idx, close_rc) in self.close_rects.iter().enumerate() {
            if close_rc.contains(x_dip, y_dip) {
                return TabHit::CloseButton(idx);
            }
        }
        for (idx, tab_rc) in self.tab_rects.iter().enumerate() {
            if tab_rc.contains(x_dip, y_dip) {
                return TabHit::Tab(idx);
            }
        }
        if self.add_button_rect.contains(x_dip, y_dip) {
            return TabHit::AddButton;
        }
        TabHit::Empty
    }

    pub fn begin_drag(&mut self, idx: usize, _x_dip: f32, y_dip: f32) {
        if idx < self.tabs.len() {
            self.drag = Some(TabDragState {
                tab_idx: idx,
                start_y_dip: y_dip,
            });
        }
    }

    /// Updates an active tab drag. Vertical displacement past `36` DIP emits `TearOff`,
    /// while horizontal movement past an adjacent tab's midpoint reorders tabs.
    pub fn update_drag(&mut self, x_dip: f32, y_dip: f32, screen_pt: POINT) -> TabDragAction {
        let Some(drag) = self.drag else {
            return TabDragAction::None;
        };
        let idx = drag.tab_idx;
        if idx >= self.tabs.len() {
            self.drag = None;
            return TabDragAction::None;
        }

        if (y_dip - drag.start_y_dip).abs() > TAB_TEAR_OFF_THRESHOLD_DIP {
            self.drag = None;
            return TabDragAction::TearOff(idx, screen_pt);
        }

        let target = if idx > 0 {
            let prev_rc = self.tab_rects.get(idx - 1).copied().unwrap_or(Rect::ZERO);
            if x_dip < prev_rc.x + prev_rc.width * 0.5 {
                Some(idx - 1)
            } else {
                None
            }
        } else {
            None
        }
        .or_else(|| {
            if idx + 1 < self.tabs.len() {
                let next_rc = self.tab_rects.get(idx + 1).copied().unwrap_or(Rect::ZERO);
                if x_dip > next_rc.x + next_rc.width * 0.5 {
                    Some(idx + 1)
                } else {
                    None
                }
            } else {
                None
            }
        });

        if let Some(to) = target {
            self.tabs.swap(idx, to);
            if self.active_idx == idx {
                self.active_idx = to;
            } else if self.active_idx == to {
                self.active_idx = idx;
            }
            if let Some(d) = self.drag.as_mut() {
                d.tab_idx = to;
            }
            if self.last_strip_rect.width > 0.0 {
                self.compute_layout(self.last_strip_rect);
            }
            return TabDragAction::Reordered { from: idx, to };
        }

        TabDragAction::None
    }

    pub fn end_drag(&mut self) {
        self.drag = None;
    }

    /// Renders all tabs, subtle hover pills, separators, and the `+` button into the tab strip.
    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        strip_rect: Rect,
    ) {
        for (idx, tab) in self.tabs.iter().enumerate() {
            let Some(&rect) = self.tab_rects.get(idx) else {
                continue;
            };
            let is_active = idx == self.active_idx;
            let is_hovered = matches!(
                self.hovered,
                Some(TabHit::Tab(i)) | Some(TabHit::CloseButton(i)) if i == idx
            );

            if is_active {
                // Clip to strip_rect and extend bottom by radius so top corners are 8px rounded
                // and bottom edge seamlessly merges with the #F7F7F7 / #2C2C2C chrome below.
                rt.push_clip(strip_rect);
                let extended = Rect::new(
                    rect.x,
                    rect.y,
                    rect.width,
                    rect.height + TAB_CORNER_RADIUS_DIP,
                );
                rt.fill_rounded_rect(
                    extended,
                    TAB_CORNER_RADIUS_DIP,
                    TAB_CORNER_RADIUS_DIP,
                    theme.tab_active,
                );
                rt.pop_clip();
            } else {
                if is_hovered {
                    rt.fill_rounded_rect(rect, 6.0, 6.0, theme.tab_hover);
                }
                let next_is_active = idx + 1 == self.active_idx;
                if idx + 1 < self.tabs.len() && !next_is_active && !is_hovered {
                    let sep_x = rect.right() + TAB_GAP_DIP * 0.5;
                    rt.draw_line(
                        sep_x,
                        rect.y + 7.0,
                        sep_x,
                        rect.bottom() - 7.0,
                        theme.border_hairline,
                        1.0,
                    );
                }
            }

            let icon_rect = Rect::new(rect.x + 10.0, rect.y, 16.0, rect.height);
            let icon_color = if is_active {
                theme.accent
            } else {
                theme.text_secondary
            };
            rt.draw_text(
                location_glyph(&tab.location),
                &graphics.icon_glyph_small,
                icon_rect,
                icon_color,
            );

            let close_rc = self.close_rects.get(idx).copied().unwrap_or(Rect::ZERO);
            let text_left = icon_rect.right() + 6.0;
            let text_right = if close_rc.width > 0.0 {
                close_rc.x - 4.0
            } else {
                rect.right() - 8.0
            };
            if text_right > text_left {
                let title_rect = Rect::new(text_left, rect.y, text_right - text_left, rect.height);
                let title_color = if is_active {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                rt.draw_text(&tab.title(), &graphics.text_small, title_rect, title_color);
            }

            if close_rc.width > 0.0 {
                let close_hovered = self.hovered == Some(TabHit::CloseButton(idx));
                let close_pressed = self.pressed == Some(TabHit::CloseButton(idx));
                if close_pressed || close_hovered {
                    rt.fill_rounded_rect(close_rc, 4.0, 4.0, theme.control_hover);
                }
                let glyph_color = if is_active || close_hovered {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                rt.draw_text("\u{E8BB}", &graphics.icon_glyph_small, close_rc, glyph_color);
            }
        }

        if self.add_button_rect.width > 0.0 && self.add_button_rect.height > 0.0 {
            let add_hovered = self.hovered == Some(TabHit::AddButton);
            let add_pressed = self.pressed == Some(TabHit::AddButton);
            if add_hovered || add_pressed {
                rt.fill_rounded_rect(self.add_button_rect, 4.0, 4.0, theme.control_hover);
            }
            rt.draw_text(
                "\u{E710}",
                &graphics.icon_glyph_small,
                self.add_button_rect,
                theme.text_primary,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn test_tab_navigation_history_back_forward_up() {
        let c_root = Location::Path(PathBuf::from(r"C:\"));
        let c_users = Location::Path(PathBuf::from(r"C:\Users"));
        let c_kerti = Location::Path(PathBuf::from(r"C:\Users\kerti"));
        let c_windows = Location::Path(PathBuf::from(r"C:\Windows"));

        let mut tab = TabState::new(c_root.clone());
        assert_eq!(tab.location, c_root);
        assert!(!tab.can_go_back());
        assert!(!tab.can_go_forward());
        assert!(tab.can_go_up());

        tab.navigate_to(c_users.clone());
        tab.navigate_to(c_kerti.clone());
        assert_eq!(tab.location, c_kerti);
        assert_eq!(tab.back, vec![c_root.clone(), c_users.clone()]);
        assert!(tab.forward.is_empty());

        assert_eq!(tab.go_back(), Some(&c_users));
        assert_eq!(tab.location, c_users);
        assert_eq!(tab.forward, vec![c_kerti.clone()]);
        assert!(tab.can_go_forward());

        // Navigating elsewhere truncates forward stack.
        tab.navigate_to(c_windows.clone());
        assert_eq!(tab.location, c_windows);
        assert!(tab.forward.is_empty());
        assert!(!tab.can_go_forward());

        // Up from C:\Windows goes to C:\, then Up from C:\ goes to ThisPc.
        assert_eq!(tab.go_up(), Some(&c_root));
        assert_eq!(tab.location, c_root);
        assert_eq!(tab.go_up(), Some(&Location::ThisPc));
        assert_eq!(tab.location, Location::ThisPc);
        assert!(!tab.can_go_up());
        assert_eq!(tab.go_up(), None);
    }

    #[test]
    fn test_tab_tear_off_threshold() {
        let mut bar = TabBarState::new(Location::Home);
        bar.add_tab(Location::ThisPc);
        bar.switch_tab(0);
        bar.compute_layout(Rect::new(0.0, 0.0, 1000.0, 40.0));

        let tab0_center_x = bar.tab_rects[0].x + bar.tab_rects[0].width * 0.5;
        let tab0_center_y = bar.tab_rects[0].y + bar.tab_rects[0].height * 0.5;
        let tab1_past_mid_x = bar.tab_rects[1].x + bar.tab_rects[1].width * 0.75;

        bar.begin_drag(0, tab0_center_x, tab0_center_y);

        // Horizontal drag across tab 1 center reorders without tearing off.
        let action = bar.update_drag(
            tab1_past_mid_x,
            tab0_center_y + 10.0,
            POINT { x: 400, y: 30 },
        );
        assert_eq!(action, TabDragAction::Reordered { from: 0, to: 1 });
        assert_eq!(bar.active_idx, 1);
        assert_eq!(bar.tabs[0].location, Location::ThisPc);
        assert_eq!(bar.tabs[1].location, Location::Home);

        // Dragging vertically past 36 DIP emits TearOff(idx, screen_pt).
        let screen_pt = POINT { x: 420, y: 120 };
        let tear = bar.update_drag(tab1_past_mid_x, tab0_center_y + 37.0, screen_pt);
        assert_eq!(tear, TabDragAction::TearOff(1, screen_pt));
        bar.end_drag();
    }

    #[test]
    fn test_tab_strip_many_tabs_narrow_width_no_add_button_overlap() {
        let mut bar = TabBarState::new(Location::Home);
        for _ in 0..9 {
            bar.add_tab(Location::ThisPc);
        }
        // 10 tabs in a 400 DIP strip forces raw_tab_w < TAB_MIN_WIDTH_DIP.
        bar.compute_layout(Rect::new(0.0, 0.0, 400.0, 40.0));
        let last_tab = bar.tab_rects.last().expect("at least one tab");
        assert!(
            last_tab.right() <= bar.add_button_rect.x,
            "last tab right ({}) must not overlap add button left ({})",
            last_tab.right(),
            bar.add_button_rect.x
        );
    }
}
