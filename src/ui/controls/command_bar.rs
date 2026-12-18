use crate::core::snapshot::Location;
use crate::ui::layout::Rect;
use crate::ui::renderer::{SharedGraphics, WindowRenderTarget};
use crate::ui::theme::ThemeTokens;

const CMD_HEIGHT_DIP: f32 = 34.0;
const CMD_ICON_ONLY_W_DIP: f32 = 36.0;
const CMD_GAP_DIP: f32 = 4.0;
const CMD_SEP_PAD_DIP: f32 = 10.0;

/// Identifiers for Windows 11 Explorer command-bar actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CommandId {
    New,
    Cut,
    Copy,
    Paste,
    Rename,
    Delete,
    Restore,
    EmptyRecycleBin,
    Share,
    Sort,
    View,
    More,
    DetailsPane,
}

/// Visual and behavioral state for a single command-bar button.
#[derive(Debug, Clone)]
pub struct CommandButton {
    pub id: CommandId,
    pub label: &'static str,
    pub glyph: &'static str,
    pub show_label: bool,
    pub has_dropdown: bool,
    pub visible: bool,
    pub enabled: bool,
    pub active: bool,
    pub separator_before: bool,
    pub rect: Rect,
}

/// State, virtual-location gating, layout, hit testing, and rendering for Tier 3 (Command Bar).
pub struct CommandBarState {
    pub buttons: Vec<CommandButton>,
    pub hovered: Option<CommandId>,
    pub pressed: Option<CommandId>,
    pub open_menu: Option<CommandId>,
    separator_xs: Vec<f32>,
}

impl Default for CommandBarState {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandBarState {
    pub fn new() -> Self {
        let buttons = vec![
            CommandButton {
                id: CommandId::New,
                label: "New",
                glyph: "\u{E710}",
                show_label: true,
                has_dropdown: true,
                visible: true,
                enabled: false,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Cut,
                label: "Cut",
                glyph: "\u{E8C6}",
                show_label: false,
                has_dropdown: false,
                visible: true,
                enabled: false,
                active: false,
                separator_before: true,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Copy,
                label: "Copy",
                glyph: "\u{E8C8}",
                show_label: false,
                has_dropdown: false,
                visible: true,
                enabled: false,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Paste,
                label: "Paste",
                glyph: "\u{E77F}",
                show_label: false,
                has_dropdown: false,
                visible: true,
                enabled: false,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Rename,
                label: "Rename",
                glyph: "\u{E8AC}",
                show_label: false,
                has_dropdown: false,
                visible: true,
                enabled: false,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Delete,
                label: "Delete",
                glyph: "\u{E74D}",
                show_label: false,
                has_dropdown: false,
                visible: true,
                enabled: false,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Restore,
                label: "Restore",
                glyph: "\u{E777}",
                show_label: true,
                has_dropdown: false,
                visible: false,
                enabled: false,
                active: false,
                separator_before: true,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::EmptyRecycleBin,
                label: "Empty",
                glyph: "\u{E74D}",
                show_label: true,
                has_dropdown: false,
                visible: false,
                enabled: false,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Share,
                label: "Share",
                glyph: "\u{E72D}",
                show_label: true,
                has_dropdown: true,
                visible: true,
                enabled: true,
                active: false,
                separator_before: true,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::Sort,
                label: "Sort",
                glyph: "\u{E8CB}",
                show_label: true,
                has_dropdown: true,
                visible: true,
                enabled: true,
                active: false,
                separator_before: true,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::View,
                label: "View",
                glyph: "\u{E8FD}",
                show_label: true,
                has_dropdown: true,
                visible: true,
                enabled: true,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::More,
                label: "More",
                glyph: "\u{E712}",
                show_label: false,
                has_dropdown: false,
                visible: true,
                enabled: true,
                active: false,
                separator_before: true,
                rect: Rect::ZERO,
            },
            CommandButton {
                id: CommandId::DetailsPane,
                label: "Details",
                glyph: "\u{E8A0}",
                show_label: true,
                has_dropdown: false,
                visible: true,
                enabled: true,
                active: false,
                separator_before: false,
                rect: Rect::ZERO,
            },
        ];

        Self {
            buttons,
            hovered: None,
            pressed: None,
            open_menu: None,
            separator_xs: Vec::new(),
        }
    }

