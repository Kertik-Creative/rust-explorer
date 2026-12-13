use windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F;
use windows::Win32::UI::WindowsAndMessaging::{
    HTBOTTOM, HTBOTTOMLEFT, HTBOTTOMRIGHT, HTCAPTION, HTCLIENT, HTCLOSE, HTLEFT, HTMAXBUTTON,
    HTMINBUTTON, HTRIGHT, HTTOP, HTTOPLEFT, HTTOPRIGHT,
};

pub const TAB_STRIP_HEIGHT_DIP: f32 = 40.0;
pub const NAV_BAR_HEIGHT_DIP: f32 = 48.0;
pub const COMMAND_BAR_HEIGHT_DIP: f32 = 48.0;
pub const STATUS_BAR_HEIGHT_DIP: f32 = 26.0;
pub const CAPTION_BUTTON_WIDTH_DIP: f32 = 46.0;
pub const SPLITTER_WIDTH_DIP: f32 = 4.0;
const BASE_RESIZE_BORDER_PX_96DPI: f32 = 8.0;

/// Device-independent pixel (DIP) rectangle.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const ZERO: Self = Self {
        x: 0.0,
        y: 0.0,
        width: 0.0,
        height: 0.0,
    };

    #[inline]
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    #[inline]
    pub fn right(self) -> f32 {
        self.x + self.width
    }

    #[inline]
    pub fn bottom(self) -> f32 {
        self.y + self.height
    }

    #[inline]
    pub fn contains(self, px: f32, py: f32) -> bool {
        self.width > 0.0
            && self.height > 0.0
            && px >= self.x
            && px < self.right()
            && py >= self.y
            && py < self.bottom()
    }

    #[inline]
    pub fn inset(self, dx: f32, dy: f32) -> Self {
        let w = (self.width - 2.0 * dx).max(0.0);
        let h = (self.height - 2.0 * dy).max(0.0);
        Self {
            x: self.x + dx,
            y: self.y + dy,
            width: w,
            height: h,
        }
    }

    #[inline]
    pub fn to_d2d(self) -> D2D_RECT_F {
        D2D_RECT_F {
            left: self.x,
            top: self.y,
            right: self.right(),
            bottom: self.bottom(),
        }
    }
}

/// Caption button hit rectangles in DIPs (top-right of `tab_strip`).
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct CaptionButtonRects {
    pub minimize: Rect,
    pub maximize: Rect,
    pub close: Rect,
}

/// Pure DIP geometry for the 4-tier Windows 11 Explorer window chrome and workspace panes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayoutMetrics {
    pub width_dip: f32,
    pub height_dip: f32,
    pub tab_strip: Rect,
    pub caption_buttons: CaptionButtonRects,
    pub nav_bar: Rect,
    pub address_bar: Rect,
    pub search_box: Rect,
    pub command_bar: Rect,
    pub nav_pane: Rect,
    pub nav_splitter: Rect,
    pub viewport: Rect,
    pub details_splitter: Rect,
    pub details_pane: Rect,
    pub status_bar: Rect,
}

