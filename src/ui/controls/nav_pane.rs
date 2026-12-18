use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::core::lan_share::DiscoveredPeer;
use crate::core::scanner::DriveInfo;
use crate::core::snapshot::Location;
use crate::shell::known_folders::KnownFolders;
use crate::ui::controls::FluentScrollbar;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const NAV_ROW_H_DIP: f32 = 30.0;
const NAV_TOP_PAD_DIP: f32 = 6.0;
const NAV_INDENT_DIP: f32 = 14.0;
const NAV_SCROLLBAR_RESERVE_DIP: f32 = 14.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavNodeTarget {
    Location(Location),
    SectionHeader,
    Network,
}

#[derive(Debug, Clone)]
pub struct NavTreeNode {
    pub id: usize,
    pub label: String,
    pub glyph: &'static str,
    pub depth: usize,
    pub target: NavNodeTarget,
    pub expandable: bool,
    pub expanded: bool,
    pub children_loaded: bool,
    pub loading: bool,
    pub drive_info: Option<DriveInfo>,
    pub children: Vec<usize>,
}

/// Hit/click action emitted by [`NavPaneState`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavPaneAction {
    None,
    Navigate(Location),
    OpenNetwork,
    RequestSubdirs { node_id: usize, path: PathBuf },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NavPaneHit {
    Chevron(usize),
    Row(usize),
    Scrollbar,
}

/// Windows 11 Explorer navigation pane with Home, Quick access, OneDrive, This PC (drives with
/// live capacity bars), Recycle Bin, Network, lazy folder expansion, and Fluent scrollbar.
pub struct NavPaneState {
    pub nodes: Vec<NavTreeNode>,
    pub root_ids: Vec<usize>,
    pub visible_ids: Vec<usize>,
    pub rect: Rect,
    pub scroll_offset: f32,
    pub hovered_vis_idx: Option<usize>,
    pub hovered_chevron_vis_idx: Option<usize>,
    pub scrollbar: FluentScrollbar,
    quick_access_id: usize,
    onedrive_id: Option<usize>,
    this_pc_id: usize,
    network_id: usize,
}

impl Default for NavPaneState {
    fn default() -> Self {
        Self::new(&KnownFolders::default(), &[], &[])
    }
}

impl NavPaneState {
    pub fn new(
        known_folders: &KnownFolders,
        pinned_folders: &[PathBuf],
        drives: &[DriveInfo],
    ) -> Self {
        let mut state = Self {
            nodes: Vec::new(),
            root_ids: Vec::new(),
            visible_ids: Vec::new(),
            rect: Rect::ZERO,
            scroll_offset: 0.0,
            hovered_vis_idx: None,
            hovered_chevron_vis_idx: None,
            scrollbar: FluentScrollbar::new(),
            quick_access_id: 0,
            onedrive_id: None,
            this_pc_id: 0,
            network_id: 0,
        };
        state.rebuild(known_folders, pinned_folders, drives);
        state
    }

    fn push_node(&mut self, mut node: NavTreeNode) -> usize {
        let id = self.nodes.len();
        node.id = id;
        self.nodes.push(node);
        id
    }