    /// Recomputes enabled/visible flags for all command-bar actions based on active `Location`,
    /// selection count, clipboard availability, item count, details pane state, and remote share
    /// writability.
    pub fn update(
        &mut self,
        location: &Location,
        selection_count: usize,
        can_paste: bool,
        item_count: usize,
        details_open: bool,
        lan_writable: bool,
    ) {
        let is_fs = matches!(location, Location::Path(_));
        let is_lan_share = matches!(location, Location::LanShare { .. });
        let is_recycle = matches!(location, Location::RecycleBin);
        let has_sel = selection_count > 0;
        let can_write = is_fs || (is_lan_share && lan_writable);

        for btn in &mut self.buttons {
            match btn.id {
                CommandId::New => {
                    btn.visible = !is_recycle;
                    btn.enabled = can_write;
                }
                CommandId::Cut => {
                    btn.visible = !is_recycle;
                    btn.enabled = is_fs && has_sel;
                }
                CommandId::Copy => {
                    btn.visible = !is_recycle;
                    btn.enabled = (is_fs || is_lan_share) && has_sel;
                }
                CommandId::Paste => {
                    btn.visible = !is_recycle;
                    btn.enabled = can_write && can_paste;
                }
                CommandId::Rename => {
                    btn.visible = !is_recycle;
                    btn.enabled = can_write && selection_count == 1;
                }
                CommandId::Delete => {
                    btn.visible = true;
                    btn.enabled = (is_fs || is_recycle || (is_lan_share && lan_writable)) && has_sel;
                    btn.separator_before = false;
                }
                CommandId::Restore => {
                    btn.visible = is_recycle;
                    btn.enabled = is_recycle && has_sel;
                    btn.separator_before = false;
                }
                CommandId::EmptyRecycleBin => {
                    btn.visible = is_recycle;
                    btn.enabled = is_recycle && item_count > 0;
                    btn.separator_before = false;
                }
                CommandId::Share => {
                    btn.visible = !is_recycle;
                    btn.enabled = true;
                }
                CommandId::Sort | CommandId::View | CommandId::More => {
                    btn.visible = true;
                    btn.enabled = true;
                }
                CommandId::DetailsPane => {
                    btn.visible = true;
                    btn.enabled = true;
                    btn.active = details_open;
                }
            }
        }
    }

    pub fn is_enabled(&self, id: CommandId) -> bool {
        self.buttons
            .iter()
            .find(|b| b.id == id)
            .is_some_and(|b| b.visible && b.enabled)
    }

    pub fn is_visible(&self, id: CommandId) -> bool {
        self.buttons.iter().find(|b| b.id == id).is_some_and(|b| b.visible)
    }

    pub fn button_rect(&self, id: CommandId) -> Option<Rect> {
        self.buttons
            .iter()
            .find(|b| b.id == id && b.visible)
            .map(|b| b.rect)
    }

    fn estimate_button_width(btn: &CommandButton) -> f32 {
        if !btn.show_label {
            return CMD_ICON_ONLY_W_DIP;
        }
        let label_w = btn.label.chars().count() as f32 * 7.0;
        let chevron_w = if btn.has_dropdown { 16.0 } else { 0.0 };
        (30.0 + label_w + chevron_w + 10.0).max(68.0)
    }