impl LayoutMetrics {
    /// Computes non-overlapping, non-negative DIP rectangles for all window chrome tiers and panes.
    pub fn compute(
        width_dip: f32,
        height_dip: f32,
        nav_width_dip: f32,
        details_width_dip: f32,
        show_details_pane: bool,
    ) -> Self {
        let w = width_dip.max(0.0);
        let h = height_dip.max(0.0);

        // Tier 1: Tab strip (left) + Win11 caption buttons (right, 3 x 46 DIP)
        let total_caption_w = (CAPTION_BUTTON_WIDTH_DIP * 3.0).min(w);
        let btn_w = total_caption_w / 3.0;
        let caption_x = (w - total_caption_w).max(0.0);
        let tab_strip = Rect::new(0.0, 0.0, caption_x, TAB_STRIP_HEIGHT_DIP);
        let caption_buttons = CaptionButtonRects {
            minimize: Rect::new(caption_x, 0.0, btn_w, TAB_STRIP_HEIGHT_DIP),
            maximize: Rect::new(caption_x + btn_w, 0.0, btn_w, TAB_STRIP_HEIGHT_DIP),
            close: Rect::new(
                caption_x + 2.0 * btn_w,
                0.0,
                (w - (caption_x + 2.0 * btn_w)).max(0.0),
                TAB_STRIP_HEIGHT_DIP,
            ),
        };

        // Tier 2: Navigation bar + Address pill + Search pill
        let nav_bar = Rect::new(0.0, TAB_STRIP_HEIGHT_DIP, w, NAV_BAR_HEIGHT_DIP);
        let nav_btns_w = 148.0_f32.min(w * 0.4);
        let right_pad = 12.0_f32.min((w - nav_btns_w).max(0.0) * 0.1);
        let gap = 8.0_f32.min((w - nav_btns_w - right_pad).max(0.0) * 0.1);
        let avail_bars = (w - nav_btns_w - right_pad - gap).max(0.0);
        let search_w = (w * 0.24).clamp(160.0, 280.0).min(avail_bars * 0.45);
        let addr_w = (avail_bars - search_w).max(0.0);
        let pill_h = 32.0;
        let pill_y = nav_bar.y + (NAV_BAR_HEIGHT_DIP - pill_h) * 0.5;
        let address_bar = Rect::new(nav_btns_w, pill_y, addr_w, pill_h);
        let search_box = Rect::new(address_bar.right() + gap, pill_y, search_w, pill_h);

        // Tier 3: Command bar
        let command_bar = Rect::new(0.0, nav_bar.bottom(), w, COMMAND_BAR_HEIGHT_DIP);

        // Tier 4: Status bar pinned to bottom (or immediately below chrome at tiny heights)
        let chrome_top = command_bar.bottom();
        let status_y = (h - STATUS_BAR_HEIGHT_DIP).max(chrome_top);
        let status_bar = Rect::new(0.0, status_y, w, STATUS_BAR_HEIGHT_DIP);
        let body_h = (h - chrome_top - STATUS_BAR_HEIGHT_DIP).max(0.0);

        // Workspace panes: [nav_pane | nav_splitter | viewport | details_splitter | details_pane]
        let nav_splitter_w = if w >= SPLITTER_WIDTH_DIP {
            SPLITTER_WIDTH_DIP
        } else {
            0.0
        };
        let details_splitter_w = if show_details_pane && w >= nav_splitter_w + SPLITTER_WIDTH_DIP {
            SPLITTER_WIDTH_DIP
        } else {
            0.0
        };
        let splitters_total = nav_splitter_w + details_splitter_w;
        let min_viewport_w = 120.0_f32.min((w - splitters_total).max(0.0) * 0.4);
        let max_side_total = (w - splitters_total - min_viewport_w).max(0.0);

        let mut nav_w = nav_width_dip.max(0.0);
        let mut details_w = if show_details_pane {
            details_width_dip.max(0.0)
        } else {
            0.0
        };
        let side_sum = nav_w + details_w;
        if side_sum > max_side_total && side_sum > 0.0 {
            let scale = max_side_total / side_sum;
            nav_w *= scale;
            details_w *= scale;
        }

        let nav_pane = Rect::new(0.0, chrome_top, nav_w, body_h);
        let nav_splitter = Rect::new(nav_pane.right(), chrome_top, nav_splitter_w, body_h);

        let details_x = (w - details_w).max(nav_splitter.right() + details_splitter_w);
        let details_splitter_x = (details_x - details_splitter_w).max(nav_splitter.right());
        let viewport_w = (details_splitter_x - nav_splitter.right()).max(0.0);
        let viewport = Rect::new(nav_splitter.right(), chrome_top, viewport_w, body_h);

        let details_splitter = Rect::new(details_splitter_x, chrome_top, details_splitter_w, body_h);
        let details_pane = Rect::new(
            details_splitter.right(),
            chrome_top,
            (w - details_splitter.right()).max(0.0),
            body_h,
        );

        Self {
            width_dip: w,
            height_dip: h,
            tab_strip,
            caption_buttons,
            nav_bar,
            address_bar,
            search_box,
            command_bar,
            nav_pane,
            nav_splitter,
            viewport,
            details_splitter,
            details_pane,
            status_bar,
        }
    }
}

