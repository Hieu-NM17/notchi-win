//! Google Standard (Material Design 3 Dark tonal system) token sheet.

use notchi_protocol::{ColorRgba, FontFamily};

use crate::app_state::DesignStyle;
use crate::theme::{SwitchStyle, TabIndicatorStyle, ThemeTokens};

/// Material Design 3 dark tonal theme tokens (`P2` ratified).
pub const GOOGLE_TOKENS: ThemeTokens = ThemeTokens {
    style: DesignStyle::Google,

    // Surface ladder (solid a=255 containers, a=245 shell canvas).
    surface_shell: ColorRgba::new(0x10, 0x13, 0x1A, 245), // #10131A surface
    surface_collapsed: ColorRgba::new(0x0A, 0x0C, 0x12, 252), // OLED bezel-stealth (P7)
    surface_well: ColorRgba::rgb(0x18, 0x1C, 0x24),       // #181C24 surfaceContainerLow
    surface_card: ColorRgba::rgb(0x22, 0x27, 0x33),       // #222733 surfaceContainer
    surface_elevated: ColorRgba::rgb(0x2D, 0x33, 0x42),   // #2D3342 surfaceContainerHigh
    surface_chip: ColorRgba::rgb(0x22, 0x27, 0x33),       // #222733 surfaceContainer
    surface_hover_overlay: ColorRgba::new(0xE3, 0xE8, 0xF2, 20), // onSurface @ ~8%

    // Outlines & hairlines (0 dp resting card borders — tonal elevation).
    border_shell: ColorRgba::new(0x3B, 0x42, 0x54, 180), // #3B4254 outlineVariant
    border_card: None,
    border_card_width_dp: 0.0,
    divider: ColorRgba::rgb(0x3B, 0x42, 0x54), // #3B4254 outlineVariant
    outline_interactive: ColorRgba::rgb(0x8E, 0x97, 0xAB), // #8E97AB outline

    // Typography colors.
    text_primary: ColorRgba::rgb(0xE3, 0xE8, 0xF2), // #E3E8F2 onSurface
    text_muted: ColorRgba::rgb(0xB4, 0xBD, 0xD0),   // #B4BDD0 onSurfaceVariant
    text_dim: ColorRgba::rgb(0x9B, 0xA5, 0xBA),     // #9BA5BA onSurfaceMuted

    // Primary / Secondary / Tertiary accents.
    accent_primary: ColorRgba::rgb(0xA8, 0xC7, 0xFA), // #A8C7FA primary
    on_accent_primary: ColorRgba::rgb(0x06, 0x2E, 0x6F), // #062E6F onPrimary
    accent_primary_container: ColorRgba::rgb(0x1B, 0x3A, 0x6B), // #1B3A6B primaryContainer
    on_accent_primary_container: ColorRgba::rgb(0xD3, 0xE3, 0xFD), // #D3E3FD onPrimaryContainer
    accent_primary_text: ColorRgba::rgb(0xA8, 0xC7, 0xFA), // #A8C7FA

    accent_secondary: ColorRgba::rgb(0x81, 0xC9, 0x95), // #81C995 secondary
    on_accent_secondary: ColorRgba::rgb(0x0C, 0x2B, 0x19), // #0C2B19 onSecondary
    accent_secondary_container: ColorRgba::rgb(0x15, 0x3E, 0x26), // #153E26 secondaryContainer
    on_accent_secondary_container: ColorRgba::rgb(0xC4, 0xEE, 0xD0), // #C4EED0 onSecondaryContainer
    accent_secondary_text: ColorRgba::rgb(0x81, 0xC9, 0x95), // #81C995

    accent_tertiary: ColorRgba::rgb(0xD0, 0xBC, 0xFF), // #D0BCFF tertiary
    accent_tertiary_text: ColorRgba::rgb(0xD0, 0xBC, 0xFF), // #D0BCFF

    // Semantic status roles.
    success: ColorRgba::rgb(0x81, 0xC9, 0x95),    // #81C995
    on_success: ColorRgba::rgb(0x0C, 0x2B, 0x19), // #0C2B19
    success_container: ColorRgba::rgb(0x15, 0x3E, 0x26), // #153E26
    on_success_container: ColorRgba::rgb(0xC4, 0xEE, 0xD0), // #C4EED0
    success_text: ColorRgba::rgb(0x81, 0xC9, 0x95), // #81C995

    warning: ColorRgba::rgb(0xFD, 0xD6, 0x63),    // #FDD663
    on_warning: ColorRgba::rgb(0x3D, 0x2E, 0x00), // #3D2E00
    warning_container: ColorRgba::rgb(0x4A, 0x38, 0x00), // #4A3800
    on_warning_container: ColorRgba::rgb(0xFE, 0xEF, 0xC3), // #FEEFC3

    error: ColorRgba::rgb(0xF2, 0xB8, 0xB5),    // #F2B8B5
    on_error: ColorRgba::rgb(0x60, 0x14, 0x10), // #601410
    error_container: ColorRgba::rgb(0x60, 0x14, 0x10), // #601410
    on_error_container: ColorRgba::rgb(0xF9, 0xDE, 0xDC), // #F9DEDC
    error_text: ColorRgba::rgb(0xF2, 0xB8, 0xB5), // #F2B8B5

    // Controls & data visualization.
    switch_on_track: ColorRgba::rgb(0xA8, 0xC7, 0xFA), // primary
    switch_on_thumb: ColorRgba::rgb(0x06, 0x2E, 0x6F), // onPrimary
    switch_off_track: ColorRgba::rgb(0x2D, 0x33, 0x42), // surfaceContainerHigh
    switch_off_thumb: ColorRgba::rgb(0xB4, 0xBD, 0xD0), // onSurfaceVariant
    switch_off_border: ColorRgba::rgb(0x8E, 0x97, 0xAB), // outline

    chart_input: ColorRgba::rgb(0xA8, 0xC7, 0xFA), // primary
    chart_output: ColorRgba::rgb(0x81, 0xC9, 0x95), // secondary
    chart_cache_read: ColorRgba::rgb(0xD0, 0xBC, 0xFF), // tertiary
    chart_cache_write: ColorRgba::rgb(0xFD, 0xD6, 0x63), // warning
    chart_segment_radius_dp: 4.0,
    chart_segment_gap_dp: 2.0,

    feed_tag_alpha: 41, // ~16% tint over surface_well

    // Collapsed notch inner accents (P7).
    collapsed_accent: ColorRgba::rgb(0xA8, 0xC7, 0xFA),
    collapsed_sleeping_dot: ColorRgba::new(0xA8, 0xC7, 0xFA, 200),
    collapsed_border: ColorRgba::new(0x3B, 0x42, 0x54, 100),

    // Font roles & Vietnamese stacked-diacritic headroom (P8).
    font_display: FontFamily::UiSansDisplay,
    font_body: FontFamily::UiSans,
    font_lyric_active: FontFamily::UiSansDisplay,
    font_hero: FontFamily::UiSansDisplay,
    font_mono: FontFamily::UiMono,
    line_height_body: 1.25,
    line_height_display: 1.28,
    line_height_lyric_active: 1.30,
    lyric_alpha_near: 0.60,
    lyric_alpha_far: 0.55,

    // Shape & chrome geometry (P2 ratified).
    radius_panel_dp: 16.0,
    radius_well_dp: 12.0,
    radius_card_dp: 16.0,
    radius_art_dp: 12.0,
    radius_button_dp: 8.0,
    radius_pill_button_dp: 13.0,
    radius_chip_dp: 8.0,
    radius_tag_dp: 6.0,
    radius_nav_capsule_dp: 12.0,
    radius_switch_track_dp: 10.0,
    radius_switch_thumb_dp: 8.0,
    tab_indicator: TabIndicatorStyle::FilledPill,
    switch_style: SwitchStyle::Stadium,
    tab_active_weight: 700,
    tab_inactive_weight: 500,

    use_warm_sky: false,
};