    /// Computes non-overlapping DIP rectangles inside `bar_rect` (`Details` right-aligned).
    pub fn compute_layout(&mut self, bar_rect: Rect) {
        self.separator_xs.clear();
        if bar_rect.width <= 0.0 || bar_rect.height <= 0.0 {
            for b in &mut self.buttons {
                b.rect = Rect::ZERO;
            }
            return;
        }

        let btn_y = bar_rect.y + (bar_rect.height - CMD_HEIGHT_DIP) * 0.5;
        let right_pad = 12.0;

        // Right-aligned DetailsPane button
        let mut right_limit = bar_rect.right() - right_pad;
        if let Some(details) = self.buttons.iter_mut().find(|b| b.id == CommandId::DetailsPane) {
            if details.visible {
                let w = Self::estimate_button_width(details).min((bar_rect.width - 24.0).max(0.0));
                let x = (right_limit - w).max(bar_rect.x + 8.0);
                details.rect = Rect::new(x, btn_y, w, CMD_HEIGHT_DIP);
                right_limit = (x - 8.0).max(bar_rect.x);
            } else {
                details.rect = Rect::ZERO;
            }
        }

        let mut x = bar_rect.x + 12.0;
        let mut any_visible_before = false;
        for btn in &mut self.buttons {
            if btn.id == CommandId::DetailsPane {
                continue;
            }
            if !btn.visible {
                btn.rect = Rect::ZERO;
                continue;
            }
            if btn.separator_before && any_visible_before {
                let sep_x = x + CMD_SEP_PAD_DIP * 0.5 - 2.0;
                if sep_x < right_limit {
                    self.separator_xs.push(sep_x);
                }
                x += CMD_SEP_PAD_DIP;
            }

            let w = Self::estimate_button_width(btn);
            if x + w > right_limit {
                btn.rect = Rect::ZERO;
                continue;
            }
            btn.rect = Rect::new(x, btn_y, w, CMD_HEIGHT_DIP);
            x += w + CMD_GAP_DIP;
            any_visible_before = true;
        }
    }

