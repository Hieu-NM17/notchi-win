//! Anthropic Standard ("Warm Ink Editorial") design token sheet (`DesignStyle::Anthropic`).
//!
//! Built on the official Anthropic palette (`#141413` dark ink, `#FAF9F5` parchment,
//! `#B0AEA5` mid-gray, `#D97757` terracotta clay, `#6A9BCC` slate blue, `#788C5D` olive sage)
//! with WCAG 2.1 AA-verified text lifts (`>= 4.5:1`), WCAG 1.4.11 interactive outlines
//! (`>= 3.0:1`), stepped architectural corners (`r = 4 / 6 / 8 / 10 dp`), `2 dp` terracotta
//! active tab underline, and `Cambria`-backed `UiSerif` editorial hierarchy.

use notchi_protocol::{ColorRgba, FontFamily};

use crate::app_state::DesignStyle;
use crate::theme::{SwitchStyle, TabIndicatorStyle, ThemeTokens};

/// Official Anthropic Warm Ink Editorial token sheet (`P3`, Council tally `#102`).
///
/// Key polarity invariants:
/// - `#141413` ink on `#D97757` terracotta = `5.90:1` (PASS; parchment would fail at `2.96:1`).
/// - `#141413` ink on `#788C5D` olive sage = `5.01:1` (PASS; parchment would fail at `3.49:1`).
/// - `#FAF9F5` parchment on `#B5483A` crimson `Dismiss` = `5.04:1` (PASS).
/// - `#7A756B` interactive outline clears `3.0:1` across `#141413` (`4.02:1`), `#1D1C1A`
///   (`3.72:1`), `#252421` (`3.39:1`), and `#2B2926` (`3.17:1`).
pub const ANTHROPIC_TOKENS: ThemeTokens = ThemeTokens {
    style: DesignStyle::Anthropic,

    // --- Surface ladder (solid opaque `a = 255` prevents white-wallpaper bleed) ---
    surface_shell: ColorRgba::rgb(0x14, 0x14, 0x13),
    surface_collapsed: ColorRgba::rgb(0x0A, 0x0A, 0x09),
    surface_well: ColorRgba::rgb(0x1D, 0x1C, 0x1A),
    surface_card: ColorRgba::rgb(0x1D, 0x1C, 0x1A),
    surface_elevated: ColorRgba::rgb(0x25, 0x24, 0x21),
    surface_chip: ColorRgba::rgb(0x2B, 0x29, 0x26),
    surface_hover_overlay: ColorRgba::new(0xFA, 0xF9, 0xF5, 14),

    // --- Outlines & hairlines ---
    border_shell: ColorRgba::rgb(0x30, 0x2E, 0x2A),
    border_card: Some(ColorRgba::rgb(0x30, 0x2E, 0x2A)),
    border_card_width_dp: 1.0,
    divider: ColorRgba::rgb(0x30, 0x2E, 0x2A),
    outline_interactive: ColorRgba::rgb(0x7A, 0x75, 0x6B),

    // --- Typography colors (`#FAF9F5` parchment, `#B0AEA5` mid-gray, lifted dim stone) ---
    text_primary: ColorRgba::rgb(0xFA, 0xF9, 0xF5),
    text_muted: ColorRgba::rgb(0xB0, 0xAE, 0xA5),
    // Lifted from `#939188` so `text_dim` stays >= 4.51:1 even on a hovered `#2B2926` chip.
    text_dim: ColorRgba::rgb(0x9E, 0x9C, 0x93),

    // --- Primary (Terracotta Clay `#D97757`), Secondary (Slate Blue), Tertiary (Olive Sage) ---
    accent_primary: ColorRgba::rgb(0xD9, 0x77, 0x57),
    on_accent_primary: ColorRgba::rgb(0x14, 0x14, 0x13),
    accent_primary_container: ColorRgba::rgb(0x3A, 0x26, 0x20),
    on_accent_primary_container: ColorRgba::rgb(0xFA, 0xF9, 0xF5),
    accent_primary_text: ColorRgba::rgb(0xE6, 0x8F, 0x72),

    accent_secondary: ColorRgba::rgb(0x6A, 0x9B, 0xCC),
    on_accent_secondary: ColorRgba::rgb(0x14, 0x14, 0x13),
    accent_secondary_container: ColorRgba::rgb(0x20, 0x2E, 0x3D),
    on_accent_secondary_container: ColorRgba::rgb(0xE8, 0xE6, 0xDC),
    accent_secondary_text: ColorRgba::rgb(0x6A, 0x9B, 0xCC),

    accent_tertiary: ColorRgba::rgb(0x78, 0x8C, 0x5D),
    accent_tertiary_text: ColorRgba::rgb(0x97, 0xAC, 0x7B),

    // --- Semantic status roles ---
    success: ColorRgba::rgb(0x78, 0x8C, 0x5D),
    on_success: ColorRgba::rgb(0x14, 0x14, 0x13),
    success_container: ColorRgba::rgb(0x27, 0x2E, 0x1F),
    on_success_container: ColorRgba::rgb(0xFA, 0xF9, 0xF5),
    success_text: ColorRgba::rgb(0x97, 0xAC, 0x7B),

    warning: ColorRgba::rgb(0xE0, 0xB0, 0x56),
    on_warning: ColorRgba::rgb(0x14, 0x14, 0x13),
    warning_container: ColorRgba::rgb(0x3A, 0x2F, 0x17),
    on_warning_container: ColorRgba::rgb(0xFA, 0xF9, 0xF5),

    error: ColorRgba::rgb(0xB5, 0x48, 0x3A),
    on_error: ColorRgba::rgb(0xFA, 0xF9, 0xF5),
    error_container: ColorRgba::rgb(0x3B, 0x1E, 0x1A),
    on_error_container: ColorRgba::rgb(0xFA, 0xF9, 0xF5),
    error_text: ColorRgba::rgb(0xF2, 0x8B, 0x7A),

    // --- Controls & data visualization ---
    switch_on_track: ColorRgba::rgb(0x78, 0x8C, 0x5D),
    switch_on_thumb: ColorRgba::rgb(0x14, 0x14, 0x13),
    switch_off_track: ColorRgba::rgb(0x25, 0x24, 0x21),
    switch_off_thumb: ColorRgba::rgb(0xB0, 0xAE, 0xA5),
    switch_off_border: ColorRgba::rgb(0x7A, 0x75, 0x6B),

    chart_input: ColorRgba::rgb(0xD9, 0x77, 0x57),
    chart_output: ColorRgba::rgb(0x6A, 0x9B, 0xCC),
    chart_cache_read: ColorRgba::rgb(0x78, 0x8C, 0x5D),
    chart_cache_write: ColorRgba::rgb(0xE0, 0xB0, 0x56),
    chart_segment_radius_dp: 2.0,
    chart_segment_gap_dp: 1.0,

    // `12.5%` tint keeps all 5 Activity Feed mono tags >= 4.82:1 over `#1D1C1A`.
    feed_tag_alpha: 32,

    // --- Collapsed notch inner accents (P7: near-black OLED bezel stealth) ---
    collapsed_accent: ColorRgba::rgb(0xD9, 0x77, 0x57),
    collapsed_sleeping_dot: ColorRgba::rgb(0xE8, 0xE6, 0xDC),
    collapsed_border: ColorRgba::new(0x30, 0x2E, 0x2A, 180),

    // --- Font roles & Vietnamese stacked-diacritic headroom (`Cambria` primary `UiSerif`) ---
    font_display: FontFamily::UiSerif,
    font_body: FontFamily::UiSans,
    font_lyric_active: FontFamily::UiSerif,
    font_hero: FontFamily::UiSerif,
    font_mono: FontFamily::UiMono,
    line_height_body: 1.28,
    line_height_display: 1.35,
    line_height_lyric_active: 1.35,
    lyric_alpha_near: 0.65,
    lyric_alpha_far: 0.50,

    // --- Stepped architectural geometry (`r = 4 / 6 / 8 / 10 dp`, zero pill soup) ---
    radius_panel_dp: 10.0,
    radius_well_dp: 8.0,
    radius_card_dp: 10.0,
    radius_art_dp: 8.0,
    radius_button_dp: 6.0,
    radius_pill_button_dp: 6.0,
    radius_chip_dp: 6.0,
    radius_tag_dp: 4.0,
    radius_nav_capsule_dp: 6.0,
    radius_switch_track_dp: 4.0,
    radius_switch_thumb_dp: 3.0,
    tab_indicator: TabIndicatorStyle::BottomUnderline,
    switch_style: SwitchStyle::Architectural,
    tab_active_weight: 600,
    tab_inactive_weight: 400,

    use_warm_sky: true,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn srgb_luminance(c: ColorRgba) -> f32 {
        let ch = |v: u8| {
            let s = f32::from(v) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * ch(c.r) + 0.7152 * ch(c.g) + 0.0722 * ch(c.b)
    }

    fn contrast(a: ColorRgba, b: ColorRgba) -> f32 {
        let la = srgb_luminance(a);
        let lb = srgb_luminance(b);
        (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
    }

    fn blend_over(fg: ColorRgba, bg: ColorRgba, alpha: f32) -> ColorRgba {
        let ch =
            |f: u8, b: u8| ((f32::from(f) * alpha) + (f32::from(b) * (1.0 - alpha))).round() as u8;
        ColorRgba::rgb(ch(fg.r, bg.r), ch(fg.g, bg.g), ch(fg.b, bg.b))
    }

    #[test]
    fn anthropic_tokens_meet_wcag_aa_and_ui_contrast() {
        let t = &ANTHROPIC_TOKENS;

        for bg in [
            t.surface_shell,
            t.surface_well,
            t.surface_card,
            t.surface_elevated,
            t.surface_chip,
        ] {
            assert!(contrast(t.text_primary, bg) >= 4.5);
            assert!(contrast(t.text_muted, bg) >= 4.5);
            assert!(contrast(t.text_dim, bg) >= 4.5);
            assert!(contrast(t.outline_interactive, bg) >= 3.0);
        }

        // Hovered chip stays >= 4.5:1 even for dim text.
        let hover_chip = blend_over(
            t.surface_hover_overlay,
            t.surface_chip,
            f32::from(t.surface_hover_overlay.a) / 255.0,
        );
        assert!(contrast(t.text_dim, hover_chip) >= 4.5);

        // Filled accent / semantic button polarities.
        assert!(contrast(t.on_accent_primary, t.accent_primary) >= 4.5);
        assert!(contrast(t.on_accent_secondary, t.accent_secondary) >= 4.5);
        assert!(contrast(t.on_success, t.success) >= 4.5);
        assert!(contrast(t.on_warning, t.warning) >= 4.5);
        assert!(contrast(t.on_error, t.error) >= 4.5);
        assert!(contrast(t.switch_on_thumb, t.switch_on_track) >= 4.5);
        assert!(contrast(t.switch_off_border, t.switch_off_track) >= 3.0);

        // Container text pairs.
        assert!(contrast(t.on_accent_primary_container, t.accent_primary_container) >= 4.5);
        assert!(contrast(t.accent_primary_text, t.accent_primary_container) >= 4.5);
        assert!(
            contrast(
                t.on_accent_secondary_container,
                t.accent_secondary_container
            ) >= 4.5
        );
        assert!(contrast(t.accent_secondary_text, t.accent_secondary_container) >= 4.5);
        assert!(contrast(t.on_success_container, t.success_container) >= 4.5);
        assert!(contrast(t.success_text, t.success_container) >= 4.5);
        assert!(contrast(t.on_warning_container, t.warning_container) >= 4.5);
        assert!(contrast(t.warning, t.warning_container) >= 4.5);
        assert!(contrast(t.on_error_container, t.error_container) >= 4.5);
        assert!(contrast(t.error_text, t.error_container) >= 4.5);

        // Tinted Activity Feed tag badges over warm stone card.
        let tag_alpha = f32::from(t.feed_tag_alpha) / 255.0;
        for fg in [
            t.accent_primary_text,
            t.accent_secondary_text,
            t.accent_tertiary_text,
            t.warning,
            t.error_text,
        ] {
            let tag_bg = blend_over(fg, t.surface_card, tag_alpha);
            assert!(
                contrast(fg, tag_bg) >= 4.5,
                "feed tag {fg:?} on {tag_bg:?} fell below 4.5:1"
            );
        }

        // Inactive lyrics remain >= 4.5:1 against shell canvas.
        assert!(
            contrast(
                blend_over(t.text_primary, t.surface_shell, t.lyric_alpha_near),
                t.surface_shell
            ) >= 4.5
        );
        assert!(
            contrast(
                blend_over(t.text_primary, t.surface_shell, t.lyric_alpha_far),
                t.surface_shell
            ) >= 4.5
        );
    }

    #[test]
    fn anthropic_tokens_preserve_editorial_identity() {
        let t = &ANTHROPIC_TOKENS;
        assert_eq!(t.style, DesignStyle::Anthropic);
        assert_eq!(t.font_display, FontFamily::UiSerif);
        assert_eq!(t.font_lyric_active, FontFamily::UiSerif);
        assert_eq!(t.font_hero, FontFamily::UiSerif);
        assert_eq!(t.tab_indicator, TabIndicatorStyle::BottomUnderline);
        assert_eq!(t.switch_style, SwitchStyle::Architectural);
        assert!(t.use_warm_sky);
        assert!(t.line_height_lyric_active >= 1.32);
        assert!(t.border_card.is_some());
    }
}
