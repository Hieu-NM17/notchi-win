//! Pure-Rust scene-graph builder translating [`AppState`] into [`RenderScene`].
//!
//! Zero Win32/Direct2D calls: outputs canonical circular-`ArcTo` `NotchSilhouette`,
//! balanced `ClipPush`/`ClipPop` primitives, nearest-neighbor unrotated `SpriteBlit`s,
//! `HitTestFrame` zones mapped to [`UiAction`]s, and optimal `FrameDemand`.

use std::collections::BTreeMap;

use notchi_protocol::{
    truncate_grapheme_ellipsis, AgentProvider, ClipShape, ColorRgba, CursorKind, FitMode,
    FontFamily, FrameDemand, GradientStop, HitTestFrame, HitZone, HitZoneId, ImageBlit,
    LyricSource, MediaCommand, NotchSilhouette, NotchiState, Point, Rect, RenderScene,
    ScenePrimitive, SpriteBlit, SpriteSheetId, TextAlign, TextMeasurer, TextRun, Utf16Span,
    CLOSED_TOP_RADIUS_DP, MAX_SURFACE_HEIGHT_DP, MAX_SURFACE_WIDTH_DP, OPEN_BOTTOM_RADIUS_DP,
    OPEN_HIT_MARGIN_DP, OPEN_TOP_RADIUS_DP,
};

use crate::app_state::{
    ActiveTab, AppState, DesignStyle, OpenCodeModeOverride, SettingToggle, UiAction,
    CLOSED_NOTCH_HEIGHT_DP,
};
use crate::layout::{
    compute_closed_notch_layout, layout_lyrics_column_rows_themed, layout_media_artwork,
    ClosedNotchMode, EQ_WIDTH_DP,
};
use crate::sky::{
    compute_sky_palette_themed, layout_grass_blades, layout_mascot_lanes, ParentLaneInput, SkyMode,
    TerrainKind,
};
use crate::sprites::{
    fnv1a_64, snap_sprite_rect_dip, sprite_phase_offset_s, SpriteSheet, SpriteState, HUE_RAMPS,
    HUE_SLOT_COUNT,
};
use crate::state_machine::{ActivityKind, SleepRetirement};
use crate::theme::{tokens_for, SwitchStyle, TabIndicatorStyle, ThemeTokens};

/// Honest display label required by ADR-007 / Wave 3 brief for Antigravity usage.
pub const ANTIGRAVITY_USAGE_LABEL: &str = "Session / Tool Activity · Tokens N/A";

/// Shared top header bar height (`dp`) inside the expanded panel.
pub const EXPANDED_HEADER_H_DP: f32 = 36.0;

/// Minimum hit target height/width (`dp`) enforced across interactive controls.
pub const MIN_HIT_TARGET_DP: f32 = 24.0;

/// Result of building one frame: immutable [`RenderScene`] plus clickable action map.
#[derive(Clone, Debug)]
pub struct BuiltScene {
    pub scene: RenderScene,
    pub actions: BTreeMap<HitZoneId, UiAction>,
}

impl BuiltScene {
    /// Resolves a canvas click `(px, py)` directly to a [`UiAction`], if any.
    pub fn action_at(&self, px: f32, py: f32) -> Option<&UiAction> {
        match self.scene.hit_test.hit_test(px, py) {
            notchi_protocol::HitOutcome::Inside(id) => self.actions.get(&id),
            notchi_protocol::HitOutcome::Outside => None,
        }
    }
}

/// Deterministic pure-Rust [`TextMeasurer`] for Linux CI and headless tests.
///
/// Models realistic bold Vietnamese glyph widths (`~7.5 dp` avg @ `12.5 dp` em).
#[derive(Clone, Copy, Debug, Default)]
pub struct DeterministicTextMeasurer;

impl DeterministicTextMeasurer {
    fn char_width_dp(
        ch: char,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
    ) -> f32 {
        let base_factor = match font_family {
            FontFamily::UiMono => 0.60,
            FontFamily::UiSans | FontFamily::UiSansDisplay => {
                let scale = if font_family == FontFamily::UiSansDisplay {
                    1.03
                } else {
                    1.0
                };
                let raw = if matches!(
                    ch,
                    ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|'
                ) {
                    0.28
                } else if matches!(ch, 'm' | 'w' | 'M' | 'W') {
                    0.82
                } else {
                    0.56
                };
                raw * scale
            }
            FontFamily::UiSerif => {
                if matches!(
                    ch,
                    ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|'
                ) {
                    0.29
                } else if matches!(ch, 'm' | 'w' | 'M' | 'W') {
                    0.86
                } else {
                    0.57
                }
            }
        };
        let weight_boost = if font_weight >= 600 { 1.08 } else { 1.0 };
        font_size_dp * base_factor * weight_boost
    }
}

impl TextMeasurer for DeterministicTextMeasurer {
    fn measure_text_width(
        &self,
        _text_id: u64,
        text: &str,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
    ) -> f32 {
        text.chars()
            .map(|ch| Self::char_width_dp(ch, font_family, font_size_dp, font_weight))
            .sum()
    }

    fn measure_word_ranges(
        &self,
        _text_id: u64,
        text: &str,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
        ranges_u16: &[Utf16Span],
    ) -> Vec<(f32, f32)> {
        let mut prefix_widths = vec![0.0_f32];
        let mut acc = 0.0_f32;
        for ch in text.chars() {
            let w = Self::char_width_dp(ch, font_family, font_size_dp, font_weight);
            let units = ch.len_utf16();
            for u in 0..units {
                let frac = ((u + 1) as f32) / (units as f32);
                prefix_widths.push(acc + w * frac);
            }
            acc += w;
        }
        let max_u16 = prefix_widths.len().saturating_sub(1);
        ranges_u16
            .iter()
            .map(|span| {
                let start = (span.start as usize).min(max_u16);
                let end = (span.end() as usize).min(max_u16);
                let x0 = prefix_widths[start];
                let x1 = prefix_widths[end];
                (x0, (x1 - x0).max(0.0))
            })
            .collect()
    }
}

fn intersect_rect(a: Rect, b: Rect) -> Option<Rect> {
    let x0 = a.x.max(b.x);
    let y0 = a.y.max(b.y);
    let x1 = a.right().min(b.right());
    let y1 = a.bottom().min(b.bottom());
    if x1 > x0 && y1 > y0 {
        Some(Rect::new(x0, y0, x1 - x0, y1 - y0))
    } else {
        None
    }
}

fn clip_shape_bounds(shape: &ClipShape) -> Rect {
    match *shape {
        ClipShape::Rect(r) | ClipShape::RoundedRect { rect: r, .. } => r,
        ClipShape::Silhouette(sil) => {
            let ear = if sil.floating {
                0.0
            } else {
                sil.top_radius_dp.max(0.0)
            };
            let half_w = sil.width_dp.max(0.0) * 0.5 + ear;
            Rect::new(
                sil.center_x - half_w,
                0.0,
                half_w * 2.0,
                sil.height_dp.max(0.0),
            )
        }
    }
}

struct SceneEmitter {
    primitives: Vec<ScenePrimitive>,
    zones: Vec<HitZone>,
    actions: BTreeMap<HitZoneId, UiAction>,
    next_zone_id: u32,
    clip_depth: usize,
    clip_rect_stack: Vec<Rect>,
    hovered_zone: Option<u32>,
}

impl SceneEmitter {
    fn new(hovered_zone: Option<u32>) -> Self {
        Self {
            primitives: Vec::with_capacity(160),
            zones: Vec::with_capacity(64),
            actions: BTreeMap::new(),
            next_zone_id: 1,
            clip_depth: 0,
            clip_rect_stack: Vec::with_capacity(8),
            hovered_zone,
        }
    }

