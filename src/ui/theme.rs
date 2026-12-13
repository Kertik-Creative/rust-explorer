use windows::core::w;
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Dwm::DwmGetColorizationColor;
use windows_core::BOOL;

use crate::shell::known_folders::read_hkcu_dword;

const DEFAULT_WIN11_ACCENT_ARGB: u32 = 0xFF00_78D4;

/// Converts a `0xAARRGGBB` color integer into a Direct2D `D2D1_COLOR_F`.
#[inline]
pub const fn argb_to_color_f(argb: u32) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: ((argb >> 16) & 0xFF) as f32 / 255.0,
        g: ((argb >> 8) & 0xFF) as f32 / 255.0,
        b: (argb & 0xFF) as f32 / 255.0,
        a: ((argb >> 24) & 0xFF) as f32 / 255.0,
    }
}

/// Windows 11 Light/Dark Fluent palette tokens for Direct2D rendering.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThemeTokens {
    pub is_dark: bool,
    pub accent_argb: u32,
    pub surface_base: D2D1_COLOR_F,
    pub surface_secondary: D2D1_COLOR_F,
    pub tab_active: D2D1_COLOR_F,
    pub tab_inactive: D2D1_COLOR_F,
    pub tab_hover: D2D1_COLOR_F,
    pub command_bar: D2D1_COLOR_F,
    pub nav_bar: D2D1_COLOR_F,
    pub address_pill: D2D1_COLOR_F,
    pub address_pill_hover: D2D1_COLOR_F,
    pub control_hover: D2D1_COLOR_F,
    pub row_hover: D2D1_COLOR_F,
    pub row_selected: D2D1_COLOR_F,
    pub row_selected_inactive: D2D1_COLOR_F,
    pub text_primary: D2D1_COLOR_F,
    pub text_secondary: D2D1_COLOR_F,
    pub text_disabled: D2D1_COLOR_F,
    pub border_hairline: D2D1_COLOR_F,
    pub accent: D2D1_COLOR_F,
    pub close_button_hover: D2D1_COLOR_F,
    pub close_button_pressed: D2D1_COLOR_F,
    pub scrollbar_thumb: D2D1_COLOR_F,
    pub drive_bar_track: D2D1_COLOR_F,
    pub drive_bar_fill: D2D1_COLOR_F,
    pub drive_bar_critical: D2D1_COLOR_F,
}

impl ThemeTokens {
    /// Builds Windows 11 Fluent palette tokens from system dark-mode flag and `0xAARRGGBB` accent.
    pub fn from_system(is_dark: bool, accent_argb: u32) -> Self {
        let rgb = accent_argb & 0x00FF_FFFF;
        let accent = argb_to_color_f(accent_argb);
        let close_button_hover = argb_to_color_f(0xFFC4_2B1C);
        let close_button_pressed = argb_to_color_f(0xFFB2_2417);
        let drive_bar_fill = argb_to_color_f(0xFF26_A0DA);
        let drive_bar_critical = argb_to_color_f(0xFFDA_2626);

        if is_dark {
            let chrome = argb_to_color_f(0xFF2C_2C2C);
            Self {
                is_dark: true,
                accent_argb,
                surface_base: argb_to_color_f(0xFF20_2020),
                surface_secondary: argb_to_color_f(0xFF1C_1C1C),
                tab_active: chrome,
                tab_inactive: argb_to_color_f(0x0000_0000),
                tab_hover: argb_to_color_f(0x0FFF_FFFF),
                command_bar: chrome,
                nav_bar: chrome,
                address_pill: argb_to_color_f(0xFF33_3333),
                address_pill_hover: argb_to_color_f(0xFF3D_3D3D),
                control_hover: argb_to_color_f(0x14FF_FFFF),
                row_hover: argb_to_color_f(0x0FFF_FFFF),
                row_selected: argb_to_color_f(0x4000_0000 | rgb),
                row_selected_inactive: argb_to_color_f(0x1AFF_FFFF),
                text_primary: argb_to_color_f(0xFFFF_FFFF),
                text_secondary: argb_to_color_f(0xFFA0_A0A0),
                text_disabled: argb_to_color_f(0xFF66_6666),
                border_hairline: argb_to_color_f(0xFF38_3838),
                accent,
                close_button_hover,
                close_button_pressed,
                scrollbar_thumb: argb_to_color_f(0x70FF_FFFF),
                drive_bar_track: argb_to_color_f(0xFF3D_3D3D),
                drive_bar_fill,
                drive_bar_critical,
            }
        } else {
            let chrome = argb_to_color_f(0xFFF7_F7F7);
            Self {
                is_dark: false,
                accent_argb,
                surface_base: argb_to_color_f(0xFFFF_FFFF),
                surface_secondary: argb_to_color_f(0xFFF3_F3F3),
                tab_active: chrome,
                tab_inactive: argb_to_color_f(0x0000_0000),
                tab_hover: argb_to_color_f(0x0A00_0000),
                command_bar: chrome,
                nav_bar: chrome,
                address_pill: argb_to_color_f(0xFFFF_FFFF),
                address_pill_hover: argb_to_color_f(0xFFF0_F0F0),
                control_hover: argb_to_color_f(0x0F00_0000),
                row_hover: argb_to_color_f(0x0A00_0000),
                row_selected: argb_to_color_f(0x2E00_0000 | rgb),
                row_selected_inactive: argb_to_color_f(0x1400_0000),
                text_primary: argb_to_color_f(0xFF1A_1A1A),
                text_secondary: argb_to_color_f(0xFF5C_5C5C),
                text_disabled: argb_to_color_f(0xFF9E_9E9E),
                border_hairline: argb_to_color_f(0xFFE5_E5E5),
                accent,
                close_button_hover,
                close_button_pressed,
                scrollbar_thumb: argb_to_color_f(0x7000_0000),
                drive_bar_track: argb_to_color_f(0xFFE0_E0E0),
                drive_bar_fill,
                drive_bar_critical,
            }
        }
    }
}