    pub fn rebuild(
        &mut self,
        known_folders: &KnownFolders,
        pinned_folders: &[PathBuf],
        drives: &[DriveInfo],
    ) {
        self.nodes.clear();
        self.root_ids.clear();

        // 1. Home
        let home_id = self.push_node(NavTreeNode {
            id: 0,
            label: "Home".to_string(),
            glyph: "\u{E80F}",
            depth: 0,
            target: NavNodeTarget::Location(Location::Home),
            expandable: false,
            expanded: false,
            children_loaded: true,
            loading: false,
            drive_info: None,
            children: Vec::new(),
        });
        self.root_ids.push(home_id);

        // 2. Quick access (known folders + pinned folders)
        let qa_id = self.push_node(NavTreeNode {
            id: 0,
            label: "Quick access".to_string(),
            glyph: "\u{E728}",
            depth: 0,
            target: NavNodeTarget::SectionHeader,
            expandable: true,
            expanded: true,
            children_loaded: true,
            loading: false,
            drive_info: None,
            children: Vec::new(),
        });
        self.quick_access_id = qa_id;
        self.root_ids.push(qa_id);

        let mut seen_qa = HashSet::new();
        let known_entries: [(&str, &'static str, &Option<PathBuf>); 6] = [
            ("Desktop", "\u{E8FC}", &known_folders.desktop),
            ("Downloads", "\u{E896}", &known_folders.downloads),
            ("Documents", "\u{E8A5}", &known_folders.documents),
            ("Pictures", "\u{EB9F}", &known_folders.pictures),
            ("Music", "\u{EC4F}", &known_folders.music),
            ("Videos", "\u{E714}", &known_folders.videos),
        ];
        let mut qa_children = Vec::new();
        for (label, glyph, opt_path) in known_entries {
            if let Some(p) = opt_path {
                seen_qa.insert(p.to_string_lossy().to_ascii_lowercase());
                let cid = self.push_node(NavTreeNode {
                    id: 0,
                    label: label.to_string(),
                    glyph,
                    depth: 1,
                    target: NavNodeTarget::Location(Location::Path(p.clone())),
                    expandable: true,
                    expanded: false,
                    children_loaded: false,
                    loading: false,
                    drive_info: None,
                    children: Vec::new(),
                });
                qa_children.push(cid);
            }
        }
        for p in pinned_folders {
            let key = p.to_string_lossy().to_ascii_lowercase();
            if seen_qa.insert(key) {
                let label = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned());
                let cid = self.push_node(NavTreeNode {
                    id: 0,
                    label,
                    glyph: "\u{E8B7}",
                    depth: 1,
                    target: NavNodeTarget::Location(Location::Path(p.clone())),
                    expandable: true,
                    expanded: false,
                    children_loaded: false,
                    loading: false,
                    drive_info: None,
                    children: Vec::new(),
                });
                qa_children.push(cid);
            }
        }
        self.nodes[qa_id].children = qa_children;

        // 3. OneDrive
        self.onedrive_id = None;
        if let Some(ref od_path) = known_folders.onedrive {
            let od_id = self.push_node(NavTreeNode {
                id: 0,
                label: "OneDrive".to_string(),
                glyph: "\u{E753}",
                depth: 0,
                target: NavNodeTarget::Location(Location::Path(od_path.clone())),
                expandable: true,
                expanded: false,
                children_loaded: false,
                loading: false,
                drive_info: None,
                children: Vec::new(),
            });
            self.onedrive_id = Some(od_id);
            self.root_ids.push(od_id);
        }

        // 4. This PC + Drives
        let pc_id = self.push_node(NavTreeNode {
            id: 0,
            label: "This PC".to_string(),
            glyph: "\u{E7F4}",
            depth: 0,
            target: NavNodeTarget::Location(Location::ThisPc),
            expandable: true,
            expanded: true,
            children_loaded: true,
            loading: false,
            drive_info: None,
            children: Vec::new(),
        });
        self.this_pc_id = pc_id;
        self.root_ids.push(pc_id);

        // 5. Recycle Bin
        let rb_id = self.push_node(NavTreeNode {
            id: 0,
            label: "Recycle Bin".to_string(),
            glyph: "\u{E74D}",
            depth: 0,
            target: NavNodeTarget::Location(Location::RecycleBin),
            expandable: false,
            expanded: false,
            children_loaded: true,
            loading: false,
            drive_info: None,
            children: Vec::new(),
        });
        self.root_ids.push(rb_id);

        // 6. Network
        let net_id = self.push_node(NavTreeNode {
            id: 0,
            label: "Network".to_string(),
            glyph: "\u{E968}",
            depth: 0,
            target: NavNodeTarget::Location(Location::Network),
            expandable: false,
            expanded: true,
            children_loaded: true,
            loading: false,
            drive_info: None,
            children: Vec::new(),
        });
        self.network_id = net_id;
        self.root_ids.push(net_id);

        self.set_drives(drives);
    }

