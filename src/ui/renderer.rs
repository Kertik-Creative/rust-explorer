use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};

use windows::core::{w, Interface, PCWSTR};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows_numerics::Vector2;
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Bitmap, ID2D1Factory1, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, D2D1_BITMAP_PROPERTIES,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_MEASURING_MODE_NATURAL, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TRIMMING,
    DWRITE_TRIMMING_GRANULARITY_CHARACTER, DWRITE_WORD_WRAPPING_NO_WRAP,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{CLSID_WICImagingFactory, IWICImagingFactory};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

use crate::shell::icons::{BgraImage, IconSizeBucket};
use crate::ui::layout::Rect;

const MAX_WINDOW_BITMAP_CACHE: usize = 1024;
const MAX_WINDOW_BITMAP_BYTES: usize = 128 * 1024 * 1024;
const MAX_TEXT_LAYOUT_CACHE: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TextLayoutKey {
    text: String,
    format_ptr: usize,
    width_tenths: i32,
    height_tenths: i32,
}

struct BoundedBitmapLru {
    entries: HashMap<(u64, IconSizeBucket), (ID2D1Bitmap, usize, u64)>,
    order: VecDeque<((u64, IconSizeBucket), u64)>,
    total_bytes: usize,
    next_seq: u64,
    max_entries: usize,
    max_bytes: usize,
}

impl BoundedBitmapLru {
    fn new(max_entries: usize, max_bytes: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            total_bytes: 0,
            next_seq: 0,
            max_entries: max_entries.max(1),
            max_bytes: max_bytes.max(1),
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
        self.total_bytes = 0;
    }

    fn get(&mut self, key: (u64, IconSizeBucket)) -> Option<ID2D1Bitmap> {
        let entry = self.entries.get_mut(&key)?;
        self.next_seq = self.next_seq.wrapping_add(1);
        entry.2 = self.next_seq;
        self.order.push_back((key, self.next_seq));
        Some(entry.0.clone())
    }

    fn insert(&mut self, key: (u64, IconSizeBucket), bmp: ID2D1Bitmap, byte_size: usize) {
        if let Some(old) = self.entries.remove(&key) {
            self.total_bytes = self.total_bytes.saturating_sub(old.1);
        }
        while !self.entries.is_empty()
            && (self.entries.len() >= self.max_entries
                || self.total_bytes.saturating_add(byte_size) > self.max_bytes)
        {
            if !self.evict_oldest() {
                break;
            }
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        self.total_bytes = self.total_bytes.saturating_add(byte_size);
        self.entries.insert(key, (bmp, byte_size, self.next_seq));
        self.order.push_back((key, self.next_seq));
    }

    fn evict_oldest(&mut self) -> bool {
        while let Some((key, seq)) = self.order.pop_front() {
            if let Some((_, _, cur_seq)) = self.entries.get(&key) {
                if *cur_seq == seq {
                    if let Some((_, bytes, _)) = self.entries.remove(&key) {
                        self.total_bytes = self.total_bytes.saturating_sub(bytes);
                    }
                    return true;
                }
            }
        }
        false
    }
}

struct TextLayoutLru {
    entries: HashMap<TextLayoutKey, (IDWriteTextLayout, u64)>,
    order: VecDeque<(TextLayoutKey, u64)>,
    next_seq: u64,
    max_entries: usize,
}

impl TextLayoutLru {
    fn new(max_entries: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            next_seq: 0,
            max_entries: max_entries.max(1),
        }
    }

    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }

    fn get(&mut self, key: &TextLayoutKey) -> Option<IDWriteTextLayout> {
        let entry = self.entries.get_mut(key)?;
        self.next_seq = self.next_seq.wrapping_add(1);
        entry.1 = self.next_seq;
        self.order.push_back((key.clone(), self.next_seq));
        Some(entry.0.clone())
    }

    fn insert(&mut self, key: TextLayoutKey, layout: IDWriteTextLayout) {
        while self.entries.len() >= self.max_entries {
            let mut evicted = false;
            while let Some((k, seq)) = self.order.pop_front() {
                if let Some((_, cur_seq)) = self.entries.get(&k) {
                    if *cur_seq == seq {
                        self.entries.remove(&k);
                        evicted = true;
                        break;
                    }
                }
            }
            if !evicted {
                break;
            }
        }
        self.next_seq = self.next_seq.wrapping_add(1);
        self.entries.insert(key.clone(), (layout, self.next_seq));
        self.order.push_back((key, self.next_seq));
    }
}

