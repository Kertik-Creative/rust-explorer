pub mod command_bar;
pub mod details_pane;
pub mod home_view;
pub mod inline_edit;
pub mod lan_dialog;
pub mod nav_bar;
pub mod nav_pane;
pub mod popup_menu;
pub mod status_bar;
pub mod tab_bar;
pub mod viewport;

use crate::ui::layout::Rect;
use crate::ui::renderer::WindowRenderTarget;
use crate::ui::theme::ThemeTokens;

const SCROLLBAR_STRIP_W_DIP: f32 = 14.0;
const SCROLLBAR_THIN_W_DIP: f32 = 6.0;
const SCROLLBAR_HOVER_W_DIP: f32 = 10.0;
const SCROLLBAR_MIN_THUMB_DIP: f32 = 28.0;
const SCROLLBAR_MARGIN_DIP: f32 = 2.0;

/// Win11 Fluent thin scrollbar (`6px` pill expanding to `10px` on hover/drag).
#[derive(Debug, Clone, Default)]
pub struct FluentScrollbar {
    pub hovered: bool,
    pub dragging: bool,
    drag_grab_offset: f32,
}

impl FluentScrollbar {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_scroll(content_height: f32, viewport_height: f32) -> f32 {
        (content_height - viewport_height).max(0.0)
    }

    pub fn thumb_rect(
        &self,
        track_rect: Rect,
        content_height: f32,
        viewport_height: f32,
        scroll_offset: f32,
    ) -> Option<Rect> {
        let max_scroll = Self::max_scroll(content_height, viewport_height);
        if max_scroll <= 0.5 || track_rect.height <= 4.0 || track_rect.width <= 0.0 {
            return None;
        }
        let usable_h = (track_rect.height - SCROLLBAR_MARGIN_DIP * 2.0).max(1.0);
        let thumb_h = ((viewport_height / content_height.max(1.0)) * usable_h)
            .clamp(SCROLLBAR_MIN_THUMB_DIP.min(usable_h), usable_h);
        let ratio = (scroll_offset / max_scroll).clamp(0.0, 1.0);
        let thumb_y = track_rect.y + SCROLLBAR_MARGIN_DIP + ratio * (usable_h - thumb_h);
        let pill_w = if self.hovered || self.dragging {
            SCROLLBAR_HOVER_W_DIP
        } else {
            SCROLLBAR_THIN_W_DIP
        };
        let thumb_x = track_rect.right() - SCROLLBAR_MARGIN_DIP - pill_w;
        Some(Rect::new(thumb_x, thumb_y, pill_w, thumb_h))
    }

    pub fn hit_strip(pane_rect: Rect) -> Rect {
        let w = SCROLLBAR_STRIP_W_DIP.min(pane_rect.width);
        Rect::new(pane_rect.right() - w, pane_rect.y, w, pane_rect.height)
    }

    pub fn on_mouse_down(
        &mut self,
        track_rect: Rect,
        x_dip: f32,
        y_dip: f32,
        content_height: f32,
        viewport_height: f32,
        scroll_offset: f32,
    ) -> Option<f32> {
        let strip = Self::hit_strip(track_rect);
        if !strip.contains(x_dip, y_dip) {
            return None;
        }
        let thumb = self.thumb_rect(track_rect, content_height, viewport_height, scroll_offset)?;
        let max_scroll = Self::max_scroll(content_height, viewport_height);
        let usable_h = (track_rect.height - SCROLLBAR_MARGIN_DIP * 2.0).max(1.0);
        let travel = (usable_h - thumb.height).max(1.0);
        self.dragging = true;
        self.hovered = true;
        if y_dip >= thumb.y && y_dip <= thumb.bottom() {
            self.drag_grab_offset = y_dip - thumb.y;
            Some(scroll_offset)
        } else {
            self.drag_grab_offset = thumb.height * 0.5;
            let new_top = (y_dip - self.drag_grab_offset - (track_rect.y + SCROLLBAR_MARGIN_DIP))
                .clamp(0.0, travel);
            Some((new_top / travel) * max_scroll)
        }
    }

    pub fn on_mouse_move(
        &mut self,
        track_rect: Rect,
        x_dip: f32,
        y_dip: f32,
        content_height: f32,
        viewport_height: f32,
        scroll_offset: f32,
    ) -> (bool, Option<f32>) {
        if self.dragging {
            let Some(thumb) =
                self.thumb_rect(track_rect, content_height, viewport_height, scroll_offset)
            else {
                self.dragging = false;
                return (true, None);
            };
            let max_scroll = Self::max_scroll(content_height, viewport_height);
            let usable_h = (track_rect.height - SCROLLBAR_MARGIN_DIP * 2.0).max(1.0);
            let travel = (usable_h - thumb.height).max(1.0);
            let new_top = (y_dip - self.drag_grab_offset - (track_rect.y + SCROLLBAR_MARGIN_DIP))
                .clamp(0.0, travel);
            let next_scroll = (new_top / travel) * max_scroll;
            return (true, Some(next_scroll));
        }

        let strip = Self::hit_strip(track_rect);
        let next_hover = strip.contains(x_dip, y_dip)
            && Self::max_scroll(content_height, viewport_height) > 0.5;
        let changed = self.hovered != next_hover;
        self.hovered = next_hover;
        (changed, None)
    }

    pub fn on_mouse_up(&mut self) -> bool {
        let was_dragging = self.dragging;
        self.dragging = false;
        was_dragging
    }

    pub fn render(
        &self,
        rt: &WindowRenderTarget,
        theme: &ThemeTokens,
        track_rect: Rect,
        content_height: f32,
        viewport_height: f32,
        scroll_offset: f32,
    ) {
        if let Some(thumb) =
            self.thumb_rect(track_rect, content_height, viewport_height, scroll_offset)
        {
            let r = thumb.width * 0.5;
            rt.fill_rounded_rect(thumb, r, r, theme.scrollbar_thumb);
        }
    }
}