    pub fn set_drives(&mut self, drives: &[DriveInfo]) {
        let mut existing_by_root: HashMap<String, usize> = HashMap::new();
        for &cid in &self.nodes[self.this_pc_id].children {
            if let Some(ref info) = self.nodes[cid].drive_info {
                existing_by_root.insert(info.root.to_ascii_lowercase(), cid);
            }
        }

        let mut drive_ids = Vec::with_capacity(drives.len());
        for d in drives {
            let letter = d.root.trim_end_matches('\\');
            let label = if d.label.is_empty() {
                format!("Local Disk ({letter})")
            } else {
                format!("{} ({letter})", d.label)
            };
            let key = d.root.to_ascii_lowercase();
            if let Some(&existing_id) = existing_by_root.get(&key) {
                self.nodes[existing_id].label = label;
                self.nodes[existing_id].drive_info = Some(d.clone());
                drive_ids.push(existing_id);
            } else {
                let id = self.push_node(NavTreeNode {
                    id: 0,
                    label,
                    glyph: "\u{EDA2}",
                    depth: 1,
                    target: NavNodeTarget::Location(Location::Path(PathBuf::from(&d.root))),
                    expandable: true,
                    expanded: false,
                    children_loaded: false,
                    loading: false,
                    drive_info: Some(d.clone()),
                    children: Vec::new(),
                });
                drive_ids.push(id);
            }
        }
        self.nodes[self.this_pc_id].children = drive_ids;
        self.nodes[self.this_pc_id].children_loaded = true;
        self.hovered_vis_idx = None;
        self.hovered_chevron_vis_idx = None;
        self.rebuild_visible_list();
    }

    pub fn set_lan_peers(&mut self, peers: &[DiscoveredPeer]) {
        let mut peer_ids = Vec::with_capacity(peers.len());
        for peer in peers {
            let mut share_ids = Vec::with_capacity(peer.shares.len());
            for share in &peer.shares {
                let badge = if share.writable { "RW" } else { "RO" };
                let lock = if share.pin_required { " [PIN]" } else { "" };
                let label = format!("{} ({badge}{lock})", share.name);
                let sid = self.push_node(NavTreeNode {
                    id: 0,
                    label,
                    glyph: "\u{E839}",
                    depth: 2,
                    target: NavNodeTarget::Location(Location::LanShare {
                        addr: peer.addr.clone(),
                        host_name: peer.host_name.clone(),
                        share_id: share.share_id.clone(),
                        share_name: share.name.clone(),
                        rel_path: String::new(),
                    }),
                    expandable: false,
                    expanded: false,
                    children_loaded: true,
                    loading: false,
                    drive_info: None,
                    children: Vec::new(),
                });
                share_ids.push(sid);
            }
            let pid = self.push_node(NavTreeNode {
                id: 0,
                label: peer.host_name.clone(),
                glyph: "\u{E977}",
                depth: 1,
                target: NavNodeTarget::Location(Location::Network),
                expandable: !share_ids.is_empty(),
                expanded: !share_ids.is_empty(),
                children_loaded: true,
                loading: false,
                drive_info: None,
                children: share_ids,
            });
            peer_ids.push(pid);
        }
        self.nodes[self.network_id].children = peer_ids;
        self.nodes[self.network_id].expandable = !peers.is_empty();
        self.nodes[self.network_id].children_loaded = true;
        self.hovered_vis_idx = None;
        self.hovered_chevron_vis_idx = None;
        self.rebuild_visible_list();
    }