    pub fn hit_test(&self, x_dip: f32, y_dip: f32) -> Option<CommandId> {
        self.buttons
            .iter()
            .find(|b| b.visible && b.rect.contains(x_dip, y_dip))
            .map(|b| b.id)
    }

    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        graphics: &SharedGraphics,
        theme: &ThemeTokens,
        bar_rect: Rect,
    ) {
        let sep_top = bar_rect.y + 12.0;
        let sep_bottom = bar_rect.bottom() - 12.0;
        for &sx in &self.separator_xs {
            rt.draw_line(sx, sep_top, sx, sep_bottom, theme.border_hairline, 1.0);
        }

        for btn in &self.buttons {
            if !btn.visible || btn.rect.width <= 0.0 || btn.rect.height <= 0.0 {
                continue;
            }
            let is_hovered = self.hovered == Some(btn.id);
            let is_pressed = self.pressed == Some(btn.id);
            let is_menu_open = self.open_menu == Some(btn.id);

            if btn.enabled && (is_hovered || is_pressed || is_menu_open || btn.active) {
                rt.fill_rounded_rect(btn.rect, 4.0, 4.0, theme.control_hover);
            }

            let fg = if !btn.enabled {
                theme.text_disabled
            } else if btn.active || is_menu_open {
                theme.accent
            } else {
                theme.text_primary
            };

            if !btn.show_label {
                rt.draw_text(btn.glyph, &graphics.icon_glyph, btn.rect, fg);
                continue;
            }

            let glyph_rect = Rect::new(btn.rect.x + 8.0, btn.rect.y, 18.0, btn.rect.height);
            let glyph_color = if btn.enabled && btn.id == CommandId::New {
                theme.accent
            } else {
                fg
            };
            rt.draw_text(btn.glyph, &graphics.icon_glyph, glyph_rect, glyph_color);

            let right_edge = if btn.has_dropdown {
                btn.rect.right() - 18.0
            } else {
                btn.rect.right() - 8.0
            };
            let label_left = glyph_rect.right() + 6.0;
            if right_edge > label_left {
                let label_rect = Rect::new(
                    label_left,
                    btn.rect.y,
                    right_edge - label_left,
                    btn.rect.height,
                );
                rt.draw_text(btn.label, &graphics.text_small, label_rect, fg);
            }

            if btn.has_dropdown {
                let chev_rect = Rect::new(btn.rect.right() - 18.0, btn.rect.y, 14.0, btn.rect.height);
                rt.draw_text(
                    "\u{E70D}",
                    &graphics.icon_glyph_small,
                    chev_rect,
                    if btn.enabled {
                        theme.text_secondary
                    } else {
                        theme.text_disabled
                    },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn test_command_bar_gating_virtual_vs_filesystem() {
        let mut bar = CommandBarState::new();

        // Home and ThisPc disable New, Paste, Rename, Delete, Cut, Copy.
        for virtual_loc in [Location::Home, Location::ThisPc] {
            bar.update(&virtual_loc, 1, true, 5, false, false);
            assert!(!bar.is_enabled(CommandId::New));
            assert!(!bar.is_enabled(CommandId::Cut));
            assert!(!bar.is_enabled(CommandId::Copy));
            assert!(!bar.is_enabled(CommandId::Paste));
            assert!(!bar.is_enabled(CommandId::Rename));
            assert!(!bar.is_enabled(CommandId::Delete));
            assert!(!bar.is_visible(CommandId::Restore));
            assert!(!bar.is_visible(CommandId::EmptyRecycleBin));
        }

        // RecycleBin disables New/Paste/Rename and adapts Restore/EmptyRecycleBin.
        bar.update(&Location::RecycleBin, 0, true, 0, false, false);
        assert!(!bar.is_enabled(CommandId::New));
        assert!(!bar.is_enabled(CommandId::Paste));
        assert!(!bar.is_enabled(CommandId::Rename));
        assert!(bar.is_visible(CommandId::Restore));
        assert!(bar.is_visible(CommandId::EmptyRecycleBin));
        assert!(!bar.is_enabled(CommandId::Restore));
        assert!(!bar.is_enabled(CommandId::EmptyRecycleBin));

        bar.update(&Location::RecycleBin, 2, false, 3, false, false);
        assert!(bar.is_enabled(CommandId::Restore));
        assert!(bar.is_enabled(CommandId::EmptyRecycleBin));
        assert!(bar.is_enabled(CommandId::Delete));

        // Filesystem Location::Path with no selection: New enabled, Paste follows clipboard.
        let fs_loc = Location::Path(PathBuf::from(r"C:\Temp"));
        bar.update(&fs_loc, 0, false, 10, false, false);
        assert!(bar.is_enabled(CommandId::New));
        assert!(!bar.is_enabled(CommandId::Cut));
        assert!(!bar.is_enabled(CommandId::Copy));
        assert!(!bar.is_enabled(CommandId::Paste));
        assert!(!bar.is_enabled(CommandId::Rename));
        assert!(!bar.is_enabled(CommandId::Delete));
        assert!(bar.is_enabled(CommandId::Share));

        // Single selected item + clipboard enables Cut, Copy, Paste, Rename, Delete.
        bar.update(&fs_loc, 1, true, 10, true, false);
        assert!(bar.is_enabled(CommandId::New));
        assert!(bar.is_enabled(CommandId::Cut));
        assert!(bar.is_enabled(CommandId::Copy));
        assert!(bar.is_enabled(CommandId::Paste));
        assert!(bar.is_enabled(CommandId::Rename));
        assert!(bar.is_enabled(CommandId::Delete));
        assert!(!bar.is_visible(CommandId::Restore));
        assert!(!bar.is_visible(CommandId::EmptyRecycleBin));

        // Remote LAN share: Copy works even read-only; New/Paste/Rename/Delete follow lan_writable.
        let lan_loc = Location::LanShare {
            addr: "192.168.1.50:45778".to_string(),
            host_name: "DESKTOP-PEER".to_string(),
            share_id: "s1".to_string(),
            share_name: "Projects".to_string(),
            rel_path: String::new(),
        };
        bar.update(&lan_loc, 1, true, 4, false, false);
        assert!(bar.is_enabled(CommandId::Copy));
        assert!(!bar.is_enabled(CommandId::Cut));
        assert!(!bar.is_enabled(CommandId::New));
        assert!(!bar.is_enabled(CommandId::Paste));
        assert!(!bar.is_enabled(CommandId::Rename));
        assert!(!bar.is_enabled(CommandId::Delete));

        bar.update(&lan_loc, 1, true, 4, false, true);
        assert!(bar.is_enabled(CommandId::New));
        assert!(bar.is_enabled(CommandId::Copy));
        assert!(bar.is_enabled(CommandId::Paste));
        assert!(bar.is_enabled(CommandId::Rename));
        assert!(bar.is_enabled(CommandId::Delete));
    }
}