#[cfg(test)]
mod tests {
    use super::*;

    fn rel_luminance(c: ColorRgba) -> f64 {
        fn lin(v: u8) -> f64 {
            let s = f64::from(v) / 255.0;
            if s <= 0.04045 {
                s / 12.92
            } else {
                ((s + 0.055) / 1.055).powf(2.4)
            }
        }
        0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
    }

    fn contrast_ratio(fg: ColorRgba, bg: ColorRgba) -> f64 {
        let l1 = rel_luminance(fg);
        let l2 = rel_luminance(bg);
        let (hi, lo) = if l1 >= l2 { (l1, l2) } else { (l2, l1) };
        (hi + 0.05) / (lo + 0.05)
    }

    fn blend_over(fg: ColorRgba, bg: ColorRgba, alpha: f64) -> ColorRgba {
        let ch = |f: u8, b: u8| -> u8 {
            ((f64::from(f) * alpha) + (f64::from(b) * (1.0 - alpha)))
                .round()
                .clamp(0.0, 255.0) as u8
        };
        ColorRgba::rgb(ch(fg.r, bg.r), ch(fg.g, bg.g), ch(fg.b, bg.b))
    }

    #[test]
    fn google_tokens_meet_wcag_aa_and_non_text_contrast() {
        let t = GOOGLE_TOKENS;
        let shell_over_white = blend_over(
            t.surface_shell,
            ColorRgba::WHITE,
            f64::from(t.surface_shell.a) / 255.0,
        );
        let surfaces = [
            shell_over_white,
            t.surface_well,
            t.surface_card,
            t.surface_elevated,
        ];

        for bg in surfaces {
            assert!(contrast_ratio(t.text_primary, bg) >= 4.5);
            assert!(contrast_ratio(t.text_muted, bg) >= 4.5);
            assert!(contrast_ratio(t.text_dim, bg) >= 4.5);
            assert!(contrast_ratio(t.accent_primary_text, bg) >= 4.5);
            assert!(contrast_ratio(t.accent_secondary_text, bg) >= 4.5);
            assert!(contrast_ratio(t.accent_tertiary_text, bg) >= 4.5);
            assert!(contrast_ratio(t.success_text, bg) >= 4.5);
            assert!(contrast_ratio(t.warning, bg) >= 4.5);
            assert!(contrast_ratio(t.error_text, bg) >= 4.5);
            assert!(contrast_ratio(t.outline_interactive, bg) >= 3.0);
        }

        // Container text pairs.
        assert!(contrast_ratio(t.on_accent_primary, t.accent_primary) >= 4.5);
        assert!(contrast_ratio(t.on_accent_primary_container, t.accent_primary_container) >= 4.5);
        assert!(contrast_ratio(t.on_accent_secondary, t.accent_secondary) >= 4.5);
        assert!(
            contrast_ratio(
                t.on_accent_secondary_container,
                t.accent_secondary_container
            ) >= 4.5
        );
        assert!(contrast_ratio(t.on_success, t.success) >= 4.5);
        assert!(contrast_ratio(t.on_success_container, t.success_container) >= 4.5);
        assert!(contrast_ratio(t.on_warning, t.warning) >= 4.5);
        assert!(contrast_ratio(t.on_warning_container, t.warning_container) >= 4.5);
        assert!(contrast_ratio(t.on_error, t.error) >= 4.5);
        assert!(contrast_ratio(t.on_error_container, t.error_container) >= 4.5);

        // Switch thumb & border contrast.
        assert!(contrast_ratio(t.switch_on_thumb, t.switch_on_track) >= 4.5);
        assert!(contrast_ratio(t.switch_off_thumb, t.switch_off_track) >= 4.5);
        assert!(contrast_ratio(t.switch_off_border, t.switch_off_track) >= 3.0);

        // Tinted Activity Feed tags over surface_well.
        let tag_a = f64::from(t.feed_tag_alpha) / 255.0;
        for col in [
            t.accent_primary_text,
            t.accent_secondary_text,
            t.accent_tertiary_text,
            t.warning,
            t.error_text,
        ] {
            let tag_bg = blend_over(col, t.surface_well, tag_a);
            assert!(contrast_ratio(col, tag_bg) >= 4.5);
        }

        // Inactive lyric alphas over worst-case shell_over_white.
        let near = blend_over(
            t.text_primary,
            shell_over_white,
            f64::from(t.lyric_alpha_near),
        );
        let far = blend_over(
            t.text_primary,
            shell_over_white,
            f64::from(t.lyric_alpha_far),
        );
        assert!(contrast_ratio(near, shell_over_white) >= 4.5);
        assert!(contrast_ratio(far, shell_over_white) >= 4.5);

        // M3 tonal invariant & typography headroom.
        assert!(t.border_card.is_none());
        assert_eq!(t.border_card_width_dp, 0.0);
        assert!(t.line_height_body >= 1.25);
        assert!(t.line_height_display >= 1.25);
        assert!(t.line_height_lyric_active >= 1.25);
        assert_eq!(t.tab_indicator, TabIndicatorStyle::FilledPill);
        assert_eq!(t.switch_style, SwitchStyle::Stadium);
    }
}