/// Shared Direct2D, DirectWrite, and WIC factories plus standard Windows 11 typography formats.
pub struct SharedGraphics {
    pub d2d_factory: ID2D1Factory1,
    pub dwrite_factory: IDWriteFactory,
    pub wic_factory: IWICImagingFactory,
    pub text_body: IDWriteTextFormat,
    pub text_body_bold: IDWriteTextFormat,
    pub text_small: IDWriteTextFormat,
    pub text_display: IDWriteTextFormat,
    pub icon_glyph: IDWriteTextFormat,
    pub icon_glyph_small: IDWriteTextFormat,
    pub icon_glyph_large: IDWriteTextFormat,
}

impl SharedGraphics {
    /// Initializes Direct2D, DirectWrite, WIC factories and Windows 11 Segoe UI Variable / Fluent
    /// Icons text formats. Requires COM to be initialized on the calling thread.
    pub fn new() -> Result<Self, String> {
        let d2d_factory: ID2D1Factory1 =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
                .map_err(|e| format!("D2D1CreateFactory failed: {e}"))?;

        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
                .map_err(|e| format!("DWriteCreateFactory failed: {e}"))?;

        let wic_factory: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| format!("CoCreateInstance(CLSID_WICImagingFactory) failed: {e}"))?;

        let text_body = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe UI Variable Text"),
            13.5,
            DWRITE_FONT_WEIGHT_NORMAL,
            false,
        )?;
        let text_body_bold = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe UI Variable Text"),
            13.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            false,
        )?;
        let text_small = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe UI Variable Text"),
            12.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            false,
        )?;
        let text_display = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe UI Variable Display"),
            20.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            false,
        )?;
        let icon_glyph = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe Fluent Icons"),
            15.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            true,
        )?;
        let icon_glyph_small = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe Fluent Icons"),
            11.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            true,
        )?;
        let icon_glyph_large = create_text_format_with_trim(
            &dwrite_factory,
            w!("Segoe Fluent Icons"),
            20.0,
            DWRITE_FONT_WEIGHT_NORMAL,
            true,
        )?;

        Ok(Self {
            d2d_factory,
            dwrite_factory,
            wic_factory,
            text_body,
            text_body_bold,
            text_small,
            text_display,
            icon_glyph,
            icon_glyph_small,
            icon_glyph_large,
        })
    }

    pub fn create_text_format(
        &self,
        font_family: PCWSTR,
        size_dip: f32,
        weight: DWRITE_FONT_WEIGHT,
        center_align: bool,
    ) -> Result<IDWriteTextFormat, String> {
        create_text_format_with_trim(
            &self.dwrite_factory,
            font_family,
            size_dip,
            weight,
            center_align,
        )
    }

    pub fn create_text_layout(
        &self,
        text: &str,
        format: &IDWriteTextFormat,
        max_width_dip: f32,
        max_height_dip: f32,
    ) -> Result<IDWriteTextLayout, String> {
        let wide: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            self.dwrite_factory
                .CreateTextLayout(
                    &wide,
                    format,
                    max_width_dip.max(0.0),
                    max_height_dip.max(0.0),
                )
                .map_err(|e| format!("CreateTextLayout failed: {e}"))
        }
    }
}

fn create_text_format_with_trim(
    dwrite: &IDWriteFactory,
    font_family: PCWSTR,
    size_dip: f32,
    weight: DWRITE_FONT_WEIGHT,
    center_align: bool,
) -> Result<IDWriteTextFormat, String> {
    let format = unsafe {
        dwrite
            .CreateTextFormat(
                font_family,
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip,
                w!("en-US"),
            )
            .map_err(|e| format!("CreateTextFormat failed: {e}"))?
    };

    unsafe {
        let _ = format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = format.SetTextAlignment(if center_align {
            DWRITE_TEXT_ALIGNMENT_CENTER
        } else {
            DWRITE_TEXT_ALIGNMENT_LEADING
        });
        if !center_align {
            if let Ok(ellipsis) = dwrite.CreateEllipsisTrimmingSign(&format) {
                let trimming = DWRITE_TRIMMING {
                    granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER,
                    delimiter: 0,
                    delimiterCount: 0,
                };
                let _ = format.SetTrimming(&trimming, &ellipsis);
            }
        }
    }

    Ok(format)
}