/// Pure `WM_NCHITTEST` classifier in window-relative physical pixels.
///
/// Checks DPI-scaled outer resize borders first when not maximized, then caption buttons
/// (`HTMINBUTTON`, `HTMAXBUTTON` for Win11 Snap Layouts, `HTCLOSE`), interactive tab-strip
/// controls (`HTCLIENT`), empty tab bar space (`HTCAPTION`), and finally `HTCLIENT`.
#[allow(clippy::too_many_arguments)]
pub fn classify_hit_test(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    dpi: u32,
    maximized: bool,
    caption_rects: &CaptionButtonRects,
    interactive_tab_rects: &[Rect],
) -> isize {
    if width <= 0 || height <= 0 {
        return HTCLIENT as isize;
    }

    let dpi_safe = dpi.max(96) as f32;
    if !maximized {
        let border_px = ((BASE_RESIZE_BORDER_PX_96DPI * dpi_safe) / 96.0).round() as i32;
        let on_left = x < border_px;
        let on_right = x >= width - border_px;
        let on_top = y < border_px;
        let on_bottom = y >= height - border_px;

        match (on_left, on_right, on_top, on_bottom) {
            (true, false, true, false) => return HTTOPLEFT as isize,
            (false, true, true, false) => return HTTOPRIGHT as isize,
            (true, false, false, true) => return HTBOTTOMLEFT as isize,
            (false, true, false, true) => return HTBOTTOMRIGHT as isize,
            (false, false, true, false) => return HTTOP as isize,
            (false, false, false, true) => return HTBOTTOM as isize,
            (true, false, false, false) => return HTLEFT as isize,
            (false, true, false, false) => return HTRIGHT as isize,
            _ => {}
        }
    }

    let inv_scale = 96.0 / dpi_safe;
    let x_dip = x as f32 * inv_scale;
    let y_dip = y as f32 * inv_scale;

    if caption_rects.close.contains(x_dip, y_dip) {
        return HTCLOSE as isize;
    }
    if caption_rects.maximize.contains(x_dip, y_dip) {
        return HTMAXBUTTON as isize;
    }
    if caption_rects.minimize.contains(x_dip, y_dip) {
        return HTMINBUTTON as isize;
    }

    if interactive_tab_rects
        .iter()
        .any(|rect| rect.contains(x_dip, y_dip))
    {
        return HTCLIENT as isize;
    }

    if (0.0..TAB_STRIP_HEIGHT_DIP).contains(&y_dip) {
        return HTCAPTION as isize;
    }

    HTCLIENT as isize
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: Rect, b: Rect) -> bool {
        if a.width <= 0.0 || a.height <= 0.0 || b.width <= 0.0 || b.height <= 0.0 {
            return false;
        }
        a.x < b.right() && a.right() > b.x && a.y < b.bottom() && a.bottom() > b.y
    }

    #[test]
    fn test_layout_metrics_chrome_heights_and_non_overlapping() {
        let standard = LayoutMetrics::compute(1280.0, 800.0, 220.0, 280.0, true);
        assert_eq!(standard.tab_strip.height, 40.0);
        assert_eq!(standard.nav_bar.height, 48.0);
        assert_eq!(standard.command_bar.height, 48.0);
        assert_eq!(standard.status_bar.height, 26.0);

        assert!(!rects_overlap(
            standard.tab_strip,
            standard.caption_buttons.minimize
        ));
        assert!(!rects_overlap(standard.address_bar, standard.search_box));
        assert!(!rects_overlap(standard.nav_pane, standard.viewport));
        assert!(!rects_overlap(standard.viewport, standard.details_pane));
        assert!(!rects_overlap(standard.command_bar, standard.viewport));
        assert!(!rects_overlap(standard.viewport, standard.status_bar));
        assert_eq!(
            standard.viewport.height,
            800.0 - 40.0 - 48.0 - 48.0 - 26.0
        );

        let tiny = LayoutMetrics::compute(400.0, 300.0, 220.0, 280.0, true);
        assert_eq!(tiny.tab_strip.height, 40.0);
        assert_eq!(tiny.nav_bar.height, 48.0);
        assert_eq!(tiny.command_bar.height, 48.0);
        assert_eq!(tiny.status_bar.height, 26.0);
        assert!(tiny.viewport.width > 0.0);
        assert_eq!(tiny.viewport.height, 300.0 - 40.0 - 48.0 - 48.0 - 26.0);
        assert!(!rects_overlap(tiny.nav_pane, tiny.viewport));
        assert!(!rects_overlap(tiny.viewport, tiny.details_pane));
        assert!(!rects_overlap(tiny.address_bar, tiny.search_box));

        let extreme = LayoutMetrics::compute(100.0, 80.0, 220.0, 280.0, true);
        for r in [
            extreme.tab_strip,
            extreme.nav_bar,
            extreme.address_bar,
            extreme.search_box,
            extreme.command_bar,
            extreme.nav_pane,
            extreme.nav_splitter,
            extreme.viewport,
            extreme.details_splitter,
            extreme.details_pane,
            extreme.status_bar,
        ] {
            assert!(r.width >= 0.0 && r.height >= 0.0);
        }
    }

    #[test]
    fn test_nchittest_regions_snap_layout_and_resize() {
        let width_dip = 1000.0;
        let height_dip = 700.0;
        let metrics = LayoutMetrics::compute(width_dip, height_dip, 220.0, 280.0, false);
        let tab_rect = Rect::new(12.0, 4.0, 180.0, 36.0);
        let add_btn_rect = Rect::new(196.0, 8.0, 28.0, 28.0);
        let interactive = [tab_rect, add_btn_rect];

        for dpi in [96u32, 144u32] {
            let scale = dpi as f32 / 96.0;
            let w_px = (width_dip * scale).round() as i32;
            let h_px = (height_dip * scale).round() as i32;

            // Maximize button -> HTMAXBUTTON (triggers Win11 Snap Layouts)
            let max_cx = ((metrics.caption_buttons.maximize.x
                + metrics.caption_buttons.maximize.width * 0.5)
                * scale)
                .round() as i32;
            let max_cy = ((metrics.caption_buttons.maximize.y
                + metrics.caption_buttons.maximize.height * 0.5)
                * scale)
                .round() as i32;
            assert_eq!(
                classify_hit_test(
                    max_cx,
                    max_cy,
                    w_px,
                    h_px,
                    dpi,
                    false,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTMAXBUTTON as isize,
                "maximize center should hit HTMAXBUTTON at {dpi} DPI"
            );

            // Empty tab bar -> HTCAPTION
            let empty_x = (500.0 * scale).round() as i32;
            let empty_y = (20.0 * scale).round() as i32;
            assert_eq!(
                classify_hit_test(
                    empty_x,
                    empty_y,
                    w_px,
                    h_px,
                    dpi,
                    false,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTCAPTION as isize,
                "empty tab bar should hit HTCAPTION at {dpi} DPI"
            );

            // Interactive tab / add button -> HTCLIENT
            let tab_cx = (100.0 * scale).round() as i32;
            let tab_cy = (20.0 * scale).round() as i32;
            assert_eq!(
                classify_hit_test(
                    tab_cx,
                    tab_cy,
                    w_px,
                    h_px,
                    dpi,
                    false,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTCLIENT as isize
            );
            let add_cx = (210.0 * scale).round() as i32;
            assert_eq!(
                classify_hit_test(
                    add_cx,
                    tab_cy,
                    w_px,
                    h_px,
                    dpi,
                    false,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTCLIENT as isize
            );

            // Resize borders when unmaximized
            assert_eq!(
                classify_hit_test(
                    2,
                    2,
                    w_px,
                    h_px,
                    dpi,
                    false,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTTOPLEFT as isize
            );
            assert_eq!(
                classify_hit_test(
                    w_px - 2,
                    h_px - 2,
                    w_px,
                    h_px,
                    dpi,
                    false,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTBOTTOMRIGHT as isize
            );

            // Scaled border check: (9, 9) is inside 144-DPI border (~12px) but outside 96-DPI border (~8px)
            let hit_9_9 = classify_hit_test(
                9,
                9,
                w_px,
                h_px,
                dpi,
                false,
                &metrics.caption_buttons,
                &interactive,
            );
            if dpi == 144 {
                assert_eq!(hit_9_9, HTTOPLEFT as isize);
            } else {
                assert_eq!(hit_9_9, HTCAPTION as isize);
            }

            // Maximized: no resize borders even at (1, 1), maximize button still returns HTMAXBUTTON
            assert_ne!(
                classify_hit_test(
                    1,
                    1,
                    w_px,
                    h_px,
                    dpi,
                    true,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTTOPLEFT as isize
            );
            assert_eq!(
                classify_hit_test(
                    max_cx,
                    max_cy,
                    w_px,
                    h_px,
                    dpi,
                    true,
                    &metrics.caption_buttons,
                    &interactive
                ),
                HTMAXBUTTON as isize
            );
        }
    }
}