    pub fn apply_subdirs(
        &mut self,
        node_id: usize,
        expected_path: &Path,
        subdirs: Vec<(String, PathBuf, bool)>,
    ) {
        let Some(node) = self.nodes.get(node_id) else {
            return;
        };
        if node.target != NavNodeTarget::Location(Location::Path(expected_path.to_path_buf())) {
            return;
        }
        let child_depth = node.depth + 1;
        let mut child_ids = Vec::with_capacity(subdirs.len());
        for (name, full_path, has_children) in subdirs {
            let cid = self.push_node(NavTreeNode {
                id: 0,
                label: name,
                glyph: "\u{E8B7}",
                depth: child_depth,
                target: NavNodeTarget::Location(Location::Path(full_path)),
                expandable: has_children,
                expanded: false,
                children_loaded: !has_children,
                loading: false,
                drive_info: None,
                children: Vec::new(),
            });
            child_ids.push(cid);
        }
        let has_any = !child_ids.is_empty();
        if let Some(n) = self.nodes.get_mut(node_id) {
            n.children = child_ids;
            n.children_loaded = true;
            n.loading = false;
            n.expandable = has_any;
            n.expanded = has_any;
        }
        self.rebuild_visible_list();
    }

    fn rebuild_visible_list(&mut self) {
        self.visible_ids.clear();
        let roots = self.root_ids.clone();
        for id in roots {
            self.append_visible_recursive(id);
        }
        self.clamp_scroll();
    }

    fn append_visible_recursive(&mut self, id: usize) {
        self.visible_ids.push(id);
        if self.nodes[id].expanded {
            let children = self.nodes[id].children.clone();
            for cid in children {
                self.append_visible_recursive(cid);
            }
        }
    }

    pub fn set_rect(&mut self, rect: Rect) {
        self.rect = rect;
        self.clamp_scroll();
    }

    pub fn content_height(&self) -> f32 {
        if self.visible_ids.is_empty() {
            0.0
        } else {
            NAV_TOP_PAD_DIP * 2.0 + self.visible_ids.len() as f32 * NAV_ROW_H_DIP
        }
    }

    pub fn max_scroll(&self) -> f32 {
        FluentScrollbar::max_scroll(self.content_height(), self.rect.height)
    }

    pub fn clamp_scroll(&mut self) {
        let max_s = self.max_scroll();
        self.scroll_offset = self.scroll_offset.clamp(0.0, max_s);
    }

    pub fn row_rect(&self, vis_idx: usize) -> Rect {
        let y = self.rect.y + NAV_TOP_PAD_DIP + vis_idx as f32 * NAV_ROW_H_DIP - self.scroll_offset;
        Rect::new(
            self.rect.x + 4.0,
            y,
            (self.rect.width - 8.0 - NAV_SCROLLBAR_RESERVE_DIP).max(0.0),
            NAV_ROW_H_DIP,
        )
    }