    fn push_clip(&mut self, shape: ClipShape) {
        let shape_bounds = clip_shape_bounds(&shape);
        let next_bounds = if let Some(&prev) = self.clip_rect_stack.last() {
            intersect_rect(prev, shape_bounds).unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0))
        } else {
            shape_bounds
        };
        self.clip_depth += 1;
        self.clip_rect_stack.push(next_bounds);
        self.primitives.push(ScenePrimitive::ClipPush(shape));
    }

    fn pop_clip(&mut self) {
        if self.clip_depth > 0 {
            self.clip_depth -= 1;
            let _ = self.clip_rect_stack.pop();
            self.primitives.push(ScenePrimitive::ClipPop);
        }
    }

    fn is_next_hovered(&self) -> bool {
        self.hovered_zone == Some(self.next_zone_id)
    }

    fn rrect(
        &mut self,
        rect: Rect,
        radius_dp: f32,
        fill: ColorRgba,
        border_color: Option<ColorRgba>,
        border_width_dp: f32,
    ) {
        self.primitives.push(ScenePrimitive::RoundedRect {
            rect,
            radius_dp,
            fill,
            border_color,
            border_width_dp,
        });
    }

    fn card(&mut self, rect: Rect, radius_dp: f32, fill: ColorRgba, tokens: &ThemeTokens) {
        self.rrect(
            rect,
            radius_dp,
            fill,
            tokens.border_card,
            if tokens.border_card.is_some() {
                tokens.border_card_width_dp
            } else {
                0.0
            },
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        key: &str,
        text: impl Into<String>,
        rect: Rect,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
        color: ColorRgba,
        align: TextAlign,
        ellipsis: bool,
    ) {
        let min_lh = if font_family == FontFamily::UiSerif {
            1.35
        } else {
            1.25
        };
        self.text_lh(
            key,
            text,
            rect,
            font_family,
            font_size_dp,
            font_weight,
            min_lh,
            color,
            align,
            ellipsis,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn text_lh(
        &mut self,
        key: &str,
        text: impl Into<String>,
        rect: Rect,
        font_family: FontFamily,
        font_size_dp: f32,
        font_weight: u16,
        line_height_mult: f32,
        color: ColorRgba,
        align: TextAlign,
        ellipsis: bool,
    ) {
        let s = text.into();
        let text_id = fnv1a_64(key.as_bytes()) ^ fnv1a_64(s.as_bytes());
        self.primitives.push(ScenePrimitive::TextRun(TextRun {
            text_id,
            text: s,
            rect,
            font_family,
            font_size_dp,
            font_weight,
            line_height_mult,
            color,
            align,
            ellipsis,
            highlight_span_utf16: None,
            highlight_color: None,
            highlight_progress: 0.0,
            scroll_offset_x_dp: 0.0,
        }));
    }

    fn zone(
        &mut self,
        rect: Rect,
        label: impl Into<String>,
        cursor: CursorKind,
        action: UiAction,
    ) -> Option<HitZoneId> {
        let clipped = if let Some(&viewport) = self.clip_rect_stack.last() {
            intersect_rect(rect, viewport)?
        } else if rect.is_empty() {
            return None;
        } else {
            rect
        };
        let id = HitZoneId(self.next_zone_id);
        self.next_zone_id = self.next_zone_id.saturating_add(1);
        self.zones.push(HitZone {
            id,
            rect: clipped,
            label: Some(label.into()),
            cursor,
        });
        self.actions.insert(id, action);
        Some(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        tokens: &ThemeTokens,
        rect: Rect,
        label: &str,
        fill: ColorRgba,
        border: Option<ColorRgba>,
        border_width_dp: f32,
        text_color: ColorRgba,
        font_size_dp: f32,
        radius_dp: f32,
        focused: bool,
        action: UiAction,
    ) {
        self.button_padded(
            tokens,
            rect,
            label,
            fill,
            border,
            border_width_dp,
            text_color,
            font_size_dp,
            radius_dp,
            focused,
            if rect.w <= 30.0 { 2.0 } else { 4.0 },
            if rect.w <= 30.0 { 2.0 } else { 4.0 },
            action,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn button_padded(
        &mut self,
        tokens: &ThemeTokens,
        rect: Rect,
        label: &str,
        fill: ColorRgba,
        border: Option<ColorRgba>,
        border_width_dp: f32,
        text_color: ColorRgba,
        font_size_dp: f32,
        radius_dp: f32,
        focused: bool,
        pad_left: f32,
        pad_right: f32,
        action: UiAction,
    ) {
        let hovered = self.is_next_hovered();
        let stroke = if focused {
            Some(tokens.outline_interactive)
        } else {
            border
        };
        let stroke_w = if focused {
            1.5
        } else if border.is_some() {
            border_width_dp
        } else {
            0.0
        };
        self.rrect(rect, radius_dp, fill, stroke, stroke_w);
        if hovered {
            self.rrect(rect, radius_dp, tokens.surface_hover_overlay, None, 0.0);
        }
        let line_h = font_size_dp * tokens.line_height_body;
        let text_y = rect.y + ((rect.h - line_h) * 0.5).max(0.0);
        let text_h = (rect.bottom() - text_y).clamp(0.0, line_h.min(rect.h));
        self.text_lh(
            label,
            label,
            Rect::new(
                rect.x + pad_left,
                text_y,
                (rect.w - pad_left - pad_right).max(0.0),
                text_h,
            ),
            tokens.font_body,
            font_size_dp,
            600,
            tokens.line_height_body,
            text_color,
            TextAlign::Center,
            true,
        );
        self.zone(rect, label, CursorKind::Pointer, action);
    }

    fn sprite(
        &mut self,
        sheet: SpriteSheet,
        state: NotchiState,
        frame_idx: u32,
        hue_slot: u8,
        dst: Rect,
        dpi_scale: f32,
    ) {
        let (nw, nh) = sheet.dimensions();
        let (sx, sy, sw, sh) = snap_sprite_rect_dip(dst.x, dst.y, dst.w, dst.h, nw, nh, dpi_scale);
        self.primitives.push(ScenePrimitive::SpriteBlit(SpriteBlit {
            sheet: SpriteSheetId::from(sheet),
            state,
            frame_idx,
            hue_slot: hue_slot % (HUE_SLOT_COUNT as u8),
            mirror_x: false,
            dest: Rect::new(sx, sy, sw, sh),
            opacity: 1.0,
        }));
    }

    fn usage_ring(
        &mut self,
        tokens: &ThemeTokens,
        center: Point,
        diameter_dp: f32,
        ratio: f32,
        critical: bool,
    ) {
        let r = diameter_dp * 0.5 - 1.5;
        let stroke = if critical { 2.0 } else { 2.8 };
        self.primitives.push(ScenePrimitive::CircleArc {
            center,
            radius_dp: r,
            start_angle_deg: -90.0,
            sweep_angle_deg: 360.0,
            stroke_width_dp: stroke,
            color: ColorRgba::new(255, 255, 255, 42),
        });
        let color = if critical {
            tokens.error_text
        } else if ratio >= 0.75 {
            tokens.warning
        } else {
            tokens.collapsed_accent
        };
        self.primitives.push(ScenePrimitive::CircleArc {
            center,
            radius_dp: r,
            start_angle_deg: -90.0,
            sweep_angle_deg: (ratio.clamp(0.0, 1.0) * 360.0).max(6.0),
            stroke_width_dp: stroke,
            color,
        });
    }

    fn drain_balanced_clips(&mut self) {
        while self.clip_depth > 0 {
            self.pop_clip();
        }
    }
}

/// Convenience wrapper returning only the [`RenderScene`].
pub fn build_scene(
    state: &AppState,
    measurer: &dyn TextMeasurer,
    mono_s: f64,
    local_hour: f32,
) -> RenderScene {
    build_scene_with_actions(state, measurer, mono_s, local_hour).scene
}

/// Builds the full [`RenderScene`] together with its interactive [`HitZoneId`] -> [`UiAction`] map.
pub fn build_scene_with_actions(
    state: &AppState,
    measurer: &dyn TextMeasurer,
    mono_s: f64,
    local_hour: f32,
) -> BuiltScene {
    let tokens = tokens_for(state.settings.design_style);
    let mut emit = SceneEmitter::new(state.hovered_zone);
    let center_x = MAX_SURFACE_WIDTH_DP * 0.5;
    let body_w = (state.springs.width.value as f32).clamp(120.0, 560.0);
    let body_h =
        (state.springs.height.value as f32).clamp(CLOSED_NOTCH_HEIGHT_DP, MAX_SURFACE_HEIGHT_DP);
    let silhouette = if state.expanded {
        NotchSilhouette {
            center_x,
            width_dp: body_w,
            height_dp: body_h,
            top_radius_dp: OPEN_TOP_RADIUS_DP,
            bottom_radius_dp: OPEN_BOTTOM_RADIUS_DP,
            floating: false,
        }
    } else {
        NotchSilhouette {
            center_x,
            width_dp: body_w,
            height_dp: CLOSED_NOTCH_HEIGHT_DP,
            top_radius_dp: CLOSED_TOP_RADIUS_DP,
            bottom_radius_dp: 12.0,
            floating: false,
        }
    };

    let has_alert = state.sm.any_waiting_permission();
    let alert_border = tokens.error.with_alpha(230);
    let (shell_fill, shell_border) = if state.expanded {
        (
            tokens.surface_shell,
            Some(if has_alert {
                alert_border
            } else {
                tokens.border_shell
            }),
        )
    } else {
        // P7: Collapsed 34 dp notch stays near-black OLED bezel-stealth.
        (
            tokens.surface_collapsed,
            if has_alert {
                Some(alert_border)
            } else if tokens.collapsed_border.a > 0 {
                Some(tokens.collapsed_border)
            } else {
                None
            },
        )
    };
    emit.primitives.push(ScenePrimitive::NotchSilhouetteFill {
        silhouette,
        fill: shell_fill,
        border_color: shell_border,
        border_width_dp: if shell_border.is_some() { 1.0 } else { 0.0 },
    });

    let mut mask_shapes = Vec::new();
    let left_x = center_x - body_w * 0.5;

    emit.push_clip(ClipShape::Silhouette(silhouette));
    if state.expanded {
        build_expanded_scene(
            &mut emit,
            tokens,
            state,
            measurer,
            left_x,
            body_w,
            body_h,
            mono_s,
            local_hour,
            &mut mask_shapes,
        );
    } else {
        build_closed_scene(&mut emit, tokens, state, measurer, center_x, mono_s);
    }
    emit.pop_clip();
    emit.drain_balanced_clips();

    let extra_margin_dip = if state.expanded {
        OPEN_HIT_MARGIN_DP
    } else {
        0.0
    };
    let shrink_immediate = state.shrink_immediate_pending;
    let active_cursor = state
        .hovered_zone
        .and_then(|zid| emit.zones.iter().find(|z| z.id.0 == zid))
        .map_or(CursorKind::Default, |z| z.cursor);

    let frame_demand = compute_frame_demand(state, mono_s);
    let scene = RenderScene {
        canvas_size_dp: (MAX_SURFACE_WIDTH_DP, MAX_SURFACE_HEIGHT_DP),
        primitives: emit.primitives,
        hit_test: HitTestFrame {
            silhouette,
            extra_margin_dip,
            mask_shapes,
            zones: emit.zones,
            shrink_immediate,
        },
        frame_demand,
        wants_keyboard_focus: state.wants_keyboard_focus && state.expanded,
        active_cursor,
    };

    BuiltScene {
        scene,
        actions: emit.actions,
    }
}

fn compute_frame_demand(state: &AppState, mono_s: f64) -> FrameDemand {
    let hook_busy = state.integrations.antigravity_busy.is_some()
        || state.integrations.opencode_busy.is_some()
        || state.status_toast.as_ref().is_some_and(|t| t.busy);
    let toast_wake = state
        .status_toast
        .as_ref()
        .filter(|t| !t.busy && t.until_mono_s.is_finite() && t.until_mono_s > mono_s)
        .map(|t| t.until_mono_s);

    if state.settings.reduced_motion {
        let lyric_wake = state
            .active_lyric
            .next_wakeup_s
            .filter(|&w| w.is_finite() && w > mono_s);
        let earliest = match (lyric_wake, toast_wake) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        if let Some(wake) = earliest {
            return FrameDemand::WakeAt { mono_s: wake };
        }
        return FrameDemand::Idle;
    }
    if state.springs.is_animating() || state.is_alert_preempt_active(mono_s) {
        return FrameDemand::Animate { fps: 60 };
    }
    if hook_busy {
        return FrameDemand::Animate { fps: 24 };
    }
    let playing = state.media.as_ref().is_some_and(|m| m.is_playing);
    if playing && state.active_lyric.word_span_utf16.is_some() && !state.active_lyric.is_buffering {
        return FrameDemand::Animate { fps: 30 };
    }
    if playing
        && !state.active_lyric.is_buffering
        && (state.settings.closed_lyrics_enabled || state.expanded)
    {
        // Line-synced idle power optimality: wake exactly at next lyric deadline when closed EQ is hidden or idle.
        if let Some(wake) = state.active_lyric.next_wakeup_s {
            if wake.is_finite()
                && wake > mono_s
                && state.expanded
                && state.active_tab == ActiveTab::Lyrics
            {
                let target = toast_wake.map_or(wake, |t| t.min(wake));
                return FrameDemand::WakeAt { mono_s: target };
            }
        }
        return FrameDemand::Animate { fps: 8 };
    }
    if !state.sm.sorted_surfaced_keys().is_empty() {
        return FrameDemand::Animate { fps: 4 };
    }
    let lyric_wake = state
        .active_lyric
        .next_wakeup_s
        .filter(|&w| w.is_finite() && w > mono_s);
    if let Some(wake) = match (lyric_wake, toast_wake) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    } {
        return FrameDemand::WakeAt { mono_s: wake };
    }
    FrameDemand::Idle
}

fn build_closed_scene(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    state: &AppState,
    measurer: &dyn TextMeasurer,
    center_x: f32,
    mono_s: f64,
) {
    let layout = compute_closed_notch_layout(state, mono_s);
    let body_w = layout.body_w_dp;
    let body_x = center_x - body_w * 0.5;
    let body_rect = Rect::new(body_x, 0.0, body_w, layout.height_dp);

    // Whole closed notch expands on click.
    emit.zone(
        body_rect,
        "notch.expand",
        CursorKind::Pointer,
        UiAction::Expand,
    );

    let mut x = body_x + 10.0;
    let surfaced = state.sm.sorted_surfaced_keys();

    // Subtle 2 dp art-color (or active-style accent) progress hairline along bottom edge.
    if let Some(ref media) = state.media {
        if media.is_playing && media.duration_s > 0.0 && layout.mode != ClosedNotchMode::IdleMinimal
        {
            let ratio = (media.position_s / media.duration_s).clamp(0.0, 1.0) as f32;
            let bar_col = state
                .active_lyric
                .metadata
                .art_color_rgb
                .map_or(tokens.collapsed_accent, |[r, g, b]| {
                    ColorRgba::new(r, g, b, 220)
                });
            emit.rrect(
                Rect::new(
                    body_x + 14.0,
                    layout.height_dp - 2.5,
                    (body_w - 28.0) * ratio,
                    2.0,
                ),
                1.0,
                bar_col,
                None,
                0.0,
            );
        }
    }

    if layout.mode == ClosedNotchMode::IdleMinimal {
        if let Some(toast) = state.active_status_toast(mono_s) {
            let dot_col = if toast.busy {
                tokens.warning
            } else if toast.ok {
                tokens.success
            } else {
                tokens.error
            };
            let pulse = if toast.busy {
                (((mono_s * 6.0).sin() * 0.5 + 0.5) * 140.0 + 115.0).round() as u8
            } else {
                255
            };
            emit.rrect(
                Rect::new(body_x + 12.0, 14.0, 6.0, 6.0),
                3.0,
                dot_col.with_alpha(pulse),
                None,
                0.0,
            );
            let rect = Rect::new(body_x + 24.0, 7.0, (body_w - 36.0).max(40.0), 20.0);
            emit.push_clip(ClipShape::Rect(rect));
            emit.text(
                "closed.toast",
                &toast.message,
                rect,
                tokens.font_body,
                11.0,
                600,
                if toast.ok {
                    tokens.text_primary
                } else {
                    tokens.error_text
                },
                TextAlign::Left,
                true,
            );
            emit.pop_clip();
            return;
        }
        emit.text(
            "closed.clock",
            &state.clock_label,
            Rect::new(body_x + 12.0, 7.0, (body_w - 40.0).max(20.0), 20.0),
            tokens.font_body,
            12.5,
            600,
            tokens.text_primary,
            TextAlign::Center,
            true,
        );
        // Subtle sleeping dot adopting active style inner accent (P7).
        emit.rrect(
            Rect::new(body_x + body_w - 22.0, 14.0, 6.0, 6.0),
            3.0,
            tokens.collapsed_sleeping_dot,
            None,
            0.0,
        );
        return;
    }

    // Left album thumbnail pill for LyricsOnly mode.
    if layout.mode == ClosedNotchMode::LyricsOnly {
        let thumb_rect = Rect::new(x, 7.0, 35.5, 20.0);
        if let Some(ref key) = state.media.as_ref().and_then(|m| m.art_image_key.clone()) {
            emit.primitives.push(ScenePrimitive::ImageBlit(ImageBlit {
                image_key: key.clone(),
                dest: thumb_rect,
                src_crop: None,
                fit: FitMode::Cover,
                corner_radius_dp: 4.0,
                rotation_deg: 0.0,
                opacity: 1.0,
            }));
        } else {
            emit.rrect(
                thumb_rect,
                4.0,
                tokens.surface_chip,
                Some(tokens.divider),
                1.0,
            );
            emit.text(
                "closed.thumb_note",
                "♪",
                thumb_rect,
                tokens.font_body,
                11.0,
                600,
                tokens.collapsed_accent,
                TextAlign::Center,
                false,
            );
        }
        x += 36.0 + 8.0;
    }

    // Active agent mascots (OrbitBot / TermMech) with subagent corner dot (0 horizontal bloat!).
    for (i, key) in surfaced.iter().take(layout.visible_mascots).enumerate() {
        if let Some(rec) = state.sm.sessions.get(key) {
            let sheet = rec.sprite_sheet();
            let sprite_state = SpriteState::from(rec.displayed_state);
            let phase = sprite_phase_offset_s(&rec.key.session_id, sheet, sprite_state);
            let frame_idx = if state.settings.reduced_motion {
                0
            } else {
                ((mono_s + phase) * sprite_state.fps() as f64) as u32
            };
            let dst = Rect::new(x, 5.0, 24.0, 24.0);
            emit.sprite(
                sheet,
                rec.displayed_state,
                frame_idx,
                rec.hue_slot,
                dst,
                state.dpi_scale,
            );

            let sub_cnt = rec.visible_subagent_count(mono_s);
            if sub_cnt > 0 || (layout.compact && surfaced.len() > 1 && i == 0) {
                let badge_num = if sub_cnt > 0 {
                    sub_cnt
                } else {
                    surfaced.len() - 1
                };
                let badge = Rect::new(x + 16.0, 20.0, 10.0, 10.0);
                emit.rrect(
                    badge,
                    5.0,
                    tokens.collapsed_accent,
                    Some(tokens.surface_collapsed),
                    1.0,
                );
                emit.text(
                    "closed.sub_badge",
                    format!("{badge_num}"),
                    Rect::new(badge.x, badge.y - 0.5, badge.w, badge.h),
                    tokens.font_body,
                    8.0,
                    700,
                    tokens.on_accent_primary,
                    TextAlign::Center,
                    true,
                );
            }
            x += 24.0
                + if i + 1 < layout.visible_mascots {
                    3.0
                } else {
                    0.0
                };
        }
    }

    // Alert `!` / `?` badge (NEVER hidden during AlertPreempt!; AA foreground on error/warning).
    if layout.show_alert_badge {
        if layout.visible_mascots > 0 {
            x += 4.0;
        }
        let is_perm = state.sm.any_waiting_permission();
        let badge_rect = Rect::new(x, 9.0, 16.0, 16.0);
        emit.rrect(
            badge_rect,
            8.0,
            if is_perm {
                tokens.error
            } else {
                tokens.warning
            },
            None,
            0.0,
        );
        emit.text(
            "closed.alert_bang",
            if is_perm { "!" } else { "?" },
            badge_rect,
            tokens.font_body,
            11.0,
            700,
            if is_perm {
                tokens.on_error
            } else {
                tokens.on_warning
            },
            TextAlign::Center,
            false,
        );
        x += 16.0;
    }

    // Center content: AlertPreempt banner, active hook toast, Live Lyric line, or Clock.
    let mid_x = x + 8.0;
    let right_reserved =
        10.0 + if layout.show_ring {
            layout.ring_diameter_dp + 6.0
        } else {
            0.0
        } + if layout.show_eq {
            EQ_WIDTH_DP + 8.0
        } else {
            0.0
        };
    let center_avail_w = (body_x + body_w - right_reserved - mid_x).max(0.0);

    if let Some(ref alert_text) = layout.alert_text {
        let rect = Rect::new(mid_x, 7.0, layout.lyric_box_w_dp.min(center_avail_w), 20.0);
        emit.push_clip(ClipShape::Rect(rect));
        emit.text(
            "closed.alert_text",
            alert_text,
            rect,
            tokens.font_body,
            12.0,
            600,
            tokens.on_error_container,
            TextAlign::Left,
            true,
        );
        emit.pop_clip();
    } else if let Some(toast) = state.active_status_toast(mono_s) {
        let rect = Rect::new(mid_x, 7.0, center_avail_w, 20.0);
        emit.push_clip(ClipShape::Rect(rect));
        emit.text(
            "closed.toast_active",
            &toast.message,
            rect,
            tokens.font_body,
            11.0,
            600,
            if toast.busy {
                tokens.warning
            } else if toast.ok {
                tokens.success_text
            } else {
                tokens.error_text
            },
            TextAlign::Left,
            true,
        );
        emit.pop_clip();
    } else if layout.show_lyrics {
        let box_w = layout.lyric_box_w_dp.min(center_avail_w);
        let lyric_rect = Rect::new(mid_x, 7.0, box_w, 20.0);
        let fallback_title = state
            .media
            .as_ref()
            .map(|m| format!("♪ {}", m.title))
            .unwrap_or_else(|| "♪".to_owned());
        let line_text = if state.active_lyric.is_instrumental_break
            || state.active_lyric.line_text.trim().is_empty()
        {
            fallback_title
        } else {
            state.active_lyric.line_text.clone()
        };
        let text_w =
            measurer.measure_text_width(0xC105_ED01, &line_text, tokens.font_body, 12.5, 600);
        let should_scroll = text_w > box_w && !state.settings.reduced_motion;
        let scroll_x = if should_scroll {
            if state.active_lyric.word_span_utf16.is_some() {
                state.springs.lyric_pan_x.value as f32
            } else {
                let overflow = text_w - box_w;
                let elapsed = (mono_s - state.active_lyric_line_changed_mono_s).max(0.0);
                if elapsed < 0.6 {
                    0.0
                } else {
                    (((elapsed - 0.6) * 28.0) as f32).min(overflow)
                }
            }
        } else {
            0.0
        };
        emit.push_clip(ClipShape::Rect(lyric_rect));
        emit.primitives.push(ScenePrimitive::TextRun(TextRun {
            text_id: fnv1a_64(line_text.as_bytes()),
            text: line_text,
            rect: lyric_rect,
            font_family: tokens.font_body,
            font_size_dp: 12.5,
            font_weight: 600,
            line_height_mult: 1.35,
            color: if state.active_lyric.is_buffering {
                tokens.text_muted
            } else {
                tokens.text_primary
            },
            align: if text_w <= box_w {
                TextAlign::Center
            } else {
                TextAlign::Left
            },
            ellipsis: text_w > box_w && state.settings.reduced_motion,
            highlight_span_utf16: if state.active_lyric.is_buffering {
                None
            } else {
                state.active_lyric.word_span_utf16
            },
            highlight_color: Some(tokens.collapsed_accent),
            highlight_progress: state.active_lyric.word_progress,
            scroll_offset_x_dp: scroll_x,
        }));
        emit.pop_clip();
    } else if layout.show_clock {
        emit.text(
            "closed.clock_agents",
            &state.clock_label,
            Rect::new(mid_x, 7.0, 44.0_f32.min(center_avail_w), 20.0),
            tokens.font_body,
            12.0,
            600,
            tokens.text_primary,
            TextAlign::Center,
            true,
        );
    }

    // Right edge items: Usage Ring and 5-bar Equalizer.
    let mut right_x = body_x + body_w - 10.0;
    if layout.show_ring {
        right_x -= layout.ring_diameter_dp;
        let ratio = state.collapsed_usage_ratio(state.now_epoch_ms);
        let crit = ratio >= 0.90;
        let center = Point::new(
            right_x + layout.ring_diameter_dp * 0.5,
            layout.height_dp * 0.5,
        );
        emit.usage_ring(tokens, center, layout.ring_diameter_dp, ratio, crit);
        right_x -= 6.0;
    }

    if layout.show_eq {
        right_x -= EQ_WIDTH_DP;
        draw_equalizer_bars(
            emit,
            tokens,
            right_x,
            layout.height_dp * 0.5,
            state.active_lyric.is_buffering,
            state.settings.reduced_motion,
            state
                .active_lyric
                .metadata
                .art_color_rgb
                .map_or(tokens.collapsed_accent, |[r, g, b]| {
                    ColorRgba::new(r, g, b, 255)
                }),
            mono_s,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_equalizer_bars(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    x0: f32,
    mid_y: f32,
    is_buffering: bool,
    reduced_motion: bool,
    color: ColorRgba,
    mono_s: f64,
) {
    for i in 0..5 {
        let bx = x0 + (i as f32) * 4.2;
        let h = if is_buffering || reduced_motion {
            2.5
        } else {
            let phase = (mono_s as f32) * (5.2 + i as f32 * 0.9) + i as f32 * 1.1;
            let wave = 0.5 + 0.5 * (phase.sin() * 0.65 + (phase * 1.7).cos() * 0.35);
            3.5 + wave * 11.5
        };
        emit.rrect(
            Rect::new(bx, mid_y - h * 0.5, 2.2, h),
            1.1,
            if is_buffering { tokens.text_dim } else { color },
            None,
            0.0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn build_expanded_scene(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    state: &AppState,
    measurer: &dyn TextMeasurer,
    left_x: f32,
    body_w: f32,
    body_h: f32,
    mono_s: f64,
    local_hour: f32,
    mask_shapes: &mut Vec<ClipShape>,
) {
    // Shared 36 dp top header bar.
    draw_expanded_header(emit, tokens, state, left_x, body_w);

    let content_y = EXPANDED_HEADER_H_DP + 4.0;
    let content_h = (body_h - content_y - 8.0).max(0.0);
    let content_rect = Rect::new(
        left_x + 16.0,
        content_y,
        (body_w - 32.0).max(0.0),
        content_h,
    );

    match state.active_tab {
        ActiveTab::Notchi => build_tab_notchi(
            emit,
            tokens,
            state,
            content_rect,
            mono_s,
            local_hour,
            mask_shapes,
        ),
        ActiveTab::Lyrics => build_tab_lyrics(emit, tokens, state, measurer, content_rect, mono_s),
        ActiveTab::Usage => build_tab_usage(emit, tokens, state, content_rect),
        ActiveTab::Settings => build_tab_settings(emit, tokens, state, content_rect),
    }
}

fn draw_expanded_header(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    state: &AppState,
    left_x: f32,
    body_w: f32,
) {
    let y = 6.0;
    let h = MIN_HIT_TARGET_DP; // 24.0 dp

    // Left controls: Pin (32..58) + Mute/Back (62..90).
    let pin_rect = Rect::new(left_x + 32.0, y, 26.0, h);
    emit.button(
        tokens,
        pin_rect,
        if state.pinned { "P*" } else { "P" },
        if state.pinned {
            tokens.accent_primary
        } else {
            tokens.surface_chip
        },
        tokens.border_card,
        tokens.border_card_width_dp,
        if state.pinned {
            tokens.on_accent_primary
        } else {
            tokens.text_primary
        },
        10.0,
        tokens.radius_button_dp,
        false,
        UiAction::TogglePin,
    );

    let second_left = Rect::new(left_x + 62.0, y, 28.0, h);
    if state.drilled_subagent.is_some() {
        emit.button(
            tokens,
            second_left,
            "←",
            tokens.surface_chip,
            tokens.border_card,
            tokens.border_card_width_dp,
            tokens.text_primary,
            11.0,
            tokens.radius_button_dp,
            false,
            UiAction::BackFromSubagent,
        );
    } else {
        emit.button(
            tokens,
            second_left,
            if state.settings.muted { "M×" } else { "♪" },
            if state.settings.muted {
                tokens.error_container
            } else {
                tokens.surface_chip
            },
            if state.settings.muted {
                Some(tokens.error)
            } else {
                tokens.border_card
            },
            1.0,
            if state.settings.muted {
                tokens.on_error_container
            } else {
                tokens.text_primary
            },
            10.5,
            tokens.radius_button_dp,
            false,
            UiAction::ToggleMute,
        );
    }

    // Center segmented tab bar: 244 dp centered at 118..362 on 480 dp (158..402 on 560 dp).
    let pill_w = 244.0_f32.min((body_w - 190.0).max(160.0));
    let pill_x = left_x + (body_w - pill_w) * 0.5;
    let pill_rect = Rect::new(pill_x, y, pill_w, h);
    emit.rrect(
        pill_rect,
        tokens.radius_nav_capsule_dp,
        tokens.surface_card,
        tokens.border_card,
        if tokens.border_card.is_some() {
            tokens.border_card_width_dp
        } else {
            0.0
        },
    );

    let tab_w = (pill_w - 6.0) / 4.0;
    let playing = state.media.as_ref().is_some_and(|m| m.is_playing);
    let unhealthy = !state.integrations.antigravity_health.is_healthy()
        || !state.integrations.opencode_health.is_healthy()
        || state.integrations.stale_antigravity_cli_warning;

    for tab in ActiveTab::ALL {
        let tx = pill_x + 3.0 + (tab.index() as f32) * tab_w;
        let t_rect = Rect::new(tx, y, tab_w, h); // Full 24 dp hit target height.
        let visual_rect = Rect::new(tx, y + 2.0, tab_w, h - 4.0);
        let active = state.active_tab == tab;
        let hovered = emit.is_next_hovered();

        match tokens.tab_indicator {
            TabIndicatorStyle::FilledPill => {
                if active {
                    emit.rrect(
                        visual_rect,
                        (visual_rect.h * 0.5).min(tokens.radius_nav_capsule_dp),
                        tokens.accent_primary_container,
                        None,
                        0.0,
                    );
                } else if hovered {
                    emit.rrect(
                        visual_rect,
                        (visual_rect.h * 0.5).min(tokens.radius_nav_capsule_dp),
                        tokens.surface_hover_overlay,
                        None,
                        0.0,
                    );
                }
            }
            TabIndicatorStyle::BottomUnderline => {
                if hovered && !active {
                    emit.rrect(
                        visual_rect,
                        tokens.radius_button_dp,
                        tokens.surface_hover_overlay,
                        None,
                        0.0,
                    );
                }
                if active {
                    // Crisp 2 dp terracotta underline (zero filled pill!).
                    emit.rrect(
                        Rect::new(t_rect.x + 8.0, t_rect.bottom() - 2.5, t_rect.w - 16.0, 2.0),
                        1.0,
                        tokens.accent_primary,
                        None,
                        0.0,
                    );
                }
            }
        }

        let label_col = if active {
            match tokens.tab_indicator {
                TabIndicatorStyle::FilledPill => tokens.on_accent_primary_container,
                TabIndicatorStyle::BottomUnderline => tokens.text_primary,
            }
        } else {
            tokens.text_muted
        };
        let label_y = match tokens.tab_indicator {
            TabIndicatorStyle::FilledPill => y + 5.0,
            TabIndicatorStyle::BottomUnderline => y + 4.0,
        };
        emit.text_lh(
            tab.label(),
            tab.label(),
            Rect::new(t_rect.x + 2.0, label_y, (t_rect.w - 4.0).max(0.0), 16.0),
            tokens.font_body,
            10.0,
            if active {
                tokens.tab_active_weight
            } else {
                tokens.tab_inactive_weight
            },
            tokens.line_height_body,
            label_col,
            TextAlign::Center,
            true,
        );
        emit.zone(
            t_rect,
            tab.label(),
            CursorKind::Pointer,
            UiAction::SwitchTab(tab),
        );

        // Status dot pinned strictly to top-right corner (`right-4, y+2`) — zero "Settings" overlap!
        let dot_color = match tab {
            ActiveTab::Notchi if state.sm.any_waiting_permission() => Some(tokens.error_text),
            ActiveTab::Notchi if state.sm.any_asking_question() => Some(tokens.warning),
            ActiveTab::Lyrics if playing => Some(tokens.accent_primary_text),
            ActiveTab::Settings if unhealthy => Some(tokens.warning),
            _ => None,
        };
        if let Some(dc) = dot_color {
            emit.rrect(
                Rect::new(t_rect.right() - 6.0, t_rect.y + 2.0, 4.0, 4.0),
                2.0,
                dc,
                None,
                0.0,
            );
        }
    }

    // Single whole-button 42x24 dp `G|A` cycle toggle (`x = 371..413` on 480 dp; 9 dp margins).
    let style_rect = Rect::new(left_x + body_w - 109.0, y, 42.0, h);
    let style_hovered = emit.is_next_hovered();
    let is_google = state.settings.design_style == DesignStyle::Google;
    let sw_r = tokens.radius_chip_dp.min(h * 0.5);
    emit.rrect(
        style_rect,
        sw_r,
        tokens.surface_card,
        Some(tokens.outline_interactive),
        1.0,
    );
    if style_hovered {
        emit.rrect(style_rect, sw_r, tokens.surface_hover_overlay, None, 0.0);
    }
    let active_half = if is_google {
        Rect::new(style_rect.x + 2.0, style_rect.y + 2.0, 19.0, h - 4.0)
    } else {
        Rect::new(style_rect.x + 21.0, style_rect.y + 2.0, 19.0, h - 4.0)
    };
    match tokens.tab_indicator {
        TabIndicatorStyle::FilledPill => {
            emit.rrect(
                active_half,
                (active_half.h * 0.5).min(sw_r),
                tokens.accent_primary_container,
                None,
                0.0,
            );
        }
        TabIndicatorStyle::BottomUnderline => {
            emit.rrect(
                active_half,
                tokens.radius_tag_dp,
                tokens.surface_elevated,
                None,
                0.0,
            );
            emit.rrect(
                Rect::new(
                    active_half.x + 3.0,
                    active_half.bottom() - 2.0,
                    active_half.w - 6.0,
                    2.0,
                ),
                1.0,
                tokens.accent_primary,
                None,
                0.0,
            );
        }
    }
    emit.text_lh(
        "header.style_g",
        "G",
        Rect::new(style_rect.x + 2.0, style_rect.y + 5.0, 19.0, 14.0),
        tokens.font_body,
        9.5,
        if is_google { 700 } else { 500 },
        tokens.line_height_body,
        if is_google {
            match tokens.tab_indicator {
                TabIndicatorStyle::FilledPill => tokens.on_accent_primary_container,
                TabIndicatorStyle::BottomUnderline => tokens.text_primary,
            }
        } else {
            tokens.text_dim
        },
        TextAlign::Center,
        false,
    );
    emit.text_lh(
        "header.style_a",
        "A",
        Rect::new(style_rect.x + 21.0, style_rect.y + 5.0, 19.0, 14.0),
        tokens.font_body,
        9.5,
        if !is_google { 700 } else { 500 },
        tokens.line_height_body,
        if !is_google {
            match tokens.tab_indicator {
                TabIndicatorStyle::FilledPill => tokens.on_accent_primary_container,
                TabIndicatorStyle::BottomUnderline => tokens.text_primary,
            }
        } else {
            tokens.text_dim
        },
        TextAlign::Center,
        false,
    );
    emit.zone(
        style_rect,
        "header.design_style_toggle",
        CursorKind::Pointer,
        UiAction::ToggleDesignStyle,
    );

    // Right close button (`422..448` on 480 dp).
    let close_rect = Rect::new(left_x + body_w - 58.0, y, 26.0, h);
    emit.button(
        tokens,
        close_rect,
        "×",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_primary,
        12.0,
        tokens.radius_button_dp,
        false,
        UiAction::Collapse,
    );
}

fn build_tab_notchi(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    state: &AppState,
    rect: Rect,
    mono_s: f64,
    local_hour: f32,
    mask_shapes: &mut Vec<ClipShape>,
) {
    // 1. Grass Island header (112 dp tall).
    let island_h = 112.0_f32.min(rect.h);
    let island_rect = Rect::new(rect.x, rect.y, rect.w, island_h);
    let sky = compute_sky_palette_themed(
        state.settings.sky_mode,
        state.settings.terrain,
        local_hour,
        mono_s,
        tokens.use_warm_sky,
    );
    emit.push_clip(ClipShape::RoundedRect {
        rect: island_rect,
        radius_dp: tokens.radius_card_dp,
    });
    emit.primitives.push(ScenePrimitive::LinearGradient {
        rect: island_rect,
        radius_dp: tokens.radius_card_dp,
        start: Point::new(island_rect.x, island_rect.y),
        end: Point::new(island_rect.x, island_rect.bottom()),
        stops: vec![
            GradientStop {
                offset: 0.0,
                color: ColorRgba::new(
                    (sky.top[0] * 255.0) as u8,
                    (sky.top[1] * 255.0) as u8,
                    (sky.top[2] * 255.0) as u8,
                    255,
                ),
            },
            GradientStop {
                offset: 0.78,
                color: ColorRgba::new(
                    (sky.horizon[0] * 255.0) as u8,
                    (sky.horizon[1] * 255.0) as u8,
                    (sky.horizon[2] * 255.0) as u8,
                    255,
                ),
            },
            GradientStop {
                offset: 1.0,
                color: ColorRgba::new(
                    (sky.horizon[0] * 200.0) as u8,
                    (sky.horizon[1] * 200.0) as u8,
                    (sky.horizon[2] * 200.0) as u8,
                    255,
                ),
            },
        ],
    });

    if sky.show_stars {
        for i in 0..8 {
            let sx = island_rect.x + 24.0 + (i as f32) * 54.0;
            let sy = island_rect.y + 10.0 + ((i * 19) % 28) as f32;
            emit.rrect(
                Rect::new(sx, sy, 2.0, 2.0),
                1.0,
                ColorRgba::new(255, 255, 255, (sky.star_alpha * 220.0) as u8),
                None,
                0.0,
            );
        }
    }
    if sky.show_moon {
        emit.rrect(
            Rect::new(island_rect.right() - 40.0, island_rect.y + 12.0, 14.0, 14.0),
            7.0,
            tokens.text_primary.with_alpha(235),
            None,
            0.0,
        );
    }

    // Terrain ground strip (28 dp tall).
    let ground_y = island_rect.bottom() - 28.0;
    let ground_base = ColorRgba::new(
        (sky.ground_base[0] * 255.0) as u8,
        (sky.ground_base[1] * 255.0) as u8,
        (sky.ground_base[2] * 255.0) as u8,
        255,
    );
    let ground_edge = ColorRgba::new(
        (sky.ground_edge[0] * 255.0) as u8,
        (sky.ground_edge[1] * 255.0) as u8,
        (sky.ground_edge[2] * 255.0) as u8,
        255,
    );
    emit.rrect(
        Rect::new(island_rect.x, ground_y, island_rect.w, 28.0),
        0.0,
        ground_base,
        None,
        0.0,
    );
    emit.rrect(
        Rect::new(island_rect.x, ground_y, island_rect.w, 4.0),
        0.0,
        ground_edge,
        None,
        0.0,
    );

    if state.settings.terrain == TerrainKind::Grassland {
        for blade in layout_grass_blades(
            island_rect.x,
            ground_y,
            island_rect.w,
            mono_s,
            state.settings.reduced_motion,
        ) {
            emit.rrect(
                Rect::new(
                    blade.base_x_dp + blade.tip_dx_px as f32,
                    blade.base_y_dp - blade.height_dp,
                    2.0,
                    blade.height_dp,
                ),
                0.0,
                ground_edge,
                None,
                0.0,
            );
            if blade.has_flower {
                emit.rrect(
                    Rect::new(
                        blade.base_x_dp + blade.tip_dx_px as f32,
                        blade.base_y_dp - blade.height_dp - 2.0,
                        2.0,
                        2.0,
                    ),
                    1.0,
                    tokens.warning,
                    None,
                    0.0,
                );
            }
        }
    }

    // Mascot lanes with parent + mini-subagents.
    let surfaced = state.sm.sorted_surfaced_keys();
    let lane_inputs: Vec<ParentLaneInput> = surfaced
        .iter()
        .filter_map(|k| state.sm.sessions.get(k))
        .map(|s| ParentLaneInput {
            session_key: s.key.stable_id(),
            subagent_count: s.visible_subagent_count(mono_s),
        })
        .collect();
    let (lanes, overflow_parents) = layout_mascot_lanes(
        island_rect.x,
        island_rect.y,
        island_rect.w,
        island_h,
        &lane_inputs,
    );

    for (idx, lane) in lanes.iter().enumerate() {
        let Some(key) = surfaced.get(idx) else {
            continue;
        };
        let Some(rec) = state.sm.sessions.get(key) else {
            continue;
        };
        let hop_y = if state.sm.selected_session.as_ref() == Some(key) {
            state.springs.mascot_hop.value as f32
        } else {
            0.0
        };
        let sheet = rec.sprite_sheet();
        let sprite_state = SpriteState::from(rec.displayed_state);
        let phase = sprite_phase_offset_s(&rec.key.session_id, sheet, sprite_state);
        let frame_idx = if state.settings.reduced_motion {
            0
        } else {
            ((mono_s + phase) * sprite_state.fps() as f64) as u32
        };
        let dst = Rect::new(lane.x, lane.y + hop_y, lane.size, lane.size);
        emit.sprite(
            sheet,
            rec.displayed_state,
            frame_idx,
            rec.hue_slot,
            dst,
            state.dpi_scale,
        );
        emit.zone(
            dst,
            format!("island.session.{idx}"),
            CursorKind::Pointer,
            UiAction::SelectSession(key.clone()),
        );

        // Status bubble pill above selected mascot.
        if state.sm.selected_session.as_ref() == Some(key) {
            let bubble = Rect::new(
                lane.bubble_anchor_x - 38.0,
                (lane.bubble_anchor_y - 18.0).max(island_rect.y + 4.0),
                76.0,
                16.0,
            );
            emit.rrect(
                bubble,
                tokens.radius_tag_dp.min(8.0),
                tokens.surface_card,
                Some(tokens.divider),
                1.0,
            );
            emit.text(
                "island.bubble",
                rec.displayed_state.as_str(),
                Rect::new(bubble.x + 2.0, bubble.y + 1.0, bubble.w - 4.0, bubble.h),
                tokens.font_body,
                9.0,
                600,
                tokens.text_primary,
                TextAlign::Center,
                true,
            );
        }

        // Mini-subagents!
        let mini_sheet = sheet.mini();
        for mini in &lane.minis {
            let mdst = Rect::new(mini.x, mini.y, mini.size, mini.size);
            emit.sprite(
                mini_sheet,
                NotchiState::Working,
                frame_idx,
                rec.hue_slot,
                mdst,
                state.dpi_scale,
            );
        }
        if lane.overflow_minis > 0 {
            let pill = Rect::new(lane.x + lane.size - 16.0, lane.y + 2.0, 20.0, 14.0);
            emit.rrect(pill, tokens.radius_tag_dp, tokens.surface_chip, None, 0.0);
            emit.text(
                "island.mini_overflow",
                format!("+{}", lane.overflow_minis),
                pill,
                tokens.font_body,
                9.0,
                700,
                tokens.text_primary,
                TextAlign::Center,
                false,
            );
        }
    }

    if overflow_parents > 0 {
        let badge = Rect::new(island_rect.right() - 34.0, island_rect.y + 8.0, 26.0, 16.0);
        emit.rrect(
            badge,
            tokens.radius_tag_dp,
            tokens.surface_chip,
            Some(tokens.divider),
            1.0,
        );
        emit.text(
            "island.parent_overflow",
            format!("+{overflow_parents}"),
            badge,
            tokens.font_body,
            10.0,
            700,
            tokens.text_primary,
            TextAlign::Center,
            false,
        );
    }

    // Island-only toggle chevron (>= 24x24 dp hit target!).
    let chev = Rect::new(
        island_rect.right() - 28.0,
        island_rect.bottom() - 26.0,
        MIN_HIT_TARGET_DP,
        MIN_HIT_TARGET_DP,
    );
    emit.button(
        tokens,
        chev,
        if state.island_only { "▼" } else { "▲" },
        tokens.surface_shell.with_alpha(200),
        Some(tokens.divider),
        1.0,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::ToggleIslandOnly,
    );

    emit.pop_clip();

    if state.island_only {
        return;
    }

    let mut y = island_rect.bottom() + 8.0;

    // 2. Session switcher strip (when >= 2 active sessions).
    if surfaced.len() >= 2 {
        let mut sx = rect.x;
        for (i, key) in surfaced.iter().take(4).enumerate() {
            if let Some(rec) = state.sm.sessions.get(key) {
                let chip_w = 108.0_f32.min((rect.w - 12.0) / 4.0);
                let active = state.sm.selected_session.as_ref() == Some(key);
                let prov_tag = match rec.key.provider {
                    AgentProvider::Antigravity => "AG",
                    AgentProvider::OpenCode => "OC",
                };
                let chip = Rect::new(sx, y, chip_w, MIN_HIT_TARGET_DP);
                emit.button_padded(
                    tokens,
                    chip,
                    &format!("{prov_tag} · {}", rec.workspace_label),
                    if active {
                        tokens.accent_primary_container
                    } else {
                        tokens.surface_chip
                    },
                    if active {
                        Some(tokens.accent_primary)
                    } else {
                        tokens.border_card
                    },
                    1.0,
                    if active {
                        tokens.on_accent_primary_container
                    } else {
                        tokens.text_primary
                    },
                    10.0,
                    tokens.radius_chip_dp.min(chip.h * 0.5),
                    false,
                    16.0,
                    4.0,
                    UiAction::SelectSession(key.clone()),
                );
                let dot_rgba = HUE_RAMPS[(rec.hue_slot as usize) % HUE_SLOT_COUNT][1];
                emit.rrect(
                    Rect::new(chip.x + 6.0, chip.y + 9.0, 6.0, 6.0),
                    3.0,
                    ColorRgba::new(dot_rgba[0], dot_rgba[1], dot_rgba[2], 255),
                    None,
                    0.0,
                );
                sx += chip_w + 4.0;
                if i == 3 {
                    break;
                }
            }
        }
        y += 30.0;
    }

    // 3. Active session header + Jump to Window (color popover deferred to topmost z-order!).
    let mut deferred_color_popover: Option<(Rect, notchi_protocol::ProviderSessionKey)> = None;
    if let Some(rec) = state.sm.active_session() {
        let dot_rgba = HUE_RAMPS[(rec.hue_slot as usize) % HUE_SLOT_COUNT][1];
        let dot_hit = Rect::new(rect.x, y, MIN_HIT_TARGET_DP, MIN_HIT_TARGET_DP);
        let dot_hovered = emit.is_next_hovered();
        if dot_hovered {
            emit.rrect(
                dot_hit,
                tokens.radius_button_dp,
                tokens.surface_hover_overlay,
                None,
                0.0,
            );
        }
        let dot_visual = Rect::new(dot_hit.x + 5.0, dot_hit.y + 5.0, 14.0, 14.0);
        emit.rrect(
            dot_visual,
            7.0,
            ColorRgba::new(dot_rgba[0], dot_rgba[1], dot_rgba[2], 255),
            Some(tokens.text_primary),
            1.0,
        );
        emit.zone(
            dot_hit,
            "session.color_dot",
            CursorKind::Pointer,
            UiAction::ToggleColorPopover,
        );

        let branch = rec.git_branch.as_deref().unwrap_or("main");
        let jump_rect = Rect::new(rect.right() - 104.0, y, 104.0, MIN_HIT_TARGET_DP);
        emit.text(
            "session.title",
            format!(
                "{}  ·  {}  ({})",
                rec.key.provider.display_name(),
                rec.workspace_label,
                branch
            ),
            Rect::new(
                rect.x + 28.0,
                y + 4.0,
                (jump_rect.x - (rect.x + 28.0) - 8.0).max(0.0),
                20.0,
            ),
            tokens.font_display,
            12.0,
            700,
            tokens.text_primary,
            TextAlign::Left,
            true,
        );
        emit.button(
            tokens,
            jump_rect,
            "Jump to Window",
            tokens.surface_card,
            tokens.border_card,
            tokens.border_card_width_dp,
            tokens.text_primary,
            10.0,
            tokens.radius_button_dp,
            false,
            UiAction::JumpToWindow(rec.key.clone()),
        );

        if state.color_popover_open {
            deferred_color_popover =
                Some((Rect::new(rect.x, y + 26.0, 152.0, 32.0), rec.key.clone()));
        }
        y += 30.0;

        // Permission / Question / Soft LongWaitHint banner.
        if rec.derived_state == NotchiState::WaitingPermission {
            let stale = rec.is_permission_stale(mono_s);
            let banner = Rect::new(rect.x, y, rect.w, 40.0);
            emit.rrect(
                banner,
                tokens.radius_well_dp.min(10.0),
                tokens.error_container,
                Some(tokens.error),
                1.0,
            );
            let msg = rec.active_alert_summary().unwrap_or("Permission required");
            let label = if stale {
                format!("Stale (30m+): {msg}")
            } else {
                format!("Waiting permission: {msg}")
            };
            let dismiss_x = banner.right() - 74.0;
            emit.text(
                "notchi.perm_banner",
                truncate_grapheme_ellipsis(&label, 42),
                Rect::new(
                    banner.x + 10.0,
                    banner.y + 11.0,
                    (dismiss_x - (banner.x + 10.0) - 8.0).max(0.0),
                    20.0,
                ),
                tokens.font_body,
                11.0,
                600,
                tokens.on_error_container,
                TextAlign::Left,
                true,
            );
            emit.button(
                tokens,
                Rect::new(dismiss_x, banner.y + 8.0, 64.0, MIN_HIT_TARGET_DP),
                "Dismiss",
                tokens.error,
                None,
                0.0,
                tokens.on_error,
                10.0,
                tokens.radius_button_dp,
                false,
                UiAction::DismissPermission(rec.key.clone()),
            );
            y += 46.0;
        } else if rec.long_wait_hint {
            let hint = Rect::new(rect.x, y, rect.w, 26.0);
            emit.rrect(
                hint,
                tokens.radius_tag_dp.max(6.0),
                tokens.warning_container,
                Some(tokens.warning),
                1.0,
            );
            emit.text(
                "notchi.long_wait",
                "Long wait (>15 s) — check terminal/IDE",
                Rect::new(hint.x + 8.0, hint.y + 4.0, (hint.w - 16.0).max(0.0), 18.0),
                tokens.font_body,
                10.5,
                500,
                tokens.on_warning_container,
                TextAlign::Left,
                true,
            );
            y += 32.0;
        }

        // 4. Scrollable live Activity Feed (single well, zero card-in-card).
        let footer_h = MIN_HIT_TARGET_DP;
        let feed_h = (rect.bottom() - y - footer_h - 6.0).max(40.0);
        let feed_rect = Rect::new(rect.x, y, rect.w, feed_h);
        emit.card(
            feed_rect,
            tokens.radius_well_dp,
            tokens.surface_well,
            tokens,
        );
        emit.push_clip(ClipShape::RoundedRect {
            rect: feed_rect,
            radius_dp: tokens.radius_well_dp,
        });

        let total_rows = rec.activity.len().min(12);
        let max_scroll = ((total_rows as f32) * 24.0 + 12.0 - feed_rect.h).max(0.0);
        let scroll_dp = state.feed_scroll_dp.clamp(0.0, max_scroll);
        let mut row_y = feed_rect.y + 6.0 - scroll_dp;
        for (idx, entry) in rec.activity.iter().rev().take(12).enumerate() {
            if row_y > feed_rect.bottom() {
                break;
            }
            let (tag, col) = match &entry.kind {
                ActivityKind::Prompt => ("YOU", tokens.accent_primary_text),
                ActivityKind::Tool { name, failed, .. } => (
                    name.as_str(),
                    if *failed {
                        tokens.error_text
                    } else {
                        tokens.success_text
                    },
                ),
                ActivityKind::AssistantReply => ("BOT", tokens.accent_tertiary_text),
                ActivityKind::Subagent { role, .. } => {
                    (role.as_str(), tokens.accent_secondary_text)
                }
                ActivityKind::PermissionAlert { .. } => ("PERM", tokens.error_text),
                ActivityKind::QuestionPrompt { .. } => ("ASK", tokens.warning),
                ActivityKind::Error => ("ERR", tokens.error_text),
            };
            let row = Rect::new(
                feed_rect.x + 8.0,
                row_y,
                (feed_rect.w - 20.0).max(0.0),
                24.0,
            );
            if idx > 0 && tokens.border_card.is_some() {
                emit.rrect(
                    Rect::new(row.x, row.y, row.w, 1.0),
                    0.0,
                    tokens.divider,
                    None,
                    0.0,
                );
            }
            let badge_r = Rect::new(row.x, row.y + 4.0, 48.0, 16.0);
            emit.rrect(
                badge_r,
                tokens.radius_tag_dp,
                col.with_alpha(tokens.feed_tag_alpha),
                None,
                0.0,
            );
            emit.text(
                "feed.tag",
                tag,
                Rect::new(badge_r.x + 2.0, badge_r.y + 1.0, badge_r.w - 4.0, 16.0),
                tokens.font_mono,
                9.5,
                600,
                col,
                TextAlign::Center,
                true,
            );
            emit.text(
                "feed.summary",
                &entry.summary,
                Rect::new(row.x + 56.0, row.y + 3.0, (row.w - 58.0).max(0.0), 18.0),
                tokens.font_body,
                11.0,
                400,
                tokens.text_primary,
                TextAlign::Left,
                true,
            );
            if let ActivityKind::Subagent {
                ref subagent_id, ..
            } = entry.kind
            {
                emit.zone(
                    row,
                    format!("feed.subagent.{subagent_id}"),
                    CursorKind::Pointer,
                    UiAction::DrillSubagent(subagent_id.clone()),
                );
            }
            row_y += 24.0;
        }
        if rec.activity.is_empty() {
            emit.text(
                "feed.empty",
                "Waiting for agent activity…",
                feed_rect,
                tokens.font_body,
                11.5,
                400,
                tokens.text_dim,
                TextAlign::Center,
                true,
            );
        }
        if max_scroll > 0.5 {
            let track_h = (feed_rect.h - 12.0).max(16.0);
            let thumb_h = ((feed_rect.h / (feed_rect.h + max_scroll)) * track_h).max(18.0);
            let thumb_y = feed_rect.y + 6.0 + (scroll_dp / max_scroll) * (track_h - thumb_h);
            emit.rrect(
                Rect::new(feed_rect.right() - 6.0, thumb_y, 3.0, thumb_h),
                1.5,
                tokens.outline_interactive,
                None,
                0.0,
            );
        }
        emit.pop_clip();
    } else {
        let empty = Rect::new(rect.x, y + 12.0, rect.w, 84.0);
        emit.card(empty, tokens.radius_card_dp, tokens.surface_well, tokens);
        emit.text(
            "notchi.no_sessions",
            "No active Antigravity or OpenCode sessions yet",
            empty,
            tokens.font_display,
            12.5,
            500,
            tokens.text_muted,
            TextAlign::Center,
            true,
        );
    }

    // 5. Mini usage footer (>= 24 dp tall).
    let footer = Rect::new(
        rect.x,
        rect.bottom() - MIN_HIT_TARGET_DP,
        rect.w,
        MIN_HIT_TARGET_DP,
    );
    let today_rollup = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        notchi_protocol::CostWindow::Today,
        state.now_epoch_ms,
        None,
        None,
    );
    let ag_today = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        notchi_protocol::CostWindow::Today,
        state.now_epoch_ms,
        Some(AgentProvider::Antigravity),
        None,
    );
    let oc_today = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        notchi_protocol::CostWindow::Today,
        state.now_epoch_ms,
        Some(AgentProvider::OpenCode),
        None,
    );
    let ag_usd = (!ag_today.activity_only)
        .then_some(ag_today.total_cost_usd)
        .flatten();
    let oc_usd = (!oc_today.activity_only && oc_today.record_count > 0)
        .then_some(oc_today.total_cost_usd)
        .flatten();
    let footer_txt = if !today_rollup.activity_only {
        let tok = fmt_compact_tokens(today_rollup.total_tokens());
        match (ag_usd, oc_usd) {
            (Some(a), Some(o)) => {
                let total = today_rollup.total_cost_usd.unwrap_or(a + o);
                format!("Today · Total ${total:.2} (AG ${a:.2} · OC ${o:.2}) · {tok} tok")
            }
            (Some(a), None) => format!("Today · Antigravity ${a:.2} · {tok} tok"),
            (None, Some(o)) => format!("Today · OpenCode ${o:.2} · {tok} tok"),
            (None, None) => format!("Today · {tok} tok"),
        }
    } else if today_rollup.total_tool_calls > 0 {
        format!(
            "Today · {} tool calls · Tokens N/A",
            today_rollup.total_tool_calls
        )
    } else {
        "Today · No usage recorded yet".to_owned()
    };
    emit.button(
        tokens,
        footer,
        &footer_txt,
        tokens.surface_card,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_muted,
        10.5,
        tokens.radius_button_dp,
        false,
        UiAction::SwitchTab(ActiveTab::Usage),
    );

    // Topmost overlay layer: color swatch popover never occluded by banner/feed.
    if let Some((pop, key)) = deferred_color_popover {
        mask_shapes.push(ClipShape::RoundedRect {
            rect: pop,
            radius_dp: tokens.radius_well_dp.min(10.0),
        });
        emit.rrect(
            pop,
            tokens.radius_well_dp.min(10.0),
            tokens.surface_elevated,
            Some(tokens.outline_interactive),
            1.0,
        );
        for (slot, ramp) in HUE_RAMPS.iter().enumerate() {
            let c = ramp[1];
            let sw_hit = Rect::new(
                pop.x + 4.0 + (slot as f32) * 24.0,
                pop.y + 4.0,
                MIN_HIT_TARGET_DP,
                MIN_HIT_TARGET_DP,
            );
            let sw_vis = Rect::new(sw_hit.x + 5.0, sw_hit.y + 5.0, 14.0, 14.0);
            emit.rrect(
                sw_vis,
                7.0,
                ColorRgba::new(c[0], c[1], c[2], 255),
                None,
                0.0,
            );
            emit.zone(
                sw_hit,
                format!("swatch.{slot}"),
                CursorKind::Pointer,
                UiAction::SetSessionColor {
                    key: key.clone(),
                    hue_slot: slot as u8,
                },
            );
        }
    }
}

fn build_tab_lyrics(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    state: &AppState,
    measurer: &dyn TextMeasurer,
    rect: Rect,
    _mono_s: f64,
) {
    let left_w = 252.0_f32;
    let divider_x = rect.x + left_w + 8.0;
    let right_x = divider_x + 12.0;
    let right_w = (rect.right() - right_x).max(160.0);

    // Subtle left pane well (borderless tonal in Google M3, hairline in Anthropic).
    let left_well = Rect::new(rect.x - 4.0, rect.y, left_w + 8.0, rect.h);
    emit.card(
        left_well,
        tokens.radius_well_dp,
        tokens.surface_well,
        tokens,
    );

    // Left Pane: 16:9 MV vs 1:1 album art detection.
    let is_wide = state.active_lyric.metadata.is_wide_art;
    let (art_rect, fit_mode, src_crop) =
        layout_media_artwork(is_wide, rect.x + 2.0, rect.y + 6.0, left_w - 4.0);
    if let Some(ref key) = state.media.as_ref().and_then(|m| m.art_image_key.clone()) {
        emit.primitives.push(ScenePrimitive::ImageBlit(ImageBlit {
            image_key: key.clone(),
            dest: art_rect,
            src_crop,
            fit: fit_mode,
            corner_radius_dp: tokens.radius_art_dp,
            rotation_deg: 0.0,
            opacity: 1.0,
        }));
    } else {
        emit.rrect(
            art_rect,
            tokens.radius_art_dp,
            tokens.surface_card,
            Some(tokens.divider),
            1.0,
        );
        emit.text(
            "lyrics.art_placeholder",
            if is_wide { "16:9 MV" } else { "1:1 ART" },
            art_rect,
            tokens.font_mono,
            10.5,
            600,
            tokens.text_dim,
            TextAlign::Center,
            false,
        );
    }

    let (title_rect, artist_rect, badges_y) = if is_wide {
        (
            Rect::new(rect.x + 2.0, art_rect.bottom() + 6.0, left_w - 4.0, 24.0),
            Rect::new(rect.x + 2.0, art_rect.bottom() + 30.0, left_w - 4.0, 18.0),
            art_rect.bottom() + 52.0,
        )
    } else {
        let tx = art_rect.right() + 10.0;
        let tw = (left_w - 102.0).max(80.0);
        (
            Rect::new(tx, rect.y + 18.0, tw, 26.0),
            Rect::new(tx, rect.y + 46.0, tw, 20.0),
            art_rect.bottom() + 12.0,
        )
    };
    let title = state
        .media
        .as_ref()
        .map_or("Nothing playing", |m| m.title.as_str());
    let artist = state
        .media
        .as_ref()
        .map_or("Open YouTube or media app", |m| m.artist.as_str());
    emit.text_lh(
        "lyrics.title",
        title,
        title_rect,
        tokens.font_display,
        14.5,
        700,
        tokens.line_height_display,
        tokens.text_primary,
        TextAlign::Left,
        true,
    );
    emit.text_lh(
        "lyrics.artist",
        artist,
        artist_rect,
        tokens.font_body,
        11.5,
        400,
        tokens.line_height_body,
        tokens.text_muted,
        TextAlign::Left,
        true,
    );

    // Badges row: Source badge + conditional MV +Xs SponsorBlock badge (HIDDEN when 0.0!).
    let mut bx = rect.x + 2.0;
    let src_label = match state.active_lyric.metadata.source {
        LyricSource::YouTubeCaptions => "YT Captions",
        other => other.badge_label(),
    };
    let src_rect = Rect::new(bx, badges_y, 78.0, 24.0);
    emit.rrect(
        src_rect,
        tokens.radius_tag_dp,
        tokens.surface_chip,
        Some(tokens.divider),
        1.0,
    );
    emit.text_lh(
        "lyrics.source_badge",
        src_label,
        Rect::new(src_rect.x + 2.0, src_rect.y + 5.0, src_rect.w - 4.0, 16.0),
        tokens.font_mono,
        9.5,
        600,
        tokens.line_height_body,
        tokens.accent_secondary_text,
        TextAlign::Center,
        false,
    );
    bx += 84.0;

    if state.show_mv_badge() {
        let mv_s = state.active_lyric.metadata.offtopic_total_s;
        let mv_label = format!("MV +{mv_s:.1}s");
        let mv_rect = Rect::new(bx, badges_y, 76.0, MIN_HIT_TARGET_DP);
        emit.button(
            tokens,
            mv_rect,
            &mv_label,
            tokens.success_container,
            Some(tokens.success),
            1.0,
            tokens.success_text,
            9.5,
            tokens.radius_chip_dp.min(mv_rect.h * 0.5),
            false,
            UiAction::ToggleSponsorBlockBypass,
        );
    }

    // Seekable progress bar (>= 24 dp hit height centered on 4 dp track).
    let prog_y = badges_y + 34.0;
    let dur = state.media.as_ref().map_or(0.0, |m| m.duration_s);
    let pos = state.media.as_ref().map_or(0.0, |m| m.position_s);
    let ratio = if dur > 0.0 {
        (pos / dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let bar_w = left_w - 4.0;
    let track_rect = Rect::new(rect.x + 2.0, prog_y, bar_w, 4.0);
    emit.rrect(track_rect, 2.0, tokens.surface_chip, None, 0.0);
    emit.rrect(
        Rect::new(track_rect.x, prog_y, bar_w * ratio, 4.0),
        2.0,
        tokens.accent_primary,
        None,
        0.0,
    );
    emit.zone(
        Rect::new(track_rect.x, prog_y - 10.0, bar_w, MIN_HIT_TARGET_DP),
        "lyrics.seek_bar",
        CursorKind::ResizeHorizontal,
        UiAction::SeekSeconds((dur * 0.5).max(0.0)),
    );
    emit.text_lh(
        "lyrics.pos_time",
        fmt_mmss(pos),
        Rect::new(track_rect.x, prog_y + 7.0, 56.0, 16.0),
        tokens.font_mono,
        10.0,
        500,
        tokens.line_height_body,
        tokens.text_muted,
        TextAlign::Left,
        false,
    );
    emit.text_lh(
        "lyrics.dur_time",
        format!("-{}", fmt_mmss((dur - pos).max(0.0))),
        Rect::new(track_rect.right() - 60.0, prog_y + 7.0, 60.0, 16.0),
        tokens.font_mono,
        10.0,
        500,
        tokens.line_height_body,
        tokens.text_muted,
        TextAlign::Right,
        false,
    );

    // Transport buttons + Focus Browser.
    let tr_y = prog_y + 28.0;
    emit.button(
        tokens,
        Rect::new(rect.x + 2.0, tr_y, 38.0, 26.0),
        "Prev",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_primary,
        10.0,
        tokens.radius_button_dp,
        false,
        UiAction::MediaCommand(MediaCommand::Prev),
    );
    let playing = state.media.as_ref().is_some_and(|m| m.is_playing);
    emit.button(
        tokens,
        Rect::new(rect.x + 44.0, tr_y, 58.0, 26.0),
        if playing { "Pause" } else { "Play" },
        tokens.accent_primary,
        None,
        0.0,
        tokens.on_accent_primary,
        10.5,
        tokens.radius_pill_button_dp,
        false,
        UiAction::MediaCommand(MediaCommand::PlayPause),
    );
    emit.button(
        tokens,
        Rect::new(rect.x + 106.0, tr_y, 38.0, 26.0),
        "Next",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_primary,
        10.0,
        tokens.radius_button_dp,
        false,
        UiAction::MediaCommand(MediaCommand::Next),
    );
    emit.button(
        tokens,
        Rect::new(rect.x + 148.0, tr_y, 100.0, 26.0),
        "Focus Browser",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_primary,
        10.0,
        tokens.radius_button_dp,
        false,
        UiAction::FocusBrowser,
    );

    // Sync offset controls: +-0.5s primary + +-0.1s fine + reset pill (24 dp tall).
    let off_y = tr_y + 34.0;
    let total_ds = state
        .settings
        .track_offset_ds
        .saturating_add(state.settings.global_offset_ds);
    let sign = if total_ds >= 0 { "+" } else { "" };
    emit.button(
        tokens,
        Rect::new(rect.x + 2.0, off_y, 44.0, MIN_HIT_TARGET_DP),
        "-0.5s",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: -5,
        },
    );
    emit.button(
        tokens,
        Rect::new(rect.x + 50.0, off_y, 34.0, MIN_HIT_TARGET_DP),
        "-0.1",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_muted,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: -1,
        },
    );
    emit.button(
        tokens,
        Rect::new(rect.x + 88.0, off_y, 74.0, MIN_HIT_TARGET_DP),
        &format!("{sign}{:.1}s", total_ds as f32 / 10.0),
        tokens.accent_primary_container,
        Some(tokens.outline_interactive),
        1.0,
        tokens.on_accent_primary_container,
        10.0,
        tokens.radius_chip_dp.min(MIN_HIT_TARGET_DP * 0.5),
        false,
        UiAction::ResetTrackOffset,
    );
    emit.button(
        tokens,
        Rect::new(rect.x + 166.0, off_y, 34.0, MIN_HIT_TARGET_DP),
        "+0.1",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_muted,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: 1,
        },
    );
    emit.button(
        tokens,
        Rect::new(rect.x + 204.0, off_y, 44.0, MIN_HIT_TARGET_DP),
        "+0.5s",
        tokens.surface_chip,
        tokens.border_card,
        tokens.border_card_width_dp,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: 5,
        },
    );

    // Vertical hairline divider.
    emit.rrect(
        Rect::new(divider_x, rect.y + 8.0, 1.0, rect.h - 16.0),
        0.0,
        tokens.divider,
        None,
        0.0,
    );

    // Right Pane: Scrolling Karaoke Lyrics column (click any line -> UiAction::SeekLyricLine(i)!).
    let col_rect = Rect::new(right_x, rect.y + 6.0, right_w, rect.h - 12.0);
    emit.push_clip(ClipShape::Rect(col_rect));
    if state.lyrics_lines.is_empty() {
        let msg = if state.lyrics_loading {
            "Looking for lyrics…"
        } else if state.active_lyric.is_instrumental_break {
            "Instrumental"
        } else {
            "No lyrics for this song"
        };
        let empty_y = if state.lyrics_loading {
            col_rect.y + (col_rect.h - 26.0) * 0.5
        } else {
            col_rect.y + col_rect.h * 0.5 - 14.0
        };
        emit.text(
            "lyrics.empty",
            msg,
            Rect::new(
                col_rect.x + 8.0,
                empty_y,
                (col_rect.w - 16.0).max(0.0),
                26.0,
            ),
            tokens.font_display,
            13.5,
            500,
            tokens.text_muted,
            TextAlign::Center,
            true,
        );
        if !state.lyrics_loading {
            emit.button(
                tokens,
                Rect::new(
                    col_rect.x + (col_rect.w - 76.0) * 0.5,
                    col_rect.y + col_rect.h * 0.5 + 22.0,
                    76.0,
                    MIN_HIT_TARGET_DP,
                ),
                "Retry",
                tokens.surface_chip,
                Some(tokens.outline_interactive),
                1.0,
                tokens.text_primary,
                10.5,
                tokens.radius_button_dp,
                false,
                UiAction::RetryLyrics,
            );
        }
    } else {
        let active_idx = state.active_lyric.line_index.unwrap_or(0);
        let active_font_dp = 16.0_f32;
        let inactive_font_dp = 14.0_f32;
        let active_line_h = active_font_dp * tokens.line_height_lyric_active;
        let inactive_line_h = inactive_font_dp * tokens.line_height_body;

        let heights: Vec<f32> = state
            .lyrics_lines
            .iter()
            .enumerate()
            .map(|(i, line)| {
                let is_active = i == active_idx;
                let (fam, sz, wt, lh) = if is_active {
                    (tokens.font_lyric_active, active_font_dp, 700, active_line_h)
                } else {
                    (tokens.font_body, inactive_font_dp, 500, inactive_line_h)
                };
                let w = measurer.measure_text_width(
                    fnv1a_64(line.text.as_bytes()),
                    &line.text,
                    fam,
                    sz,
                    wt,
                );
                let lines = (w / right_w.max(100.0)).ceil().max(1.0);
                lines * lh
            })
            .collect();
        let placements = layout_lyrics_column_rows_themed(
            &heights,
            active_idx,
            state.active_lyric.line_progress,
            col_rect.y,
            col_rect.h,
            active_line_h,
            tokens.lyric_alpha_near,
            tokens.lyric_alpha_far,
        );
        for row in placements {
            if row.y_dp + row.height_dp < col_rect.y - 8.0 || row.y_dp > col_rect.bottom() + 8.0 {
                continue;
            }
            let Some(line) = state.lyrics_lines.get(row.line_index) else {
                continue;
            };
            let line_rect = Rect::new(col_rect.x, row.y_dp, col_rect.w, row.height_dp);
            let alpha = (row.alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            let (fam, sz, wt, lh_mult) = if row.is_active {
                (
                    tokens.font_lyric_active,
                    active_font_dp,
                    700,
                    tokens.line_height_lyric_active,
                )
            } else {
                (
                    tokens.font_body,
                    inactive_font_dp,
                    500,
                    tokens.line_height_body,
                )
            };
            emit.primitives.push(ScenePrimitive::TextRun(TextRun {
                text_id: fnv1a_64(line.text.as_bytes()) ^ (row.line_index as u64),
                text: line.text.clone(),
                rect: line_rect,
                font_family: fam,
                font_size_dp: sz,
                font_weight: wt,
                line_height_mult: lh_mult,
                color: tokens.text_primary.with_alpha(alpha),
                align: TextAlign::Left,
                ellipsis: false,
                highlight_span_utf16: if row.is_active {
                    state.active_lyric.word_span_utf16
                } else {
                    None
                },
                highlight_color: Some(tokens.accent_primary),
                highlight_progress: if row.is_active {
                    state.active_lyric.word_progress
                } else {
                    0.0
                },
                scroll_offset_x_dp: 0.0,
            }));
            emit.zone(
                line_rect,
                format!("lyrics.line.{}", row.line_index),
                CursorKind::Pointer,
                UiAction::SeekLyricLine(row.line_index),
            );
        }
    }
    emit.pop_clip();
}

fn build_tab_usage(emit: &mut SceneEmitter, tokens: &ThemeTokens, state: &AppState, rect: Rect) {
    let mut y = rect.y + 4.0;

    // Provider filter chips (total 198 dp -> 52 dp breathing gap before segmented window bar).
    let mut px = rect.x;
    for (label, filter, w) in [
        ("All", None, 42.0_f32),
        ("Antigravity", Some(AgentProvider::Antigravity), 78.0),
        ("OpenCode", Some(AgentProvider::OpenCode), 70.0),
    ] {
        let active = state.usage_provider_filter == filter;
        emit.button(
            tokens,
            Rect::new(px, y, w, MIN_HIT_TARGET_DP),
            label,
            if active {
                tokens.accent_primary_container
            } else {
                tokens.surface_chip
            },
            if active {
                Some(tokens.accent_primary)
            } else {
                tokens.border_card
            },
            1.0,
            if active {
                tokens.on_accent_primary_container
            } else {
                tokens.text_primary
            },
            10.0,
            tokens.radius_chip_dp.min(MIN_HIT_TARGET_DP * 0.5),
            false,
            UiAction::SetUsageProvider(filter),
        );
        px += w + 4.0;
    }

    // Connected segmented window bar: Session / Today / 7d / 30d.
    let seg_w = 198.0_f32;
    let seg_x = rect.right() - seg_w;
    let seg_rect = Rect::new(seg_x, y, seg_w, MIN_HIT_TARGET_DP);
    emit.rrect(
        seg_rect,
        tokens.radius_nav_capsule_dp,
        tokens.surface_card,
        Some(tokens.outline_interactive),
        1.0,
    );
    let win_item_w = (seg_w - 4.0) / 4.0;
    for (i, (label, win)) in [
        ("Session", notchi_protocol::CostWindow::Session),
        ("Today", notchi_protocol::CostWindow::Today),
        ("7d", notchi_protocol::CostWindow::Days7),
        ("30d", notchi_protocol::CostWindow::Days30),
    ]
    .into_iter()
    .enumerate()
    {
        let active = state.usage_window == win;
        let wx = seg_x + 2.0 + (i as f32) * win_item_w;
        let item_rect = Rect::new(wx, y, win_item_w, MIN_HIT_TARGET_DP);
        let vis_rect = Rect::new(wx, y + 2.0, win_item_w, MIN_HIT_TARGET_DP - 4.0);
        let hovered = emit.is_next_hovered();
        match tokens.tab_indicator {
            TabIndicatorStyle::FilledPill => {
                if active {
                    emit.rrect(
                        vis_rect,
                        (vis_rect.h * 0.5).min(tokens.radius_nav_capsule_dp),
                        tokens.accent_primary_container,
                        None,
                        0.0,
                    );
                } else if hovered {
                    emit.rrect(
                        vis_rect,
                        (vis_rect.h * 0.5).min(tokens.radius_nav_capsule_dp),
                        tokens.surface_hover_overlay,
                        None,
                        0.0,
                    );
                }
            }
            TabIndicatorStyle::BottomUnderline => {
                if i > 0 {
                    emit.rrect(
                        Rect::new(wx, y + 4.0, 1.0, MIN_HIT_TARGET_DP - 8.0),
                        0.0,
                        tokens.divider,
                        None,
                        0.0,
                    );
                }
                if hovered && !active {
                    emit.rrect(
                        vis_rect,
                        tokens.radius_tag_dp,
                        tokens.surface_hover_overlay,
                        None,
                        0.0,
                    );
                }
                if active {
                    emit.rrect(
                        Rect::new(wx + 6.0, item_rect.bottom() - 2.5, win_item_w - 12.0, 2.0),
                        1.0,
                        tokens.accent_primary,
                        None,
                        0.0,
                    );
                }
            }
        }
        emit.text_lh(
            label,
            label,
            Rect::new(wx + 2.0, y + 5.0, (win_item_w - 4.0).max(0.0), 16.0),
            tokens.font_body,
            9.5,
            if active { 700 } else { 500 },
            tokens.line_height_body,
            if active {
                match tokens.tab_indicator {
                    TabIndicatorStyle::FilledPill => tokens.on_accent_primary_container,
                    TabIndicatorStyle::BottomUnderline => tokens.text_primary,
                }
            } else {
                tokens.text_muted
            },
            TextAlign::Center,
            false,
        );
        emit.zone(
            item_rect,
            label,
            CursorKind::Pointer,
            UiAction::SetUsageWindow(win),
        );
    }
    y += 32.0;

    let rollup = state.compute_usage_rollup(state.now_epoch_ms);
    let ag_mode =
        rollup.activity_only && state.usage_provider_filter != Some(AgentProvider::OpenCode);

    // Summary hero card (72 dp tall to hold 22 dp Cambria/UiSansDisplay w/ vi-VN headroom!).
    let hero = Rect::new(rect.x, y, rect.w, 72.0);
    emit.card(hero, tokens.radius_card_dp, tokens.surface_card, tokens);
    if ag_mode {
        // Honest Antigravity label — NEVER "$0.00"!
        emit.text_lh(
            "usage.ag_label",
            ANTIGRAVITY_USAGE_LABEL,
            Rect::new(hero.x + 14.0, hero.y + 12.0, hero.w - 28.0, 28.0),
            tokens.font_hero,
            15.5,
            700,
            tokens.line_height_display,
            tokens.accent_primary_text,
            TextAlign::Left,
            true,
        );
        emit.text_lh(
            "usage.ag_counts",
            format!(
                "{} sessions  ·  {} tool calls  ·  token telemetry unavailable",
                rollup.session_count, rollup.total_tool_calls
            ),
            Rect::new(hero.x + 14.0, hero.y + 44.0, hero.w - 28.0, 20.0),
            tokens.font_body,
            10.5,
            400,
            tokens.line_height_body,
            tokens.text_muted,
            TextAlign::Left,
            true,
        );
    } else {
        let usd_label = rollup
            .total_cost_usd
            .map_or_else(|| "—".to_owned(), |u| format!("${u:.2}"));
        let hero_title = match state.usage_provider_filter {
            None => "Total Spend",
            Some(AgentProvider::Antigravity) => "Antigravity Spend",
            Some(AgentProvider::OpenCode) => "OpenCode Spend",
        };
        emit.text_lh(
            "usage.oc_cost",
            format!("{hero_title}: {usd_label}"),
            Rect::new(hero.x + 14.0, hero.y + 8.0, (hero.w - 28.0).max(0.0), 34.0),
            tokens.font_hero,
            22.0,
            700,
            tokens.line_height_display,
            tokens.text_primary,
            TextAlign::Left,
            true,
        );
        emit.text_lh(
            "usage.oc_tokens",
            format!(
                "{} tok  ·  in {}  out {}  cache {}  ·  {} sess",
                fmt_compact_tokens(rollup.total_tokens()),
                fmt_compact_tokens(rollup.total_input_tokens),
                fmt_compact_tokens(rollup.total_output_tokens),
                fmt_compact_tokens(
                    rollup.total_cache_read_tokens + rollup.total_cache_write_tokens
                ),
                rollup.session_count
            ),
            Rect::new(hero.x + 14.0, hero.y + 44.0, (hero.w - 28.0).max(0.0), 20.0),
            tokens.font_mono,
            9.5,
            500,
            tokens.line_height_body,
            tokens.text_muted,
            TextAlign::Left,
            true,
        );
    }
    y += 80.0;

    // Stacked token bar chart (94 dp) or Activity bar chart.
    let chart = Rect::new(rect.x, y, rect.w, 94.0);
    emit.card(chart, tokens.radius_card_dp, tokens.surface_card, tokens);
    let inner_x = chart.x + 14.0;
    let inner_w = chart.w - 28.0;
    if ag_mode {
        let frac = ((rollup.total_tool_calls as f32) / 100.0).clamp(0.05, 1.0);
        emit.rrect(
            Rect::new(inner_x, chart.y + 34.0, inner_w, 22.0),
            tokens.chart_segment_radius_dp.max(4.0),
            tokens.surface_chip,
            None,
            0.0,
        );
        emit.rrect(
            Rect::new(inner_x, chart.y + 34.0, inner_w * frac, 22.0),
            tokens.chart_segment_radius_dp.max(4.0),
            tokens.accent_primary,
            None,
            0.0,
        );
        emit.text_lh(
            "usage.ag_bar_caption",
            format!("Tool Activity ({} calls)", rollup.total_tool_calls),
            Rect::new(inner_x, chart.y + 12.0, inner_w, 18.0),
            tokens.font_body,
            10.5,
            600,
            tokens.line_height_body,
            tokens.text_primary,
            TextAlign::Left,
            true,
        );
    } else {
        let total = rollup.total_tokens().max(1) as f32;
        let buckets = [
            (
                rollup.total_input_tokens as f32,
                tokens.chart_input,
                "Input",
            ),
            (
                rollup.total_output_tokens as f32,
                tokens.chart_output,
                "Output",
            ),
            (
                rollup.total_cache_read_tokens as f32,
                tokens.chart_cache_read,
                "Cache R",
            ),
            (
                rollup.total_cache_write_tokens as f32,
                tokens.chart_cache_write,
                "Cache W",
            ),
        ];
        emit.text_lh(
            "usage.stack_caption",
            "Token Breakdown (stacked)",
            Rect::new(inner_x, chart.y + 10.0, inner_w, 18.0),
            tokens.font_body,
            10.5,
            600,
            tokens.line_height_body,
            tokens.text_primary,
            TextAlign::Left,
            true,
        );
        let non_empty = buckets.iter().filter(|(v, _, _)| *v > 0.0).count();
        let total_gap = tokens.chart_segment_gap_dp * non_empty.saturating_sub(1) as f32;
        let usable_bar_w = (inner_w - total_gap).max(1.0);
        let mut bx = inner_x;
        let mut drawn = 0usize;
        for (val, col, _) in buckets {
            let bw = if rollup.total_tokens() == 0 {
                0.0
            } else {
                (val / total) * usable_bar_w
            };
            if bw > 1.0 {
                if drawn > 0 {
                    bx += tokens.chart_segment_gap_dp;
                }
                emit.rrect(
                    Rect::new(bx, chart.y + 34.0, bw, 22.0),
                    tokens.chart_segment_radius_dp,
                    col,
                    None,
                    0.0,
                );
                bx += bw;
                drawn += 1;
            }
        }
        let mut lx = inner_x;
        for (_, col, name) in buckets {
            emit.rrect(Rect::new(lx, chart.y + 68.0, 8.0, 8.0), 2.0, col, None, 0.0);
            emit.text_lh(
                "usage.legend",
                name,
                Rect::new(lx + 12.0, chart.y + 64.0, 68.0, 16.0),
                tokens.font_body,
                9.5,
                500,
                tokens.line_height_body,
                tokens.text_muted,
                TextAlign::Left,
                true,
            );
            lx += 92.0;
        }
    }
    y += 102.0;

    // Pace bar with elapsed tick mark.
    let pace_rect = Rect::new(rect.x, y, rect.w, 34.0);
    emit.card(
        pace_rect,
        tokens.radius_well_dp,
        tokens.surface_well,
        tokens,
    );
    let pace_bar = Rect::new(
        pace_rect.x + 12.0,
        pace_rect.y + 20.0,
        pace_rect.w - 24.0,
        6.0,
    );
    emit.rrect(pace_bar, 3.0, tokens.surface_chip, None, 0.0);
    let ratio = state.collapsed_usage_ratio(state.now_epoch_ms);
    let pace_ratio = rollup.usage_pace_ratio(state.usage_budget_usd, state.usage_elapsed_fraction);
    emit.rrect(
        Rect::new(
            pace_bar.x,
            pace_bar.y,
            pace_bar.w * ratio.clamp(0.0, 1.0),
            pace_bar.h,
        ),
        3.0,
        if ratio >= 0.90 {
            tokens.error
        } else {
            tokens.success
        },
        None,
        0.0,
    );
    let tick_x = pace_bar.x + pace_bar.w * (state.usage_elapsed_fraction.clamp(0.0, 1.0) as f32);
    emit.rrect(
        Rect::new(tick_x, pace_bar.y - 3.0, 2.0, 12.0),
        1.0,
        tokens.text_primary,
        None,
        0.0,
    );
    let pace_label = match pace_ratio {
        Some(r) if r <= 1.05 => format!("Pace: {r:.2}x · On pace"),
        Some(r) => format!("Pace: {r:.2}x · Above pace"),
        None => "Local usage only · no cap".to_owned(),
    };
    emit.text_lh(
        "usage.pace",
        pace_label,
        Rect::new(
            pace_rect.x + 12.0,
            pace_rect.y + 3.0,
            pace_rect.w - 24.0,
            15.0,
        ),
        tokens.font_body,
        9.5,
        600,
        tokens.line_height_body,
        tokens.text_muted,
        TextAlign::Left,
        true,
    );
    y += 42.0;

    // Top-5 model breakdown table (strictly disjoint columns with ellipsis).
    let tbl_h = (rect.bottom() - y).max(28.0);
    let tbl = Rect::new(rect.x, y, rect.w, tbl_h);
    emit.card(tbl, tokens.radius_well_dp, tokens.surface_well, tokens);
    emit.push_clip(ClipShape::RoundedRect {
        rect: tbl,
        radius_dp: tokens.radius_well_dp,
    });
    let tok_x = tbl.right() - 196.0;
    let usd_x = tbl.right() - 92.0;
    let name_w = (tok_x - (tbl.x + 12.0) - 8.0).max(40.0);
    let mut ry = tbl.y + 5.0;
    for (idx, model) in rollup.by_model.iter().take(5).enumerate() {
        if idx > 0 {
            emit.rrect(
                Rect::new(tbl.x + 10.0, ry - 1.0, tbl.w - 20.0, 1.0),
                0.0,
                tokens.divider,
                None,
                0.0,
            );
        }
        emit.text_lh(
            "usage.model_name",
            short_model_display_name(&model.model),
            Rect::new(tbl.x + 12.0, ry, name_w, 16.0),
            tokens.font_mono,
            10.0,
            600,
            tokens.line_height_body,
            tokens.text_primary,
            TextAlign::Left,
            true,
        );
        emit.text_lh(
            "usage.model_tok",
            format!("{} tok", fmt_compact_tokens(model.total_tokens())),
            Rect::new(tok_x, ry, 96.0, 16.0),
            tokens.font_mono,
            10.0,
            500,
            tokens.line_height_body,
            tokens.text_muted,
            TextAlign::Right,
            true,
        );
        emit.text_lh(
            "usage.model_usd",
            format!("${:.3}", model.cost_usd),
            Rect::new(usd_x, ry, 80.0, 16.0),
            tokens.font_mono,
            10.0,
            600,
            tokens.line_height_body,
            tokens.success_text,
            TextAlign::Right,
            true,
        );
        ry += 17.5;
    }
    if rollup.by_model.is_empty() {
        emit.text(
            "usage.no_models",
            "No token model breakdowns recorded",
            tbl,
            tokens.font_body,
            10.5,
            400,
            tokens.text_dim,
            TextAlign::Center,
            true,
        );
    }
    emit.pop_clip();
}

fn build_tab_settings(emit: &mut SceneEmitter, tokens: &ThemeTokens, state: &AppState, rect: Rect) {
    emit.push_clip(ClipShape::Rect(rect));
    // Reserve 8 dp on right edge for scrollbar thumb clarity.
    let inner_w = (rect.w - 8.0).max(200.0);
    // Exact laid-out height: style(88)+gap(8) + integ(144)+gap(8) + priv(118)+gap(8) + emo(66)+gap(8) + sys(64)+pad(8) = 520 dp.
    let total_content_h = crate::app_state::SETTINGS_TOTAL_CONTENT_H_DP;
    let max_scroll = (total_content_h - rect.h).max(0.0);
    let scroll_dp = state.settings_scroll_dp.clamp(0.0, max_scroll);
    let mut y = rect.y + 2.0 - scroll_dp;

    // 0. Prominent 2-column interactive Design Style Preview Card (P4).
    let tile_gap = 8.0_f32;
    let tile_w = (inner_w - tile_gap) * 0.5;
    let tile_h = 88.0_f32;
    for (idx, style) in DesignStyle::ALL.into_iter().enumerate() {
        let preview = tokens_for(style);
        let active = state.settings.design_style == style;
        let tile = Rect::new(
            rect.x + (idx as f32) * (tile_w + tile_gap),
            y,
            tile_w,
            tile_h,
        );
        let hovered = emit.is_next_hovered();
        emit.rrect(
            tile,
            tokens.radius_card_dp,
            if active {
                tokens.accent_primary_container
            } else {
                tokens.surface_card
            },
            Some(if active {
                tokens.accent_primary
            } else {
                tokens.outline_interactive
            }),
            if active { 1.5 } else { 1.0 },
        );
        if hovered {
            emit.rrect(
                tile,
                tokens.radius_card_dp,
                tokens.surface_hover_overlay,
                None,
                0.0,
            );
        }

        // Pure-vector mini theme swatch window inside preview tile.
        let swatch = Rect::new(tile.x + 10.0, tile.y + 10.0, tile.w - 20.0, 42.0);
        emit.rrect(
            swatch,
            preview.radius_well_dp.min(8.0),
            preview.surface_shell.with_alpha(255),
            Some(preview.divider),
            1.0,
        );
        // Mini header indicator inside swatch (filled pill vs terracotta underline).
        let mini_tab = Rect::new(swatch.x + 8.0, swatch.y + 8.0, 40.0, 12.0);
        match preview.tab_indicator {
            TabIndicatorStyle::FilledPill => {
                emit.rrect(mini_tab, 6.0, preview.accent_primary_container, None, 0.0);
            }
            TabIndicatorStyle::BottomUnderline => {
                emit.rrect(
                    Rect::new(mini_tab.x + 4.0, mini_tab.bottom() - 2.0, 32.0, 2.0),
                    1.0,
                    preview.accent_primary,
                    None,
                    0.0,
                );
            }
        }
        // Mini sample card + accent button dot.
        emit.rrect(
            Rect::new(swatch.x + 8.0, swatch.y + 24.0, swatch.w - 58.0, 11.0),
            preview.radius_tag_dp.min(4.0),
            preview.surface_card,
            preview.border_card,
            if preview.border_card.is_some() {
                1.0
            } else {
                0.0
            },
        );
        emit.rrect(
            Rect::new(swatch.right() - 42.0, swatch.y + 24.0, 34.0, 11.0),
            preview.radius_pill_button_dp.min(5.5),
            preview.accent_primary,
            None,
            0.0,
        );
        // Typography sample glyph ("Aa") in each theme's real display font!
        emit.text_lh(
            match style {
                DesignStyle::Google => "preview.aa.google",
                DesignStyle::Anthropic => "preview.aa.anthropic",
            },
            "Aa",
            Rect::new(swatch.right() - 42.0, swatch.y + 5.0, 34.0, 18.0),
            preview.font_display,
            13.0,
            700,
            preview.line_height_display,
            preview.text_primary,
            TextAlign::Center,
            false,
        );

        // Tile title + descriptor.
        let subtitle = match style {
            DesignStyle::Google => "M3 Tonal · Pill · Sans",
            DesignStyle::Anthropic => "Warm Ink · Hairline · Serif",
        };
        emit.text_lh(
            style.full_label(),
            style.full_label(),
            Rect::new(tile.x + 10.0, tile.y + 54.0, tile.w - 32.0, 16.0),
            tokens.font_body,
            10.5,
            700,
            tokens.line_height_body,
            if active {
                tokens.on_accent_primary_container
            } else {
                tokens.text_primary
            },
            TextAlign::Left,
            true,
        );
        emit.text_lh(
            subtitle,
            subtitle,
            Rect::new(tile.x + 10.0, tile.y + 71.0, tile.w - 20.0, 14.0),
            tokens.font_body,
            9.0,
            500,
            tokens.line_height_body,
            if active {
                tokens.on_accent_primary_container
            } else {
                tokens.text_muted
            },
            TextAlign::Left,
            true,
        );
        // Pure-geometry active indicator badge in top-right (non-color cue).
        if active {
            let ind = Rect::new(tile.right() - 22.0, tile.y + 56.0, 12.0, 12.0);
            emit.rrect(ind, 6.0, tokens.accent_primary, None, 0.0);
            emit.rrect(
                Rect::new(ind.x + 4.0, ind.y + 4.0, 4.0, 4.0),
                2.0,
                tokens.on_accent_primary,
                None,
                0.0,
            );
        }
        emit.zone(
            tile,
            format!("settings.style.{}", style.label()),
            CursorKind::Pointer,
            UiAction::SetDesignStyle(style),
        );
    }
    y += tile_h + 8.0;

    // 1. Integrations & Health LEDs (single grouped well with hairline divider; split Uninstall!).
    let integ_card = Rect::new(rect.x, y, inner_w, 144.0);
    emit.card(
        integ_card,
        tokens.radius_well_dp,
        tokens.surface_well,
        tokens,
    );

    // Antigravity Hooks section.
    let ag_y = integ_card.y + 8.0;
    let ag_busy = state.integrations.antigravity_busy.as_deref();
    let ag_led = if ag_busy.is_some() {
        tokens.warning
    } else {
        health_led_color(tokens, state.integrations.antigravity_health)
    };
    emit.rrect(
        Rect::new(integ_card.x + 10.0, ag_y + 8.0, 8.0, 8.0),
        4.0,
        ag_led,
        None,
        0.0,
    );
    let ag_install_x = integ_card.right() - 252.0;
    let ag_title_w = (ag_install_x - (integ_card.x + 24.0) - 8.0).max(0.0);
    emit.text_lh(
        "settings.ag_title",
        "Antigravity Hooks",
        Rect::new(integ_card.x + 24.0, ag_y + 4.0, ag_title_w, 18.0),
        tokens.font_body,
        11.0,
        700,
        tokens.line_height_body,
        tokens.text_primary,
        TextAlign::Left,
        true,
    );
    let ag_testing = ag_busy.is_some_and(|m| m.to_ascii_lowercase().contains("test"));
    emit.button(
        tokens,
        Rect::new(ag_install_x, ag_y, 94.0, MIN_HIT_TARGET_DP),
        if ag_busy.is_some() && !ag_testing {
            "Working…"
        } else {
            "Install / Repair"
        },
        if ag_busy.is_some() && !ag_testing {
            tokens.warning
        } else {
            tokens.accent_primary
        },
        None,
        0.0,
        if ag_busy.is_some() && !ag_testing {
            tokens.on_warning
        } else {
            tokens.on_accent_primary
        },
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::InstallAntigravityHooks,
    );
    emit.button(
        tokens,
        Rect::new(integ_card.right() - 152.0, ag_y, 70.0, MIN_HIT_TARGET_DP),
        if ag_testing {
            "Testing…"
        } else {
            "Test Hook"
        },
        if ag_testing {
            tokens.warning_container
        } else {
            tokens.surface_chip
        },
        Some(if ag_testing {
            tokens.warning
        } else {
            tokens.outline_interactive
        }),
        1.0,
        if ag_testing {
            tokens.on_warning_container
        } else {
            tokens.text_primary
        },
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::TestHook,
    );
    emit.button(
        tokens,
        Rect::new(integ_card.right() - 76.0, ag_y, 66.0, MIN_HIT_TARGET_DP),
        "Uninstall",
        tokens.surface_card,
        Some(tokens.outline_interactive),
        1.0,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::UninstallAntigravityHooks,
    );
    let ag_sub_rect = Rect::new(
        integ_card.x + 10.0,
        ag_y + 28.0,
        (integ_card.w - 20.0).max(0.0),
        16.0,
    );
    if let Some(busy_msg) = ag_busy {
        emit.text_lh(
            "settings.ag_busy",
            busy_msg,
            ag_sub_rect,
            tokens.font_body,
            9.5,
            600,
            tokens.line_height_body,
            tokens.warning,
            TextAlign::Left,
            true,
        );
    } else if state.integrations.stale_antigravity_cli_warning {
        emit.text_lh(
            "settings.ag_cli_warn",
            "Warning: stale antigravity-cli/hooks.json shadow entry detected",
            ag_sub_rect,
            tokens.font_body,
            9.5,
            600,
            tokens.line_height_body,
            tokens.warning,
            TextAlign::Left,
            true,
        );
    } else if let Some((ok, ref fb)) = state.integrations.antigravity_feedback {
        let base = health_label(state.integrations.antigravity_health);
        emit.text_lh(
            "settings.ag_feedback",
            format!("{base} · {fb}"),
            ag_sub_rect,
            tokens.font_body,
            9.5,
            500,
            tokens.line_height_body,
            if ok {
                if state.integrations.antigravity_health == notchi_protocol::HookHealth::Healthy {
                    tokens.success_text
                } else {
                    tokens.text_muted
                }
            } else {
                tokens.error_text
            },
            TextAlign::Left,
            true,
        );
    } else if state.integrations.antigravity_health == notchi_protocol::HookHealth::Healthy {
        if let Some(ref res) = state.integrations.last_test_hook_result {
            emit.text_lh(
                "settings.ag_test_res",
                res,
                ag_sub_rect,
                tokens.font_mono,
                9.5,
                500,
                tokens.line_height_body,
                tokens.success_text,
                TextAlign::Left,
                true,
            );
        } else {
            emit.text_lh(
                "settings.ag_sub",
                health_label(state.integrations.antigravity_health),
                ag_sub_rect,
                tokens.font_body,
                9.5,
                400,
                tokens.line_height_body,
                tokens.text_muted,
                TextAlign::Left,
                true,
            );
        }
    } else {
        emit.text_lh(
            "settings.ag_sub",
            health_label(state.integrations.antigravity_health),
            ag_sub_rect,
            tokens.font_body,
            9.5,
            400,
            tokens.line_height_body,
            tokens.text_muted,
            TextAlign::Left,
            true,
        );
    }

    // Section divider.
    emit.rrect(
        Rect::new(
            integ_card.x + 10.0,
            integ_card.y + 62.0,
            integ_card.w - 20.0,
            1.0,
        ),
        0.0,
        tokens.divider,
        None,
        0.0,
    );

    // OpenCode Plugin section (split UninstallOpenCodePlugin!).
    let oc_y = integ_card.y + 70.0;
    let oc_busy = state.integrations.opencode_busy.as_deref();
    let oc_led = if oc_busy.is_some() {
        tokens.warning
    } else {
        health_led_color(tokens, state.integrations.opencode_health)
    };
    emit.rrect(
        Rect::new(integ_card.x + 10.0, oc_y + 8.0, 8.0, 8.0),
        4.0,
        oc_led,
        None,
        0.0,
    );
    let oc_install_x = integ_card.right() - 176.0;
    let oc_title_w = (oc_install_x - (integ_card.x + 24.0) - 8.0).max(0.0);
    emit.text_lh(
        "settings.oc_title",
        format!(
            "OpenCode Plugin ({})",
            state.integrations.opencode_detected_version
        ),
        Rect::new(integ_card.x + 24.0, oc_y + 4.0, oc_title_w, 18.0),
        tokens.font_body,
        11.0,
        700,
        tokens.line_height_body,
        tokens.text_primary,
        TextAlign::Left,
        true,
    );
    emit.button(
        tokens,
        Rect::new(oc_install_x, oc_y, 94.0, MIN_HIT_TARGET_DP),
        if oc_busy.is_some() {
            "Working…"
        } else {
            "Install / Repair"
        },
        if oc_busy.is_some() {
            tokens.warning
        } else {
            tokens.accent_primary
        },
        None,
        0.0,
        if oc_busy.is_some() {
            tokens.on_warning
        } else {
            tokens.on_accent_primary
        },
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::InstallOpenCodePlugin,
    );
    emit.button(
        tokens,
        Rect::new(integ_card.right() - 76.0, oc_y, 66.0, MIN_HIT_TARGET_DP),
        "Uninstall",
        tokens.surface_card,
        Some(tokens.outline_interactive),
        1.0,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::UninstallOpenCodePlugin,
    );
    let mut mx = integ_card.x + 10.0;
    for mode in OpenCodeModeOverride::ALL {
        let active = state.settings.opencode_mode == mode;
        emit.button(
            tokens,
            Rect::new(mx, oc_y + 30.0, 50.0, MIN_HIT_TARGET_DP),
            mode.label(),
            if active {
                tokens.accent_primary_container
            } else {
                tokens.surface_chip
            },
            if active {
                Some(tokens.accent_primary)
            } else {
                Some(tokens.outline_interactive)
            },
            1.0,
            if active {
                tokens.on_accent_primary_container
            } else {
                tokens.text_primary
            },
            9.5,
            tokens.radius_chip_dp.min(MIN_HIT_TARGET_DP * 0.5),
            false,
            UiAction::SetOpenCodeMode(mode),
        );
        mx += 56.0;
    }
    let (oc_sub_text, oc_sub_color) = if let Some(busy_msg) = oc_busy {
        (busy_msg.to_owned(), tokens.warning)
    } else if let Some((ok, ref fb)) = state.integrations.opencode_feedback {
        let base = health_label(state.integrations.opencode_health);
        let col = if ok {
            if state.integrations.opencode_health == notchi_protocol::HookHealth::Healthy {
                tokens.success_text
            } else {
                tokens.text_muted
            }
        } else {
            tokens.error_text
        };
        (format!("{base} · {fb}"), col)
    } else {
        (
            health_label(state.integrations.opencode_health).to_owned(),
            tokens.text_muted,
        )
    };
    emit.text_lh(
        "settings.oc_sub",
        oc_sub_text,
        Rect::new(
            mx + 6.0,
            oc_y + 34.0,
            (integ_card.right() - mx - 16.0).max(0.0),
            16.0,
        ),
        tokens.font_body,
        9.5,
        if oc_busy.is_some() { 600 } else { 400 },
        tokens.line_height_body,
        oc_sub_color,
        TextAlign::Right,
        true,
    );
    y += 152.0;

    // 2. Closed Lyrics & 3 Privacy/Discovery Toggles (full 26 dp clickable rows).
    let priv_card = Rect::new(rect.x, y, inner_w, 118.0);
    emit.card(
        priv_card,
        tokens.radius_well_dp,
        tokens.surface_well,
        tokens,
    );
    for (i, (label, on, toggle)) in [
        (
            "Closed-Notch Live Lyrics",
            state.settings.closed_lyrics_enabled,
            SettingToggle::ClosedLyrics,
        ),
        (
            "SponsorBlock MV Offset (4-hex k-anon)",
            state.settings.sponsorblock_enabled,
            SettingToggle::SponsorBlock,
        ),
        (
            "NetEase Fallback (opt-in)",
            state.settings.netease_enabled,
            SettingToggle::NetEase,
        ),
        (
            "YT TimedText Captions (opt-in)",
            state.settings.timedtext_enabled,
            SettingToggle::TimedText,
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let ry = priv_card.y + 6.0 + (i as f32) * 27.0;
        if i > 0 {
            emit.rrect(
                Rect::new(priv_card.x + 10.0, ry - 1.0, priv_card.w - 20.0, 1.0),
                0.0,
                tokens.divider,
                None,
                0.0,
            );
        }
        draw_toggle_row(
            emit,
            tokens,
            priv_card.x + 10.0,
            ry,
            priv_card.w - 20.0,
            label,
            on,
            toggle,
        );
    }
    y += 126.0;

    // 3. Emotion Engine & Appearance (>= 24 dp buttons, focus ring on Configure API Key).
    let emo_card = Rect::new(rect.x, y, inner_w, 66.0);
    emit.card(emo_card, tokens.radius_well_dp, tokens.surface_well, tokens);
    draw_toggle_row(
        emit,
        tokens,
        emo_card.x + 10.0,
        emo_card.y + 6.0,
        emo_card.w - 20.0,
        "Emotion LLM API (local EN+VI fallback)",
        state.settings.emotion_config.remote_enabled,
        SettingToggle::EmotionRemote,
    );
    emit.button(
        tokens,
        Rect::new(
            emo_card.x + 10.0,
            emo_card.y + 36.0,
            152.0,
            MIN_HIT_TARGET_DP,
        ),
        "Configure API Key…",
        tokens.surface_chip,
        Some(tokens.outline_interactive),
        1.0,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        state.wants_keyboard_focus,
        UiAction::FocusEmotionKeyInput,
    );
    emit.button(
        tokens,
        Rect::new(
            emo_card.x + 168.0,
            emo_card.y + 36.0,
            114.0,
            MIN_HIT_TARGET_DP,
        ),
        if state.settings.reduced_motion {
            "Motion: Reduced"
        } else {
            "Motion: Full"
        },
        tokens.surface_chip,
        Some(tokens.outline_interactive),
        1.0,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::ToggleSetting(SettingToggle::ReducedMotion),
    );
    let next_sky = match state.settings.sky_mode {
        SkyMode::AutoSolar => SkyMode::Daylight,
        SkyMode::Daylight => SkyMode::Sunset,
        SkyMode::Sunset => SkyMode::Night,
        SkyMode::Night => SkyMode::Dawn,
        SkyMode::Dawn => SkyMode::Cycle30m,
        SkyMode::Cycle30m => SkyMode::AutoSolar,
    };
    emit.button(
        tokens,
        Rect::new(
            emo_card.x + 288.0,
            emo_card.y + 36.0,
            (emo_card.w - 298.0).max(110.0),
            MIN_HIT_TARGET_DP,
        ),
        &format!("Sky: {}", sky_mode_label(state.settings.sky_mode)),
        tokens.surface_chip,
        Some(tokens.outline_interactive),
        1.0,
        tokens.text_primary,
        9.5,
        tokens.radius_button_dp,
        false,
        UiAction::SetSkyMode(next_sky),
    );
    y += 74.0;

    // 4. System: Sounds / Autostart / Hotkey (`Win+Shift+N`) / Monitor / Sleep.
    let sys_card = Rect::new(rect.x, y, inner_w, 64.0);
    emit.card(sys_card, tokens.radius_well_dp, tokens.surface_well, tokens);
    draw_toggle_row(
        emit,
        tokens,
        sys_card.x + 10.0,
        sys_card.y + 6.0,
        (sys_card.w - 30.0) * 0.5,
        "Sounds",
        state.settings.sounds_enabled,
        SettingToggle::Sounds,
    );
    draw_toggle_row(
        emit,
        tokens,
        sys_card.x + (sys_card.w * 0.5) + 4.0,
        sys_card.y + 6.0,
        (sys_card.w - 30.0) * 0.5,
        "Autostart",
        state.settings.autostart_enabled,
        SettingToggle::Autostart,
    );
    emit.text_lh(
        "settings.sys_note",
        format!(
            "Hotkey: {}  ·  Monitor: Primary  ·  Sleep: {}",
            state.settings.hotkey,
            state.settings.sleep_retirement.label()
        ),
        Rect::new(
            sys_card.x + 10.0,
            sys_card.y + 38.0,
            sys_card.w - 20.0,
            18.0,
        ),
        tokens.font_body,
        9.5,
        400,
        tokens.line_height_body,
        tokens.text_muted,
        TextAlign::Left,
        true,
    );
    let _ = SleepRetirement::ALL;

    emit.pop_clip();

    // Subtle scrollbar thumb inside right gutter when content overflows viewport.
    if max_scroll > 0.5 {
        let track_h = (rect.h - 12.0).max(20.0);
        let thumb_h = ((rect.h / total_content_h) * track_h).max(24.0);
        let thumb_y = rect.y + 6.0 + (scroll_dp / max_scroll) * (track_h - thumb_h);
        emit.rrect(
            Rect::new(rect.right() - 4.0, thumb_y, 3.0, thumb_h),
            1.5,
            tokens.outline_interactive,
            None,
            0.0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_toggle_row(
    emit: &mut SceneEmitter,
    tokens: &ThemeTokens,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    on: bool,
    toggle: SettingToggle,
) {
    let row_h = 26.0_f32;
    let row_rect = Rect::new(x, y, w, row_h);
    if emit.is_next_hovered() {
        emit.rrect(
            row_rect,
            tokens.radius_tag_dp,
            tokens.surface_hover_overlay,
            None,
            0.0,
        );
    }
    emit.text_lh(
        label,
        label,
        Rect::new(x + 2.0, y + 5.0, (w - 46.0).max(0.0), 18.0),
        tokens.font_body,
        10.5,
        500,
        tokens.line_height_body,
        tokens.text_primary,
        TextAlign::Left,
        true,
    );

    // Pure-geometry 36x20 dp toggle switch (zero Unicode glyphs -> razor-sharp at 100-200% DPI & GDI!).
    let track = Rect::new(x + w - 38.0, y + 3.0, 36.0, 20.0);
    emit.rrect(
        track,
        tokens.radius_switch_track_dp,
        if on {
            tokens.switch_on_track
        } else {
            tokens.switch_off_track
        },
        if on {
            None
        } else {
            Some(tokens.switch_off_border)
        },
        if on { 0.0 } else { 1.0 },
    );
    match tokens.switch_style {
        SwitchStyle::Stadium => {
            if on {
                let thumb = Rect::new(track.right() - 18.0, track.y + 2.0, 16.0, 16.0);
                emit.rrect(thumb, 8.0, tokens.switch_on_thumb, None, 0.0);
                // Non-color `I` bar cue.
                emit.rrect(
                    Rect::new(thumb.x + 7.0, thumb.y + 4.5, 2.0, 7.0),
                    1.0,
                    tokens.switch_on_track,
                    None,
                    0.0,
                );
            } else {
                let thumb = Rect::new(track.x + 4.0, track.y + 4.0, 12.0, 12.0);
                emit.rrect(thumb, 6.0, tokens.switch_off_thumb, None, 0.0);
                // Non-color `O` hollow cue.
                emit.rrect(
                    Rect::new(thumb.x + 4.0, thumb.y + 4.0, 4.0, 4.0),
                    2.0,
                    tokens.switch_off_track,
                    None,
                    0.0,
                );
            }
        }
        SwitchStyle::Architectural => {
            if on {
                let thumb = Rect::new(track.right() - 17.0, track.y + 3.0, 14.0, 14.0);
                emit.rrect(
                    thumb,
                    tokens.radius_switch_thumb_dp,
                    tokens.switch_on_thumb,
                    None,
                    0.0,
                );
                emit.rrect(
                    Rect::new(thumb.x + 6.0, thumb.y + 4.0, 2.0, 6.0),
                    0.5,
                    tokens.switch_on_track,
                    None,
                    0.0,
                );
            } else {
                let thumb = Rect::new(track.x + 4.0, track.y + 4.0, 12.0, 12.0);
                emit.rrect(
                    thumb,
                    tokens.radius_switch_thumb_dp,
                    tokens.switch_off_thumb,
                    None,
                    0.0,
                );
                emit.rrect(
                    Rect::new(thumb.x + 4.0, thumb.y + 4.0, 4.0, 4.0),
                    1.0,
                    tokens.switch_off_track,
                    None,
                    0.0,
                );
            }
        }
    }

    // Entire row is clickable (>= 26 dp tall!).
    emit.zone(
        row_rect,
        label,
        CursorKind::Pointer,
        UiAction::ToggleSetting(toggle),
    );
}

fn health_led_color(tokens: &ThemeTokens, health: notchi_protocol::HookHealth) -> ColorRgba {
    match health {
        notchi_protocol::HookHealth::Healthy => tokens.success,
        notchi_protocol::HookHealth::Outdated | notchi_protocol::HookHealth::CliShadowWarning => {
            tokens.warning
        }
        notchi_protocol::HookHealth::Corrupt => tokens.error,
        notchi_protocol::HookHealth::Missing | notchi_protocol::HookHealth::Disabled => {
            tokens.text_dim
        }
    }
}

const fn health_label(health: notchi_protocol::HookHealth) -> &'static str {
    match health {
        notchi_protocol::HookHealth::Healthy => "Healthy",
        notchi_protocol::HookHealth::Outdated => "Outdated — click Install / Repair",
        notchi_protocol::HookHealth::CliShadowWarning => "CLI shadow warning — check hooks.json",
        notchi_protocol::HookHealth::Corrupt => "Corrupt config — click Install / Repair",
        notchi_protocol::HookHealth::Missing => "Not installed",
        notchi_protocol::HookHealth::Disabled => "Disabled",
    }
}

const fn sky_mode_label(mode: SkyMode) -> &'static str {
    match mode {
        SkyMode::AutoSolar => "Auto Solar",
        SkyMode::Dawn => "Dawn",
        SkyMode::Daylight => "Daylight",
        SkyMode::Sunset => "Sunset",
        SkyMode::Night => "Night",
        SkyMode::Cycle30m => "30m Cycle",
    }
}

fn fmt_mmss(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
}

fn fmt_compact_tokens(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.2}B", n as f64 / 1_000_000_000.0)
    } else if n >= 1_000_000 {
        format!("{:.2}M", n as f64 / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{:.1}K", n as f64 / 1_000.0)
    } else if n >= 1_000 {
        format!("{},{:03}", n / 1_000, n % 1_000)
    } else {
        n.to_string()
    }
}

fn short_model_display_name(raw: &str) -> &str {
    raw.strip_prefix("models/").unwrap_or(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notchi_protocol::{
        ActiveLyricFrame, Confidence, EventKind, HookEnvelope, LyricLine, LyricsMetadata,
        MediaSnapshot, ToolCategory, UsageRecord,
    };

    fn measurer() -> DeterministicTextMeasurer {
        DeterministicTextMeasurer
    }

    fn all_text(scene: &RenderScene) -> Vec<&str> {
        scene
            .primitives
            .iter()
            .filter_map(|p| match p {
                ScenePrimitive::TextRun(t) => Some(t.text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn closed_notch_modes_and_balanced_clips_hold() {
        let mut st = AppState::new(1920.0, 1.0);
        let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(built.scene.has_balanced_clips());
        assert_eq!(
            built.scene.hit_test.silhouette.top_radius_dp,
            CLOSED_TOP_RADIUS_DP
        );
        assert_eq!(built.scene.hit_test.extra_margin_dip, 0.0);

        // Expand click maps to UiAction::Expand.
        let cx = MAX_SURFACE_WIDTH_DP * 0.5;
        assert_eq!(built.action_at(cx, 16.0), Some(&UiAction::Expand));

        // Add Vietnamese lyric + playing media.
        st.media = Some(MediaSnapshot {
            track_key: "vn1".to_owned(),
            app_id: "chrome".to_owned(),
            title: "Em ơi đừng khóc".to_owned(),
            artist: "Test".to_owned(),
            duration_s: 210.0,
            position_s: 42.0,
            is_playing: true,
            playback_rate: 1.0,
            ..MediaSnapshot::default()
        });
        st.active_lyric = ActiveLyricFrame {
            line_index: Some(0),
            line_text: "Em ơi đừng khóc — ệ, ữ, ồ, ắ".to_owned(),
            metadata: LyricsMetadata {
                source: LyricSource::LrcLib,
                ..LyricsMetadata::default()
            },
            ..ActiveLyricFrame::default()
        };
        let scene = build_scene(&st, &measurer(), 2.0, 21.0);
        assert!(scene.has_balanced_clips());
        assert!(all_text(&scene)
            .iter()
            .any(|t| t.contains("Em ơi đừng khóc")));
    }

    #[test]
    fn all_4_expanded_tabs_have_balanced_clips_and_expected_sizes() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 1.0);
        st.springs.snap_all();

        for (tab, (ew, eh)) in [
            (ActiveTab::Notchi, (480.0, 420.0)),
            (ActiveTab::Lyrics, (560.0, 340.0)),
            (ActiveTab::Usage, (480.0, 400.0)),
            (ActiveTab::Settings, (480.0, 420.0)),
        ] {
            st.apply_action(UiAction::SwitchTab(tab), 2.0);
            st.springs.snap_all();
            let built = build_scene_with_actions(&st, &measurer(), 2.0, 18.0);
            assert!(
                built.scene.has_balanced_clips(),
                "unbalanced clips in {tab:?}"
            );
            assert_eq!(
                built.scene.hit_test.silhouette.top_radius_dp,
                OPEN_TOP_RADIUS_DP
            );
            assert_eq!(built.scene.hit_test.silhouette.width_dp, ew);
            assert_eq!(built.scene.hit_test.silhouette.height_dp, eh);
            assert_eq!(built.scene.hit_test.extra_margin_dip, OPEN_HIT_MARGIN_DP);
        }
    }

    #[test]
    fn mv_badge_hidden_when_zero_and_shown_when_positive_and_line_seek_dispatches() {
        let mut st = AppState::new(1920.0, 1.0);
        st.media = Some(MediaSnapshot {
            track_key: "mv1".to_owned(),
            title: "MV".to_owned(),
            artist: "Artist".to_owned(),
            is_playing: true,
            ..MediaSnapshot::default()
        });
        st.lyrics_lines = vec![
            LyricLine {
                time_s: 10.0,
                end_s: Some(14.0),
                text: "Line zero".to_owned(),
                words: vec![],
            },
            LyricLine {
                time_s: 14.0,
                end_s: Some(18.0),
                text: "Line one".to_owned(),
                words: vec![],
            },
        ];
        st.active_lyric = ActiveLyricFrame {
            line_index: Some(0),
            line_text: "Line zero".to_owned(),
            metadata: LyricsMetadata {
                source: LyricSource::LrcLib,
                mv_shifted: false,
                offtopic_total_s: 0.0,
                is_wide_art: true,
                ..LyricsMetadata::default()
            },
            ..ActiveLyricFrame::default()
        };
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Lyrics), 0.0);
        st.springs.snap_all();

        let hidden = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(!all_text(&hidden.scene)
            .iter()
            .any(|t| t.starts_with("MV +")));
        assert!(hidden
            .actions
            .values()
            .any(|a| *a == UiAction::SeekLyricLine(1)));

        // Enable positive SponsorBlock shift -> badge appears.
        st.active_lyric.metadata.mv_shifted = true;
        st.active_lyric.metadata.offtopic_total_s = 26.4;
        let shown = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(all_text(&shown.scene).contains(&"MV +26.4s"));

        // Bypass hides badge again.
        st.apply_action(UiAction::ToggleSponsorBlockBypass, 1.5);
        let bypassed = build_scene_with_actions(&st, &measurer(), 1.5, 12.0);
        assert!(!all_text(&bypassed.scene)
            .iter()
            .any(|t| t.starts_with("MV +")));
    }

    #[test]
    fn usage_tab_shows_honest_antigravity_label_never_zero_dollars() {
        let mut st = AppState::new(1920.0, 1.0);
        st.usage_records.push(UsageRecord {
            provider: AgentProvider::Antigravity,
            session_id: "ag-1".to_owned(),
            message_id: None,
            model: None,
            ts_ms: 0,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reported_cost_usd: None,
            tokens_available: false,
            tool_calls: 12,
        });
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Usage), 0.0);
        st.apply_action(
            UiAction::SetUsageProvider(Some(AgentProvider::Antigravity)),
            0.0,
        );
        st.springs.snap_all();

        let scene = build_scene(&st, &measurer(), 1.0, 12.0);
        let texts = all_text(&scene);
        assert!(texts.contains(&ANTIGRAVITY_USAGE_LABEL));
        assert!(!texts.iter().any(|t| t.contains("$0.00")));
    }

    #[test]
    fn collapse_sets_shrink_immediate_and_clears_keyboard_focus() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 0.0);
        st.apply_action(UiAction::FocusEmotionKeyInput, 0.0);
        assert!(st.wants_keyboard_focus);

        st.apply_action(UiAction::Collapse, 1.0);
        assert!(!st.wants_keyboard_focus);
        assert!(st.shrink_immediate_pending);
        let scene = build_scene(&st, &measurer(), 1.0, 12.0);
        assert!(scene.hit_test.shrink_immediate);
        assert!(!scene.wants_keyboard_focus);
    }

    #[test]
    fn settings_defaults_keep_netease_and_timedtext_off_and_expose_test_hook_and_v1_v2() {
        let mut st = AppState::new(1920.0, 1.0);
        assert!(!st.settings.netease_enabled);
        assert!(!st.settings.timedtext_enabled);
        assert!(!st.settings.uia_browser_url_enabled);

        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 0.0);
        st.springs.snap_all();
        let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(built.actions.values().any(|a| *a == UiAction::TestHook));
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::SetOpenCodeMode(OpenCodeModeOverride::V1)));
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::SetOpenCodeMode(OpenCodeModeOverride::V2)));
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::InstallAntigravityHooks));
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::InstallOpenCodePlugin));
    }

    #[test]
    fn frame_demand_emits_wake_at_for_line_synced_idle_lyrics() {
        let mut st = AppState::new(1920.0, 1.0);
        st.settings.reduced_motion = true;
        st.active_lyric = ActiveLyricFrame {
            line_index: Some(0),
            line_text: "Wait here".to_owned(),
            next_wakeup_s: Some(12.5),
            ..ActiveLyricFrame::default()
        };
        let scene = build_scene(&st, &measurer(), 5.0, 12.0);
        assert_eq!(scene.frame_demand, FrameDemand::WakeAt { mono_s: 12.5 });
    }

    #[test]
    fn notchi_tab_permission_banner_dispatches_dismiss() {
        let mut st = AppState::new(1920.0, 1.0);
        let env = HookEnvelope {
            v: 1,
            provider: AgentProvider::OpenCode,
            session_id: "oc-perm".to_owned(),
            event: EventKind::PermissionAsked,
            ts_ms: 1000,
            cwd: Some("C:\\repo".to_owned()),
            model: None,
            prompt_snippet: None,
            tool_name: Some("bash".to_owned()),
            tool_category: Some(ToolCategory::Exec),
            tool_call_id: Some("p1".to_owned()),
            tool_input_summary: Some("rm -rf dist".to_owned()),
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: Confidence::Exact,
            usage_hint: None,
        };
        st.ingest_envelope(&env, 1.0);
        st.apply_action(UiAction::Expand, 1.0);
        st.springs.snap_all();
        let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(built
            .actions
            .values()
            .any(|a| matches!(a, UiAction::DismissPermission(_))));
        assert!(built.scene.has_balanced_clips());
    }

    #[test]
    fn opencode_usage_rollup_uses_state_now_epoch_ms() {
        let now_ms = 1_798_649_400_000_u64;
        let mut st = AppState::new(1920.0, 1.0);
        st.set_now_epoch_ms(now_ms);
        st.usage_budget_usd = 10.0;
        st.usage_records.push(UsageRecord {
            provider: AgentProvider::OpenCode,
            session_id: "oc-real".to_owned(),
            message_id: Some("m1".to_owned()),
            model: Some("claude-sonnet-4".to_owned()),
            ts_ms: now_ms - 60_000,
            input_tokens: 1_000_000,
            output_tokens: 100_000,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reported_cost_usd: Some(4.50),
            tokens_available: true,
            tool_calls: 5,
        });

        assert!((st.collapsed_usage_ratio(st.now_epoch_ms) - 0.45).abs() < 1e-4);

        st.apply_action(UiAction::Expand, 1.0);
        st.springs.snap_all();
        let notchi_scene = build_scene(&st, &measurer(), 1.0, 12.0);
        assert!(all_text(&notchi_scene)
            .iter()
            .any(|t| t.contains("OpenCode $4.50")));

        st.apply_action(UiAction::SwitchTab(ActiveTab::Usage), 1.0);
        st.apply_action(
            UiAction::SetUsageProvider(Some(AgentProvider::OpenCode)),
            1.0,
        );
        st.springs.snap_all();
        let usage_scene = build_scene(&st, &measurer(), 1.0, 12.0);
        let texts = all_text(&usage_scene);
        assert!(texts.iter().any(|t| t.contains("OpenCode Spend: $4.50")));
        assert!(texts.iter().any(|t| t.contains("1.10M tok")));
        assert!(texts.iter().any(|t| t.contains("claude-sonnet-4")));
    }

    #[test]
    fn design_style_serde_roundtrip_and_tolerant_fallback() {
        use serde::de::value::{Error as DeError, StrDeserializer, UnitDeserializer};
        use serde::Deserialize;

        let de_str = |s: &str| {
            let d: StrDeserializer<'_, DeError> = StrDeserializer::new(s);
            DesignStyle::deserialize(d).ok()
        };
        assert_eq!(de_str("google"), Some(DesignStyle::Google));
        assert_eq!(de_str("anthropic"), Some(DesignStyle::Anthropic));
        assert_eq!(de_str("ANTHROPIC"), Some(DesignStyle::Anthropic));
        assert_eq!(de_str("future_material_9"), Some(DesignStyle::Google));
        assert_eq!(de_str(""), Some(DesignStyle::Google));

        let unit: UnitDeserializer<DeError> = UnitDeserializer::new();
        assert_eq!(
            DesignStyle::deserialize(unit).ok(),
            Some(DesignStyle::Google)
        );
        assert_eq!(DesignStyle::Google.toggled(), DesignStyle::Anthropic);
        assert_eq!(DesignStyle::Anthropic.toggled(), DesignStyle::Google);
    }

    #[test]
    fn dual_theme_scenes_differ_in_fonts_colors_and_radii() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Usage), 0.0);
        st.springs.snap_all();
        let google_scene = build_scene(&st, &measurer(), 1.0, 21.0);

        st.apply_action(UiAction::ToggleDesignStyle, 0.5);
        assert_eq!(st.settings.design_style, DesignStyle::Anthropic);
        let effects = st.drain_host_effects();
        assert!(effects.contains(&crate::app_state::HostEffect::PersistSettings));
        let anthropic_scene = build_scene(&st, &measurer(), 1.0, 21.0);

        let shell_fill = |s: &RenderScene| {
            s.primitives.iter().find_map(|p| match p {
                ScenePrimitive::NotchSilhouetteFill { fill, .. } => Some(*fill),
                _ => None,
            })
        };
        assert_ne!(shell_fill(&google_scene), shell_fill(&anthropic_scene));

        let g_has_display = google_scene.primitives.iter().any(|p| {
            matches!(p, ScenePrimitive::TextRun(t) if t.font_family == FontFamily::UiSansDisplay)
        });
        let a_has_serif = anthropic_scene.primitives.iter().any(
            |p| matches!(p, ScenePrimitive::TextRun(t) if t.font_family == FontFamily::UiSerif),
        );
        assert!(g_has_display, "Google scene must use UiSansDisplay");
        assert!(a_has_serif, "Anthropic scene must use UiSerif");

        let g_hero_r = google_scene.primitives.iter().find_map(|p| match p {
            ScenePrimitive::RoundedRect {
                rect, radius_dp, ..
            } if (rect.h - 72.0).abs() < 0.1 => Some(*radius_dp),
            _ => None,
        });
        let a_hero_r = anthropic_scene.primitives.iter().find_map(|p| match p {
            ScenePrimitive::RoundedRect {
                rect, radius_dp, ..
            } if (rect.h - 72.0).abs() < 0.1 => Some(*radius_dp),
            _ => None,
        });
        assert_eq!(g_hero_r, Some(16.0));
        assert_eq!(a_hero_r, Some(10.0));
    }

    #[test]
    fn header_controls_do_not_overlap_at_480_and_560() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 0.0);
        for tab in [ActiveTab::Notchi, ActiveTab::Lyrics] {
            st.apply_action(UiAction::SwitchTab(tab), 0.0);
            st.springs.snap_all();
            let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
            let header_zones: Vec<&HitZone> = built
                .scene
                .hit_test
                .zones
                .iter()
                .filter(|z| z.rect.y < EXPANDED_HEADER_H_DP)
                .collect();
            assert!(
                header_zones.len() >= 8,
                "expected all header controls present"
            );
            for i in 0..header_zones.len() {
                for j in (i + 1)..header_zones.len() {
                    let a = header_zones[i].rect;
                    let b = header_zones[j].rect;
                    let overlaps = a.x < b.right() - 0.1
                        && a.right() > b.x + 0.1
                        && a.y < b.bottom() - 0.1
                        && a.bottom() > b.y + 0.1;
                    assert!(
                        !overlaps,
                        "header overlap in {tab:?}: {:?} vs {:?}",
                        header_zones[i], header_zones[j]
                    );
                }
            }
            assert!(built
                .actions
                .values()
                .any(|a| *a == UiAction::ToggleDesignStyle));
        }
    }

    #[test]
    fn settings_hit_zones_are_clipped_out_when_scrolled_above_viewport() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 0.0);
        st.springs.snap_all();
        st.apply_action(UiAction::ScrollVertical { delta_dp: 200.0 }, 0.0);
        assert!(st.settings_scroll_dp > 100.0);

        let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(built.scene.has_balanced_clips());
        let viewport_top = EXPANDED_HEADER_H_DP + 4.0;
        for z in &built.scene.hit_test.zones {
            if let Some(action) = built.actions.get(&z.id) {
                let is_header = matches!(
                    action,
                    UiAction::TogglePin
                        | UiAction::ToggleMute
                        | UiAction::BackFromSubagent
                        | UiAction::SwitchTab(_)
                        | UiAction::ToggleDesignStyle
                        | UiAction::Collapse
                );
                if !is_header {
                    assert!(
                        z.rect.y >= viewport_top - 0.01,
                        "scrolled control leaked into header: {:?} at y={}",
                        z.label,
                        z.rect.y
                    );
                }
            }
        }
        assert!(
            !built
                .actions
                .values()
                .any(|a| matches!(a, UiAction::SetDesignStyle(_))),
            "top style preview card scrolled above viewport must not emit HitZones"
        );
    }

    #[test]
    fn all_interactive_hit_zones_meet_24dp_min_height() {
        let mut st = AppState::new(1920.0, 1.0);
        st.media = Some(MediaSnapshot {
            track_key: "t-hit".to_owned(),
            title: "Song".to_owned(),
            artist: "Artist".to_owned(),
            duration_s: 180.0,
            is_playing: true,
            ..MediaSnapshot::default()
        });
        st.active_lyric.metadata.mv_shifted = true;
        st.active_lyric.metadata.offtopic_total_s = 12.0;
        st.apply_action(UiAction::Expand, 0.0);
        for tab in ActiveTab::ALL {
            st.apply_action(UiAction::SwitchTab(tab), 0.0);
            st.springs.snap_all();
            let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
            for z in &built.scene.hit_test.zones {
                assert!(
                    z.rect.h >= MIN_HIT_TARGET_DP - 0.01,
                    "hit zone {:?} in {tab:?} too short: {} dp",
                    z.label,
                    z.rect.h
                );
            }
        }
    }

    #[test]
    fn vietnamese_stacked_diacritics_have_sufficient_line_height_headroom() {
        let mut st = AppState::new(1920.0, 1.0);
        st.media = Some(MediaSnapshot {
            track_key: "vn-diacritics".to_owned(),
            title: "Ể Ử Ặ Ệ Ỗ Ắ".to_owned(),
            artist: "Đường Nguyễn Hưởng".to_owned(),
            is_playing: true,
            ..MediaSnapshot::default()
        });
        st.lyrics_lines = vec![LyricLine {
            time_s: 0.0,
            end_s: Some(5.0),
            text: "Ể Ử Ặ Ệ Ỗ Ắ — Đêm buồn tỉnh lẻ".to_owned(),
            words: vec![],
        }];
        st.active_lyric = ActiveLyricFrame {
            line_index: Some(0),
            line_text: "Ể Ử Ặ Ệ Ỗ Ắ — Đêm buồn tỉnh lẻ".to_owned(),
            ..ActiveLyricFrame::default()
        };
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Lyrics), 0.0);
        st.springs.snap_all();

        for (style, min_mult, expected_fam) in [
            (DesignStyle::Google, 1.25_f32, FontFamily::UiSansDisplay),
            (DesignStyle::Anthropic, 1.32_f32, FontFamily::UiSerif),
        ] {
            st.apply_action(UiAction::SetDesignStyle(style), 0.5);
            let scene = build_scene(&st, &measurer(), 1.0, 12.0);
            let active_run = scene.primitives.iter().find_map(|p| match p {
                ScenePrimitive::TextRun(t) if t.text.contains("Đêm buồn tỉnh lẻ") => {
                    Some(t)
                }
                _ => None,
            });
            assert!(active_run.is_some());
            if let Some(t) = active_run {
                assert_eq!(t.font_family, expected_fam);
                assert!(
                    t.line_height_mult >= min_mult,
                    "{style:?} line_height_mult {} < {min_mult}",
                    t.line_height_mult
                );
                assert!(
                    t.rect.h >= t.font_size_dp * min_mult - 0.1,
                    "{style:?} box height {} too tight for {} dp em",
                    t.rect.h,
                    t.font_size_dp
                );
            }
        }
    }

    #[test]
    fn collapsed_notch_stays_dark_and_adapts_inner_accent() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::SetDesignStyle(DesignStyle::Google), 0.0);
        let g = build_scene(&st, &measurer(), 1.0, 12.0);
        st.apply_action(UiAction::SetDesignStyle(DesignStyle::Anthropic), 0.0);
        let a = build_scene(&st, &measurer(), 1.0, 12.0);

        let shell = |s: &RenderScene| {
            s.primitives.iter().find_map(|p| match p {
                ScenePrimitive::NotchSilhouetteFill { fill, .. } => Some(*fill),
                _ => None,
            })
        };
        if let (Some(gf), Some(af)) = (shell(&g), shell(&a)) {
            assert!(gf.r <= 20 && gf.g <= 20 && gf.b <= 24);
            assert!(af.r <= 20 && af.g <= 20 && af.b <= 24);
        }
        assert_ne!(
            tokens_for(DesignStyle::Google).collapsed_accent,
            tokens_for(DesignStyle::Anthropic).collapsed_accent
        );
    }

    #[test]
    fn settings_exposes_split_uninstall_actions_and_win_shift_n_hotkey() {
        let mut st = AppState::new(1920.0, 1.0);
        assert_eq!(st.settings.hotkey, "Win+Shift+N");
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 0.0);
        st.springs.snap_all();
        let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::UninstallAntigravityHooks));
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::UninstallOpenCodePlugin));
        assert!(built
            .actions
            .values()
            .any(|a| *a == UiAction::SetDesignStyle(DesignStyle::Anthropic)));

        st.apply_action(UiAction::UninstallOpenCodePlugin, 0.5);
        let effects = st.drain_host_effects();
        assert!(effects.contains(&crate::app_state::HostEffect::UninstallOpenCodePlugin));
        assert!(!effects.contains(&crate::app_state::HostEffect::UninstallAntigravityHooks));
    }

    #[test]
    fn color_popover_is_topmost_over_banner_and_feed() {
        let mut st = AppState::new(1920.0, 1.0);
        let env = HookEnvelope {
            v: 1,
            provider: AgentProvider::OpenCode,
            session_id: "oc-pop".to_owned(),
            event: EventKind::PermissionAsked,
            ts_ms: 1000,
            cwd: Some("C:\\repo".to_owned()),
            model: None,
            prompt_snippet: None,
            tool_name: Some("bash".to_owned()),
            tool_category: Some(ToolCategory::Exec),
            tool_call_id: Some("p1".to_owned()),
            tool_input_summary: Some("echo hi".to_owned()),
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: Confidence::Exact,
            usage_hint: None,
        };
        st.ingest_envelope(&env, 1.0);
        st.apply_action(UiAction::Expand, 1.0);
        st.apply_action(UiAction::ToggleColorPopover, 1.0);
        st.springs.snap_all();

        let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
        assert!(built.scene.has_balanced_clips());
        let swatch_zone = built
            .scene
            .hit_test
            .zones
            .iter()
            .find(|z| z.label.as_deref() == Some("swatch.0"));
        assert!(swatch_zone.is_some(), "swatch.0 must exist");
        if let Some(sz) = swatch_zone {
            let hit = built.action_at(sz.rect.center().x, sz.rect.bottom() - 2.0);
            assert!(
                matches!(hit, Some(UiAction::SetSessionColor { hue_slot: 0, .. })),
                "color popover swatch must win z-order over banner/feed, got {hit:?}"
            );
        }
    }

    #[test]
    fn settings_scroll_clamps_to_exact_max_with_zero_dead_overscroll() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 0.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 0.0);
        st.springs.snap_all();

        let expected_max = crate::app_state::SETTINGS_TOTAL_CONTENT_H_DP
            - crate::app_state::SETTINGS_VIEWPORT_H_DP;
        assert!((expected_max - 148.0).abs() < 0.01);

        st.apply_action(UiAction::ScrollVertical { delta_dp: 1000.0 }, 0.0);
        assert!((st.settings_scroll_dp - 148.0).abs() < 0.01);

        // Immediate upward scroll responds on the very first wheel notch (zero dead zone!).
        st.apply_action(UiAction::ScrollVertical { delta_dp: -10.0 }, 0.0);
        assert!((st.settings_scroll_dp - 138.0).abs() < 0.01);
    }

    #[test]
    fn all_tabs_and_styles_have_disjoint_text_bounds() {
        fn rects_overlap(a: Rect, b: Rect) -> bool {
            if a.w <= 0.0 || a.h <= 0.0 || b.w <= 0.0 || b.h <= 0.0 {
                return false;
            }
            let eps = 0.5_f32;
            a.x + eps < b.right()
                && b.x + eps < a.right()
                && a.y + eps < b.bottom()
                && b.y + eps < a.bottom()
        }

        let long_model =
            "anthropic/claude-sonnet-4-20250514-ultra-long-unspaced-model-identifier-0123456789";
        let long_title = "Very Long YouTube Official Music Video Title Without Any Short Break (4K Remastered) | Channel Name Official";

        for style in DesignStyle::ALL {
            let mut st = AppState::new(1920.0, 1.0);
            st.settings.design_style = style;
            st.now_epoch_ms = 1_760_000_000_000;
            st.media = Some(MediaSnapshot {
                track_key: "yt|test".to_owned(),
                app_id: "chrome.exe".to_owned(),
                title: long_title.to_owned(),
                artist: "Very Long Official Channel Name".to_owned(),
                album: None,
                duration_s: 315.0,
                position_s: 42.0,
                position_updated_mono_s: 1.0,
                is_playing: true,
                playback_rate: 1.0,
                kind: notchi_protocol::MediaKind::Audio,
                controls: notchi_protocol::MediaControls::default(),
                art_width: 320,
                art_height: 180,
                art_image_key: None,
                video_id: None,
            });
            st.usage_records.push(UsageRecord {
                provider: AgentProvider::Antigravity,
                session_id: "ag-long".to_owned(),
                message_id: Some("ag:1".to_owned()),
                model: Some(long_model.to_owned()),
                ts_ms: st.now_epoch_ms - 1_000,
                input_tokens: 123_456_789,
                output_tokens: 98_765_432,
                cache_read_tokens: 555_555_555,
                cache_write_tokens: 11_111_111,
                reported_cost_usd: None,
                tokens_available: true,
                tool_calls: 42,
            });
            st.set_status_toast(
                true,
                true,
                "Installing hooks & plugin — please wait…",
                1.0,
                10.0,
            );
            st.ingest_envelope(
                &HookEnvelope {
                    v: 1,
                    provider: AgentProvider::OpenCode,
                    session_id: "oc-very-long-session-name-0123456789".to_owned(),
                    event: EventKind::PermissionAsked,
                    ts_ms: st.now_epoch_ms,
                    cwd: Some("C:\\Users\\Dev\\VeryLongWorkspaceName".to_owned()),
                    model: Some(long_model.to_owned()),
                    prompt_snippet: None,
                    tool_name: Some("super_long_tool_name".to_owned()),
                    tool_category: Some(ToolCategory::Exec),
                    tool_call_id: Some("p1".to_owned()),
                    tool_input_summary: Some(
                        "echo a very very very long command line that must truncate cleanly"
                            .to_owned(),
                    ),
                    error: None,
                    subagent: None,
                    hook_pid: None,
                    daemon_started_ms: None,
                    confidence: Confidence::Exact,
                    usage_hint: None,
                },
                1.0,
            );

            // Closed notch check.
            st.expanded = false;
            st.springs.snap_all();
            let closed = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
            assert!(closed.scene.has_balanced_clips());
            let closed_runs: Vec<&TextRun> = closed
                .scene
                .primitives
                .iter()
                .filter_map(|p| match p {
                    ScenePrimitive::TextRun(t) => Some(t),
                    _ => None,
                })
                .collect();
            for i in 0..closed_runs.len() {
                for j in (i + 1)..closed_runs.len() {
                    assert!(
                        !rects_overlap(closed_runs[i].rect, closed_runs[j].rect),
                        "closed ({style:?}) text overlap: {:?} vs {:?}",
                        closed_runs[i].text,
                        closed_runs[j].text
                    );
                }
            }

            // Expanded tabs check.
            st.apply_action(UiAction::Expand, 1.0);
            for tab in ActiveTab::ALL {
                st.apply_action(UiAction::SwitchTab(tab), 1.0);
                st.springs.snap_all();
                let built = build_scene_with_actions(&st, &measurer(), 1.0, 12.0);
                assert!(built.scene.has_balanced_clips());
                let runs: Vec<&TextRun> = built
                    .scene
                    .primitives
                    .iter()
                    .filter_map(|p| match p {
                        ScenePrimitive::TextRun(t) => Some(t),
                        _ => None,
                    })
                    .collect();
                for i in 0..runs.len() {
                    for j in (i + 1)..runs.len() {
                        assert!(
                            !rects_overlap(runs[i].rect, runs[j].rect),
                            "tab {tab:?} ({style:?}) text overlap: {:?} ({:?}) vs {:?} ({:?})",
                            runs[i].text,
                            runs[i].rect,
                            runs[j].text,
                            runs[j].rect
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn antigravity_spend_and_uninstall_status_refresh_immediately() {
        let mut st = AppState::new(1920.0, 1.0);
        st.now_epoch_ms = 1_760_000_000_000;
        st.usage_records.push(UsageRecord {
            provider: AgentProvider::Antigravity,
            session_id: "ag-hist".to_owned(),
            message_id: Some("ag:hist:1".to_owned()),
            model: Some("gemini-4-neon-high".to_owned()),
            ts_ms: st.now_epoch_ms - 10_000,
            input_tokens: 1_000_000,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reported_cost_usd: None,
            tokens_available: true,
            tool_calls: 2,
        });
        st.apply_action(UiAction::Expand, 1.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Usage), 1.0);
        st.springs.snap_all();
        let all_scene = build_scene(&st, &measurer(), 1.0, 12.0);
        assert!(all_text(&all_scene)
            .iter()
            .any(|t| t.contains("Total Spend: $2.50")));

        st.apply_action(
            UiAction::SetUsageProvider(Some(AgentProvider::Antigravity)),
            1.0,
        );
        let ag_scene = build_scene(&st, &measurer(), 1.0, 12.0);
        assert!(all_text(&ag_scene)
            .iter()
            .any(|t| t.contains("Antigravity Spend: $2.50")));

        // Seed an active Antigravity session and stale Pass test result, then uninstall.
        st.ingest_envelope(
            &HookEnvelope {
                v: 1,
                provider: AgentProvider::Antigravity,
                session_id: "ag-live".to_owned(),
                event: EventKind::Thinking,
                ts_ms: st.now_epoch_ms,
                cwd: Some("C:\\repo".to_owned()),
                model: None,
                prompt_snippet: None,
                tool_name: None,
                tool_category: None,
                tool_call_id: None,
                tool_input_summary: None,
                error: None,
                subagent: None,
                hook_pid: None,
                daemon_started_ms: None,
                confidence: Confidence::Exact,
                usage_hint: None,
            },
            1.0,
        );
        assert!(!st.sm.sessions.is_empty());
        st.integrations.antigravity_health = notchi_protocol::HookHealth::Missing;
        st.integrations.last_test_hook_result = Some("Pass (1.2 ms)".to_owned());
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 1.0);
        st.springs.snap_all();
        let missing_scene = build_scene(&st, &measurer(), 1.0, 12.0);
        let missing_texts = all_text(&missing_scene);
        assert!(missing_texts.contains(&"Not installed"));
        assert!(!missing_texts.iter().any(|t| t.contains("Pass (1.2 ms)")));

        st.apply_action(UiAction::UninstallAntigravityHooks, 1.0);
        assert!(st.sm.sessions.is_empty());
        assert!(st.integrations.last_test_hook_result.is_none());
        assert!(st.integrations.antigravity_busy.is_some());
        let busy_scene = build_scene(&st, &measurer(), 1.0, 12.0);
        assert!(all_text(&busy_scene)
            .iter()
            .any(|t| t.contains("Uninstalling hooks…")));
    }
}