/// Queries `(is_dark, accent_argb)` read-only from Windows personalization and DWM.
pub fn query_system_theme() -> (bool, u32) {
    let is_dark = read_hkcu_dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("AppsUseLightTheme"),
    ) == Some(0);

    let mut color: u32 = 0;
    let mut opaque_blend = BOOL(0);
    let accent_argb = if unsafe { DwmGetColorizationColor(&mut color, &mut opaque_blend) }.is_ok() {
        0xFF00_0000 | color
    } else {
        DEFAULT_WIN11_ACCENT_ARGB
    };

    (is_dark, accent_argb)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approx_eq_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F) -> bool {
        (a.r - b.r).abs() < 1e-4
            && (a.g - b.g).abs() < 1e-4
            && (a.b - b.b).abs() < 1e-4
            && (a.a - b.a).abs() < 1e-4
    }

    #[test]
    fn test_theme_tokens_light_dark_contrast() {
        let accent = 0xFF00_78D4;
        let dark = ThemeTokens::from_system(true, accent);
        let light = ThemeTokens::from_system(false, accent);

        assert!(dark.is_dark);
        assert!(!light.is_dark);

        // Exact viewport surface tokens: #202020 vs #FFFFFF
        assert!(approx_eq_color(
            dark.surface_base,
            argb_to_color_f(0xFF20_2020)
        ));
        assert!(approx_eq_color(
            light.surface_base,
            argb_to_color_f(0xFFFF_FFFF)
        ));
        assert_ne!(dark.surface_base, light.surface_base);
        assert_ne!(dark.command_bar, light.command_bar);
        assert_ne!(dark.text_primary, light.text_primary);
        assert_ne!(dark.border_hairline, light.border_hairline);

        // Active tab seamlessly connects to command bar; inactive tab stays transparent for Mica Alt.
        assert_eq!(dark.tab_active, dark.command_bar);
        assert_eq!(light.tab_active, light.command_bar);
        assert_eq!(dark.tab_inactive.a, 0.0);
        assert_eq!(light.tab_inactive.a, 0.0);

        // Accent color preserved verbatim, close button hover uses Win11 red (#C42B1C).
        let expected_accent = argb_to_color_f(accent);
        assert!(approx_eq_color(dark.accent, expected_accent));
        assert!(approx_eq_color(light.accent, expected_accent));
        assert_eq!(dark.accent_argb, accent);
        assert_eq!(light.accent_argb, accent);
        assert!(approx_eq_color(
            dark.close_button_hover,
            argb_to_color_f(0xFFC4_2B1C)
        ));

        let (_sys_dark, sys_accent) = query_system_theme();
        assert_eq!(sys_accent & 0xFF00_0000, 0xFF00_0000);
    }
}
