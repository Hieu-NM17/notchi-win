//! Dual Design System token definitions shared by Google Standard (`theme_google.rs`)
//! and Anthropic Standard (`theme_anthropic.rs`).

use notchi_protocol::{ColorRgba, FontFamily};

use crate::app_state::DesignStyle;

/// Active tab indicator style rendered inside the expanded `36 dp` header bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabIndicatorStyle {
    /// Filled stadium pill behind the active tab (Google M3).
    FilledPill,
    /// `2 dp` bottom accent underline with no filled pill (Anthropic editorial).
    BottomUnderline,
}

/// Toggle switch geometry rendered with pure vector primitives (no tiny Unicode glyphs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SwitchStyle {
    /// Stadium track (`r = h / 2`) with circular thumb (Google M3).
    Stadium,
    /// Restrained architectural track (`r = 4`) with rounded-square thumb (`r = 3`).
    Architectural,
}

/// Complete visual token sheet defining a user-switchable Notchi design direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeTokens {
    pub style: DesignStyle,

    // --- Surface ladder ---
    /// Primary expanded silhouette fill.
    pub surface_shell: ColorRgba,
    /// Collapsed `34 dp` notch shell fill (kept near-black OLED bezel-stealth per P7).
    pub surface_collapsed: ColorRgba,
    /// Recessed content well (feeds, tables, left lyrics pane).
    pub surface_well: ColorRgba,
    /// Resting card / header nav capsule surface.
    pub surface_card: ColorRgba,
    /// Elevated / secondary chip / interactive hover surface.
    pub surface_elevated: ColorRgba,
    /// Compact chip / segmented inactive track.
    pub surface_chip: ColorRgba,
    /// Subtle translucent overlay drawn over the hovered control.
    pub surface_hover_overlay: ColorRgba,

    // --- Outlines & hairlines ---
    /// Outer expanded silhouette hairline stroke.
    pub border_shell: ColorRgba,
    /// Resting card border (`None` = `0 dp` tonal elevation, `Some` = `1 dp` editorial hairline).
    pub border_card: Option<ColorRgba>,
    /// Stroke width in DIPs when `border_card` is `Some`.
    pub border_card_width_dp: f32,
    /// Decorative horizontal/vertical hairline divider.
    pub divider: ColorRgba,
    /// WCAG 1.4.11 (`>= 3:1`) stroke for focus rings, OFF switch tracks, and outlined buttons.
    pub outline_interactive: ColorRgba,

    // --- Typography colors ---
    pub text_primary: ColorRgba,
    pub text_muted: ColorRgba,
    pub text_dim: ColorRgba,

    // --- Primary / Secondary / Tertiary accents ---
    pub accent_primary: ColorRgba,
    pub on_accent_primary: ColorRgba,
    pub accent_primary_container: ColorRgba,
    pub on_accent_primary_container: ColorRgba,
    /// Primary accent lifted for readable small text on dark/tinted wells.
    pub accent_primary_text: ColorRgba,

    pub accent_secondary: ColorRgba,
    pub on_accent_secondary: ColorRgba,
    pub accent_secondary_container: ColorRgba,
    pub on_accent_secondary_container: ColorRgba,
    pub accent_secondary_text: ColorRgba,

    pub accent_tertiary: ColorRgba,
    pub accent_tertiary_text: ColorRgba,

    // --- Semantic status roles ---
    pub success: ColorRgba,
    pub on_success: ColorRgba,
    pub success_container: ColorRgba,
    pub on_success_container: ColorRgba,
    pub success_text: ColorRgba,

    pub warning: ColorRgba,
    pub on_warning: ColorRgba,
    pub warning_container: ColorRgba,
    pub on_warning_container: ColorRgba,

    pub error: ColorRgba,
    pub on_error: ColorRgba,
    pub error_container: ColorRgba,
    pub on_error_container: ColorRgba,
    pub error_text: ColorRgba,

    // --- Controls & data visualization ---
    pub switch_on_track: ColorRgba,
    pub switch_on_thumb: ColorRgba,
    pub switch_off_track: ColorRgba,
    pub switch_off_thumb: ColorRgba,
    pub switch_off_border: ColorRgba,

    pub chart_input: ColorRgba,
    pub chart_output: ColorRgba,
    pub chart_cache_read: ColorRgba,
    pub chart_cache_write: ColorRgba,
    pub chart_segment_radius_dp: f32,
    pub chart_segment_gap_dp: f32,

    /// Straight alpha (`0..=255`) for tinted Activity Feed tag backgrounds.
    pub feed_tag_alpha: u8,

    // --- Collapsed notch inner accents (P7) ---
    pub collapsed_accent: ColorRgba,
    pub collapsed_sleeping_dot: ColorRgba,
    pub collapsed_border: ColorRgba,

    // --- Font roles & Vietnamese headroom ---
    pub font_display: FontFamily,
    pub font_body: FontFamily,
    pub font_lyric_active: FontFamily,
    pub font_hero: FontFamily,
    pub font_mono: FontFamily,
    pub line_height_body: f32,
    pub line_height_display: f32,
    pub line_height_lyric_active: f32,
    /// Inactive lyric alpha for `distance == 1` from active line.
    pub lyric_alpha_near: f32,
    /// Inactive lyric alpha for `distance >= 2` from active line.
    pub lyric_alpha_far: f32,

    // --- Shape & chrome geometry ---
    pub radius_panel_dp: f32,
    pub radius_well_dp: f32,
    pub radius_card_dp: f32,
    pub radius_art_dp: f32,
    pub radius_button_dp: f32,
    pub radius_pill_button_dp: f32,
    pub radius_chip_dp: f32,
    pub radius_tag_dp: f32,
    pub radius_nav_capsule_dp: f32,
    pub radius_switch_track_dp: f32,
    pub radius_switch_thumb_dp: f32,
    pub tab_indicator: TabIndicatorStyle,
    pub switch_style: SwitchStyle,
    pub tab_active_weight: u16,
    pub tab_inactive_weight: u16,

    /// When `true`, `AutoSolar` sky uses warm dusk/studio palette anchors (explicit modes unchanged).
    pub use_warm_sky: bool,
}

/// Returns the static [`ThemeTokens`] sheet for the active [`DesignStyle`].
#[must_use]
pub const fn tokens_for(style: DesignStyle) -> &'static ThemeTokens {
    match style {
        DesignStyle::Google => &crate::theme_google::GOOGLE_TOKENS,
        DesignStyle::Anthropic => &crate::theme_anthropic::ANTHROPIC_TOKENS,
    }
}