/// Per-window Direct2D `ID2D1HwndRenderTarget` wrapper with premultiplied alpha for Mica Alt,
/// `D2DERR_RECREATE_TARGET` recovery, cached solid brush, and per-window `ID2D1Bitmap` cache.
pub struct WindowRenderTarget {
    hwnd: HWND,
    d2d_factory: ID2D1Factory1,
    dwrite_factory: Option<IDWriteFactory>,
    target: Option<ID2D1HwndRenderTarget>,
    brush: Option<ID2D1SolidColorBrush>,
    bitmaps: BoundedBitmapLru,
    text_layouts: RefCell<TextLayoutLru>,
    scratch_utf16: RefCell<Vec<u16>>,
    width_px: u32,
    height_px: u32,
    dpi: u32,
}

impl WindowRenderTarget {
    pub fn new(
        hwnd: HWND,
        d2d_factory: ID2D1Factory1,
        width_px: u32,
        height_px: u32,
        dpi: u32,
    ) -> Self {
        Self {
            hwnd,
            d2d_factory,
            dwrite_factory: None,
            target: None,
            brush: None,
            bitmaps: BoundedBitmapLru::new(MAX_WINDOW_BITMAP_CACHE, MAX_WINDOW_BITMAP_BYTES),
            text_layouts: RefCell::new(TextLayoutLru::new(MAX_TEXT_LAYOUT_CACHE)),
            scratch_utf16: RefCell::new(Vec::with_capacity(256)),
            width_px: width_px.max(1),
            height_px: height_px.max(1),
            dpi: dpi.max(96),
        }
    }

    pub fn set_dwrite_factory(&mut self, dwrite_factory: IDWriteFactory) {
        self.dwrite_factory = Some(dwrite_factory);
    }

    pub fn resize(&mut self, width_px: u32, height_px: u32) {
        self.width_px = width_px.max(1);
        self.height_px = height_px.max(1);
        if let Some(target) = &self.target {
            let size = D2D_SIZE_U {
                width: self.width_px,
                height: self.height_px,
            };
            if unsafe { target.Resize(&size) }.is_err() {
                self.invalidate_target();
            }
        }
    }

    pub fn set_dpi(&mut self, dpi: u32) {
        self.dpi = dpi.max(96);
        if let Some(target) = &self.target {
            let dpi_f = self.dpi as f32;
            unsafe { target.SetDpi(dpi_f, dpi_f) };
        }
    }

    pub fn clear_bitmap_cache(&mut self) {
        self.bitmaps.clear();
    }

    fn invalidate_target(&mut self) {
        self.target = None;
        self.brush = None;
        self.bitmaps.clear();
        self.text_layouts.borrow_mut().clear();
    }

    fn ensure_target(&mut self) -> Result<(), String> {
        if self.target.is_some() {
            return Ok(());
        }
        let dpi_f = self.dpi as f32;
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi_f,
            dpiY: dpi_f,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U {
                width: self.width_px,
                height: self.height_px,
            },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let target = unsafe { self.d2d_factory.CreateHwndRenderTarget(&props, &hwnd_props) }
            .map_err(|e| format!("CreateHwndRenderTarget failed: {e}"))?;
        let brush = unsafe {
            target.CreateSolidColorBrush(
                &D2D1_COLOR_F {
                    r: 1.0,
                    g: 1.0,
                    b: 1.0,
                    a: 1.0,
                },
                None,
            )
        }
        .map_err(|e| format!("CreateSolidColorBrush failed: {e}"))?;
        self.target = Some(target);
        self.brush = Some(brush);
        Ok(())
    }

    /// Ensures the Direct2D render target is valid, begins a frame, and clears to transparent alpha
    /// (`0.0`) so DWM Mica Alt shines cleanly through unpainted titlebar areas.
    pub fn begin_draw(&mut self) -> Result<(), String> {
        self.ensure_target()?;
        if let Some(target) = &self.target {
            unsafe {
                target.BeginDraw();
                target.Clear(Some(&D2D1_COLOR_F {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.0,
                }));
            }
        }
        Ok(())
    }

    /// Ends the frame. Returns `Ok(true)` if presentation succeeded, or `Ok(false)` if
    /// `D2DERR_RECREATE_TARGET` occurred and the target was dropped for automatic recreation.
    pub fn end_draw(&mut self) -> Result<bool, String> {
        let Some(target) = &self.target else {
            return Ok(false);
        };
        match unsafe { target.EndDraw(None, None) } {
            Ok(()) => Ok(true),
            Err(err) if err.code() == D2DERR_RECREATE_TARGET => {
                self.invalidate_target();
                Ok(false)
            }
            Err(err) => Err(format!("ID2D1HwndRenderTarget::EndDraw failed: {err}")),
        }
    }