    fn chevron_rect(&self, row: Rect, depth: usize) -> Rect {
        let x = row.x + 6.0 + depth as f32 * NAV_INDENT_DIP;
        Rect::new(x, row.y, 18.0, row.height)
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> Option<NavPaneHit> {
        if !self.rect.contains(x_dip, y_dip) {
            return None;
        }
        if self.max_scroll() > 0.5 && FluentScrollbar::hit_strip(self.rect).contains(x_dip, y_dip) {
            return Some(NavPaneHit::Scrollbar);
        }
        let rel_y = y_dip - self.rect.y - NAV_TOP_PAD_DIP + self.scroll_offset;
        if rel_y < 0.0 {
            return None;
        }
        let vis_idx = (rel_y / NAV_ROW_H_DIP).floor() as usize;
        let &node_id = self.visible_ids.get(vis_idx)?;
        let node = &self.nodes[node_id];
        let row = self.row_rect(vis_idx);
        if !row.contains(x_dip, y_dip) {
            return None;
        }
        if node.expandable {
            let chev = self.chevron_rect(row, node.depth);
            if chev.contains(x_dip, y_dip) {
                return Some(NavPaneHit::Chevron(vis_idx));
            }
        }
        Some(NavPaneHit::Row(vis_idx))
    }

    pub fn on_click(&mut self, x_dip: f32, y_dip: f32) -> NavPaneAction {
        match self.hit_test(x_dip, y_dip) {
            Some(NavPaneHit::Chevron(vis_idx)) => self.toggle_expand(vis_idx),
            Some(NavPaneHit::Row(vis_idx)) => {
                let node_id = self.visible_ids[vis_idx];
                match self.nodes[node_id].target.clone() {
                    NavNodeTarget::Location(loc) => NavPaneAction::Navigate(loc),
                    NavNodeTarget::Network => NavPaneAction::OpenNetwork,
                    NavNodeTarget::SectionHeader => self.toggle_expand(vis_idx),
                }
            }
            _ => NavPaneAction::None,
        }
    }

    pub fn toggle_expand(&mut self, vis_idx: usize) -> NavPaneAction {
        let Some(&node_id) = self.visible_ids.get(vis_idx) else {
            return NavPaneAction::None;
        };
        let node = &self.nodes[node_id];
        if !node.expandable {
            return NavPaneAction::None;
        }
        if node.expanded {
            self.nodes[node_id].expanded = false;
            self.rebuild_visible_list();
            return NavPaneAction::None;
        }
        if node.children_loaded {
            self.nodes[node_id].expanded = true;
            self.rebuild_visible_list();
            return NavPaneAction::None;
        }
        if let NavNodeTarget::Location(Location::Path(ref path)) = node.target {
            let path_clone = path.clone();
            if !node.loading {
                self.nodes[node_id].loading = true;
                return NavPaneAction::RequestSubdirs {
                    node_id,
                    path: path_clone,
                };
            }
        }
        NavPaneAction::None
    }

    pub fn on_mouse_wheel(&mut self, delta_y: f32) -> bool {
        let max_s = self.max_scroll();
        if max_s <= 0.0 {
            return false;
        }
        let prev = self.scroll_offset;
        self.scroll_offset = (self.scroll_offset - delta_y * 40.0).clamp(0.0, max_s);
        (self.scroll_offset - prev).abs() > 0.01
    }

    pub fn on_mouse_move(&mut self, x_dip: f32, y_dip: f32) -> bool {
        let content_h = self.content_height();
        let (sb_changed, next_scroll) = self.scrollbar.on_mouse_move(
            self.rect,
            x_dip,
            y_dip,
            content_h,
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
        let (next_row, next_chev) = if self.scrollbar.dragging {
            (None, None)
        } else {
            match self.hit_test(x_dip, y_dip) {
                Some(NavPaneHit::Chevron(i)) => (Some(i), Some(i)),
                Some(NavPaneHit::Row(i)) => (Some(i), None),
                _ => (None, None),
            }
        };
        if self.hovered_vis_idx != next_row || self.hovered_chevron_vis_idx != next_chev {
            self.hovered_vis_idx = next_row;
            self.hovered_chevron_vis_idx = next_chev;
            changed = true;
        }
        changed
    }

    pub fn on_mouse_down(&mut self, x_dip: f32, y_dip: f32) -> Option<NavPaneAction> {
        let content_h = self.content_height();
        if let Some(next_scroll) = self.scrollbar.on_mouse_down(
            self.rect,
            x_dip,
            y_dip,
            content_h,
            self.rect.height,
            self.scroll_offset,
        ) {
            self.scroll_offset = next_scroll;
            return None;
        }
        Some(self.on_click(x_dip, y_dip))
    }

    pub fn on_mouse_up(&mut self) -> bool {
        self.scrollbar.on_mouse_up()
    }

    pub fn on_mouse_leave(&mut self) -> bool {
        let mut changed = false;
        if self.hovered_vis_idx.take().is_some() {
            changed = true;
        }
        if self.hovered_chevron_vis_idx.take().is_some() {
            changed = true;
        }
        if self.scrollbar.hovered {
            self.scrollbar.hovered = false;
            changed = true;
        }
        changed
    }

    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        active_location: &Location,
    ) {
        if self.rect.width <= 0.0 || self.rect.height <= 0.0 {
            return;
        }
        rt.push_clip(self.rect);

        let first = ((self.scroll_offset - NAV_TOP_PAD_DIP).max(0.0) / NAV_ROW_H_DIP).floor() as usize;
        let last = ((self.scroll_offset + self.rect.height - NAV_TOP_PAD_DIP).max(0.0)
            / NAV_ROW_H_DIP)
            .ceil() as usize;
        let end = last.min(self.visible_ids.len());

        for vis_idx in first.min(end)..end {
            let node_id = self.visible_ids[vis_idx];
            let node = &self.nodes[node_id];
            let row = self.row_rect(vis_idx);
            let is_active = node.target == NavNodeTarget::Location(active_location.clone());
            let is_hovered = self.hovered_vis_idx == Some(vis_idx);

            if is_active {
                rt.fill_rounded_rect(row, 4.0, 4.0, theme.row_selected_inactive);
                let pill = Rect::new(row.x + 2.0, row.y + 6.0, 3.0, row.height - 12.0);
                rt.fill_rounded_rect(pill, 1.5, 1.5, theme.accent);
            } else if is_hovered {
                rt.fill_rounded_rect(row, 4.0, 4.0, theme.row_hover);
            }

            let chev = self.chevron_rect(row, node.depth);
            if node.expandable {
                let chev_glyph = if node.expanded { "\u{E70D}" } else { "\u{E76C}" };
                let chev_color = if self.hovered_chevron_vis_idx == Some(vis_idx) {
                    theme.text_primary
                } else {
                    theme.text_secondary
                };
                rt.draw_text(chev_glyph, &graphics.icon_glyph_small, chev, chev_color);
            }

            let icon_rect = Rect::new(chev.right() + 2.0, row.y, 18.0, row.height);
            let icon_color = if is_active {
                theme.accent
            } else if matches!(node.target, NavNodeTarget::Location(Location::Path(_)))
                && node.drive_info.is_none()
            {
                crate::ui::theme::argb_to_color_f(0xFFFF_B900)
            } else if matches!(node.target, NavNodeTarget::Location(Location::LanShare { .. })) {
                theme.accent
            } else {
                theme.text_secondary
            };
            rt.draw_text(node.glyph, &graphics.icon_glyph, icon_rect, icon_color);

            let text_left = icon_rect.right() + 6.0;
            let text_w = (row.right() - text_left - 6.0).max(0.0);

            if let Some(ref drive) = node.drive_info {
                let text_rect = Rect::new(text_left, row.y + 2.0, text_w, row.height - 9.0);
                rt.draw_text(&node.label, &graphics.text_small, text_rect, theme.text_primary);
                if drive.total_bytes > 0 {
                    let bar_rect = Rect::new(text_left, row.bottom() - 5.0, text_w.min(120.0), 3.0);
                    rt.fill_rounded_rect(bar_rect, 1.5, 1.5, theme.drive_bar_track);
                    let used = drive.total_bytes.saturating_sub(drive.free_bytes) as f32;
                    let frac = (used / drive.total_bytes as f32).clamp(0.0, 1.0);
                    let fill_color = if frac >= 0.90 {
                        theme.drive_bar_critical
                    } else {
                        theme.drive_bar_fill
                    };
                    let fill_w = (bar_rect.width * frac).max(if frac > 0.0 { 2.0 } else { 0.0 });
                    rt.fill_rounded_rect(
                        Rect::new(bar_rect.x, bar_rect.y, fill_w, bar_rect.height),
                        1.5,
                        1.5,
                        fill_color,
                    );
                }
            } else {
                let text_rect = Rect::new(text_left, row.y, text_w, row.height);
                let fmt = if matches!(node.target, NavNodeTarget::SectionHeader) {
                    &graphics.text_body_bold
                } else {
                    &graphics.text_small
                };
                rt.draw_text(&node.label, fmt, text_rect, theme.text_primary);
            }
        }

        rt.pop_clip();

        self.scrollbar.render(
            rt,
            theme,
            self.rect,
            self.content_height(),
            self.rect.height,
            self.scroll_offset,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_nav_pane_lazy_expand_and_scrollbar_interaction() {
        let kf = KnownFolders {
            desktop: Some(PathBuf::from(r"C:\Users\Test\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Test\Downloads")),
            documents: Some(PathBuf::from(r"C:\Users\Test\Documents")),
            pictures: Some(PathBuf::from(r"C:\Users\Test\Pictures")),
            music: Some(PathBuf::from(r"C:\Users\Test\Music")),
            videos: Some(PathBuf::from(r"C:\Users\Test\Videos")),
            onedrive: Some(PathBuf::from(r"C:\Users\Test\OneDrive")),
        };
        let drives = vec![
            DriveInfo {
                root: r"C:\".to_string(),
                label: "Windows".to_string(),
                drive_type: 3,
                total_bytes: 500_000_000_000,
                free_bytes: 100_000_000_000,
            },
            DriveInfo {
                root: r"D:\".to_string(),
                label: "Data".to_string(),
                drive_type: 3,
                total_bytes: 1_000_000_000_000,
                free_bytes: 900_000_000_000,
            },
        ];

        let mut nav = NavPaneState::new(&kf, &[], &drives);
        // Short viewport forces vertical scrollbar to appear.
        nav.set_rect(Rect::new(0.0, 136.0, 220.0, 180.0));
        assert!(nav.max_scroll() > 0.0);

        // Hovering scrollbar strip expands thin pill state.
        let strip = FluentScrollbar::hit_strip(nav.rect);
        assert!(nav.on_mouse_move(strip.x + 2.0, strip.y + 10.0));
        assert!(nav.scrollbar.hovered);

        // Clicking and dragging scrollbar moves scroll_offset without navigating.
        assert!(nav.on_mouse_down(strip.x + 2.0, strip.y + 80.0).is_none());
        assert!(nav.scrollbar.dragging);
        assert!(nav.on_mouse_move(strip.x + 2.0, strip.y + 120.0));
        assert!(nav.scroll_offset > 0.0);
        assert!(nav.on_mouse_up());
        assert!(!nav.scrollbar.dragging);

        // Find C:\ node and request subdirs on chevron toggle.
        let c_vis_idx = nav
            .visible_ids
            .iter()
            .position(|&id| {
                nav.nodes[id].target == NavNodeTarget::Location(Location::Path(PathBuf::from(r"C:\")))
            })
            .expect("C:\\ drive visible");
        let c_node_id = nav.visible_ids[c_vis_idx];
        let action = nav.toggle_expand(c_vis_idx);
        assert_eq!(
            action,
            NavPaneAction::RequestSubdirs {
                node_id: c_node_id,
                path: PathBuf::from(r"C:\"),
            }
        );

        let before_count = nav.visible_ids.len();
        nav.apply_subdirs(
            c_node_id,
            Path::new(r"C:\"),
            vec![
                ("Program Files".to_string(), PathBuf::from(r"C:\Program Files"), true),
                ("Users".to_string(), PathBuf::from(r"C:\Users"), true),
            ],
        );
        assert_eq!(nav.visible_ids.len(), before_count + 2);
        assert!(nav.nodes[c_node_id].expanded);
    }

    #[test]
    fn test_nav_pane_set_drives_preserves_expanded_nodes_and_scroll() {
        let kf = KnownFolders {
            desktop: Some(PathBuf::from(r"C:\Users\Test\Desktop")),
            downloads: Some(PathBuf::from(r"C:\Users\Test\Downloads")),
            documents: None,
            pictures: None,
            music: None,
            videos: None,
            onedrive: None,
        };
        let initial_drives = vec![
            DriveInfo {
                root: r"C:\".to_string(),
                label: "Windows".to_string(),
                drive_type: 3,
                total_bytes: 500_000_000_000,
                free_bytes: 100_000_000_000,
            },
            DriveInfo {
                root: r"D:\".to_string(),
                label: "Data".to_string(),
                drive_type: 3,
                total_bytes: 1_000_000_000_000,
                free_bytes: 900_000_000_000,
            },
        ];

        let mut nav = NavPaneState::new(&kf, &[], &initial_drives);
        nav.set_rect(Rect::new(0.0, 136.0, 220.0, 160.0));

        // Expand C:\ and a nested subfolder C:\Users
        let c_vis = nav
            .visible_ids
            .iter()
            .position(|&id| {
                nav.nodes[id].target == NavNodeTarget::Location(Location::Path(PathBuf::from(r"C:\")))
            })
            .expect("C:\\ visible");
        let c_id = nav.visible_ids[c_vis];
        let _ = nav.toggle_expand(c_vis);
        nav.apply_subdirs(
            c_id,
            Path::new(r"C:\"),
            vec![
                ("Program Files".to_string(), PathBuf::from(r"C:\Program Files"), false),
                ("Users".to_string(), PathBuf::from(r"C:\Users"), true),
            ],
        );

        let users_vis = nav
            .visible_ids
            .iter()
            .position(|&id| {
                nav.nodes[id].target
                    == NavNodeTarget::Location(Location::Path(PathBuf::from(r"C:\Users")))
            })
            .expect("Users visible");
        let users_id = nav.visible_ids[users_vis];
        let _ = nav.toggle_expand(users_vis);
        nav.apply_subdirs(
            users_id,
            Path::new(r"C:\Users"),
            vec![("Alice".to_string(), PathBuf::from(r"C:\Users\Alice"), false)],
        );

        assert!(nav.on_mouse_wheel(-1.5));
        let prev_scroll = nav.scroll_offset;
        assert!(prev_scroll > 0.0);

        // Refresh drives: C:\ has updated free_bytes, D:\ removed, E:\ added
        let updated_drives = vec![
            DriveInfo {
                root: r"C:\".to_string(),
                label: "Windows".to_string(),
                drive_type: 3,
                total_bytes: 500_000_000_000,
                free_bytes: 88_000_000_000,
            },
            DriveInfo {
                root: r"E:\".to_string(),
                label: "USB".to_string(),
                drive_type: 2,
                total_bytes: 32_000_000_000,
                free_bytes: 16_000_000_000,
            },
        ];
        nav.set_drives(&updated_drives);

        // Expanded C:\ and C:\Users -> Alice must still be visible and expanded
        assert!(nav.nodes[c_id].expanded);
        assert!(nav.nodes[users_id].expanded);
        assert_eq!(
            nav.nodes[c_id].drive_info.as_ref().map(|d| d.free_bytes),
            Some(88_000_000_000)
        );
        assert!(nav.visible_ids.iter().any(|&id| {
            nav.nodes[id].target
                == NavNodeTarget::Location(Location::Path(PathBuf::from(r"C:\Users\Alice")))
        }));
        assert!(nav.visible_ids.iter().any(|&id| {
            nav.nodes[id].target == NavNodeTarget::Location(Location::Path(PathBuf::from(r"E:\")))
        }));
        assert!(!nav.visible_ids.iter().any(|&id| {
            nav.nodes[id].target == NavNodeTarget::Location(Location::Path(PathBuf::from(r"D:\")))
        }));
        assert!((nav.scroll_offset - prev_scroll).abs() < 0.01);
    }
}