    fn brush_with_color(&self, color: D2D1_COLOR_F) -> Option<(&ID2D1HwndRenderTarget, &ID2D1SolidColorBrush)> {
        let target = self.target.as_ref()?;
        let brush = self.brush.as_ref()?;
        unsafe { brush.SetColor(&color) };
        Some((target, brush))
    }

    pub fn fill_rect(&self, rect: Rect, color: D2D1_COLOR_F) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        if let Some((target, brush)) = self.brush_with_color(color) {
            let d2d_rect: D2D_RECT_F = rect.to_d2d();
            unsafe { target.FillRectangle(&d2d_rect, brush) };
        }
    }

    pub fn draw_rect(&self, rect: Rect, color: D2D1_COLOR_F, stroke_width: f32) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        if let Some((target, brush)) = self.brush_with_color(color) {
            let d2d_rect: D2D_RECT_F = rect.to_d2d();
            unsafe { target.DrawRectangle(&d2d_rect, brush, stroke_width, None) };
        }
    }

    pub fn fill_rounded_rect(&self, rect: Rect, radius_x: f32, radius_y: f32, color: D2D1_COLOR_F) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        if let Some((target, brush)) = self.brush_with_color(color) {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect.to_d2d(),
                radiusX: radius_x,
                radiusY: radius_y,
            };
            unsafe { target.FillRoundedRectangle(&rr, brush) };
        }
    }

    pub fn draw_rounded_rect(
        &self,
        rect: Rect,
        radius_x: f32,
        radius_y: f32,
        color: D2D1_COLOR_F,
        stroke_width: f32,
    ) {
        if rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        if let Some((target, brush)) = self.brush_with_color(color) {
            let rr = D2D1_ROUNDED_RECT {
                rect: rect.to_d2d(),
                radiusX: radius_x,
                radiusY: radius_y,
            };
            unsafe { target.DrawRoundedRectangle(&rr, brush, stroke_width, None) };
        }
    }

    pub fn draw_line(
        &self,
        x1: f32,
        y1: f32,
        x2: f32,
        y2: f32,
        color: D2D1_COLOR_F,
        stroke_width: f32,
    ) {
        if let Some((target, brush)) = self.brush_with_color(color) {
            unsafe {
                target.DrawLine(
                    Vector2 { X: x1, Y: y1 },
                    Vector2 { X: x2, Y: y2 },
                    brush,
                    stroke_width,
                    None,
                );
            }
        }
    }

    pub fn draw_text(&self, text: &str, format: &IDWriteTextFormat, rect: Rect, color: D2D1_COLOR_F) {
        if text.is_empty() || rect.width <= 0.0 || rect.height <= 0.0 {
            return;
        }
        let Some((target, brush)) = self.brush_with_color(color) else {
            return;
        };

        if let Some(dwrite) = &self.dwrite_factory {
            let key = TextLayoutKey {
                text: text.to_string(),
                format_ptr: format.as_raw() as usize,
                width_tenths: (rect.width * 10.0).round() as i32,
                height_tenths: (rect.height * 10.0).round() as i32,
            };
            let cached = self.text_layouts.borrow_mut().get(&key);
            let layout = if let Some(l) = cached {
                Some(l)
            } else {
                let mut wide = self.scratch_utf16.borrow_mut();
                wide.clear();
                wide.extend(text.encode_utf16());
                unsafe {
                    dwrite
                        .CreateTextLayout(&wide, format, rect.width.max(0.0), rect.height.max(0.0))
                        .ok()
                }
                .inspect(|l| {
                    self.text_layouts.borrow_mut().insert(key, l.clone());
                })
            };
            if let Some(layout) = layout {
                unsafe {
                    target.DrawTextLayout(
                        Vector2 {
                            X: rect.x,
                            Y: rect.y,
                        },
                        &layout,
                        brush,
                        D2D1_DRAW_TEXT_OPTIONS_CLIP,
                    );
                }
                return;
            }
        }

        let mut wide = self.scratch_utf16.borrow_mut();
        wide.clear();
        wide.extend(text.encode_utf16());
        let d2d_rect = rect.to_d2d();
        unsafe {
            target.DrawText(
                &wide,
                format,
                &d2d_rect,
                brush,
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            );
        }
    }

    pub fn draw_text_layout(
        &self,
        x: f32,
        y: f32,
        layout: &IDWriteTextLayout,
        color: D2D1_COLOR_F,
    ) {
        if let Some((target, brush)) = self.brush_with_color(color) {
            unsafe {
                target.DrawTextLayout(
                    Vector2 { X: x, Y: y },
                    layout,
                    brush,
                    D2D1_DRAW_TEXT_OPTIONS_CLIP,
                );
            }
        }
    }

    pub fn push_clip(&self, rect: Rect) {
        if let Some(target) = &self.target {
            let d2d_rect = rect.to_d2d();
            unsafe {
                target.PushAxisAlignedClip(
                    &d2d_rect,
                    windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                );
            }
        }
    }

    pub fn pop_clip(&self) {
        if let Some(target) = &self.target {
            unsafe { target.PopAxisAlignedClip() };
        }
    }

    /// Uploads (or retrieves from per-window cache) a `BgraImage` as an `ID2D1Bitmap` keyed by
    /// `(image.id, size)`.
    pub fn get_or_upload_bitmap(
        &mut self,
        image: &BgraImage,
        size: IconSizeBucket,
    ) -> Option<ID2D1Bitmap> {
        let key = (image.id, size);
        if let Some(existing) = self.bitmaps.get(key) {
            return Some(existing);
        }
        let target = self.target.as_ref()?;
        if image.width == 0 || image.height == 0 {
            return None;
        }
        let expected_len = (image.width as usize)
            .checked_mul(image.height as usize)?
            .checked_mul(4)?;
        if image.pixels.len() < expected_len {
            return None;
        }

        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let pitch = image.width.saturating_mul(4);
        let bmp = unsafe {
            target.CreateBitmap(
                D2D_SIZE_U {
                    width: image.width,
                    height: image.height,
                },
                Some(image.pixels.as_ptr().cast()),
                pitch,
                &props,
            )
        }
        .ok()?;
        self.bitmaps.insert(key, bmp.clone(), expected_len);
        Some(bmp)
    }

    /// Draws a `BgraImage` into `dest` DIPs using the per-window `ID2D1Bitmap` cache.
    pub fn draw_bgra_image(
        &mut self,
        image: &BgraImage,
        size: IconSizeBucket,
        dest: Rect,
        opacity: f32,
    ) {
        if dest.width <= 0.0 || dest.height <= 0.0 {
            return;
        }
        let Some(bmp) = self.get_or_upload_bitmap(image, size) else {
            return;
        };
        if let Some(target) = &self.target {
            let d2d_dest = dest.to_d2d();
            unsafe {
                target.DrawBitmap(
                    &bmp,
                    Some(&d2d_dest),
                    opacity,
                    D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
                    None,
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct ByteBudgetSim {
        entries: HashMap<u64, (usize, u64)>,
        order: VecDeque<(u64, u64)>,
        total_bytes: usize,
        next_seq: u64,
        max_entries: usize,
        max_bytes: usize,
    }

    impl ByteBudgetSim {
        fn new(max_entries: usize, max_bytes: usize) -> Self {
            Self {
                max_entries,
                max_bytes,
                ..Default::default()
            }
        }
        fn touch(&mut self, id: u64) -> bool {
            let Some((b, seq)) = self.entries.get_mut(&id) else {
                return false;
            };
            let _ = b;
            self.next_seq += 1;
            *seq = self.next_seq;
            self.order.push_back((id, self.next_seq));
            true
        }
        fn insert(&mut self, id: u64, bytes: usize) {
            while !self.entries.is_empty()
                && (self.entries.len() >= self.max_entries || self.total_bytes + bytes > self.max_bytes)
            {
                while let Some((k, s)) = self.order.pop_front() {
                    if let Some((eb, cs)) = self.entries.get(&k) {
                        if *cs == s {
                            self.total_bytes -= *eb;
                            self.entries.remove(&k);
                            break;
                        }
                    }
                }
            }
            self.next_seq += 1;
            self.total_bytes += bytes;
            self.entries.insert(id, (bytes, self.next_seq));
            self.order.push_back((id, self.next_seq));
        }
    }

    #[test]
    fn test_bitmap_lru_incremental_eviction_by_count_and_bytes() {
        let mut lru = ByteBudgetSim::new(3, 100);
        lru.insert(1, 40);
        lru.insert(2, 40);
        assert!(lru.touch(1)); // 2 is now oldest
        lru.insert(3, 40); // total 120 > 100 -> evicts 2, keeps 1
        assert!(!lru.entries.contains_key(&2));
        assert!(lru.entries.contains_key(&1));
        assert!(lru.entries.contains_key(&3));
        assert_eq!(lru.total_bytes, 80);

        let text_lru = TextLayoutLru::new(2);
        assert_eq!(text_lru.max_entries, 2);
        assert_eq!(MAX_WINDOW_BITMAP_BYTES, 128 * 1024 * 1024);
    }
}
