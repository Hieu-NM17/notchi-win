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
    ActiveTab, AppState, OpenCodeModeOverride, SettingToggle, UiAction, CLOSED_NOTCH_HEIGHT_DP,
};
use crate::layout::{
    compute_closed_notch_layout, layout_lyrics_column_rows, layout_media_artwork, ClosedNotchMode,
    EQ_WIDTH_DP,
};
use crate::sky::{
    compute_sky_palette, layout_grass_blades, layout_mascot_lanes, ParentLaneInput, SkyMode,
    TerrainKind,
};
use crate::sprites::{
    fnv1a_64, snap_sprite_rect_dip, sprite_phase_offset_s, SpriteSheet, SpriteState, HUE_RAMPS,
    HUE_SLOT_COUNT,
};
use crate::state_machine::{ActivityKind, SleepRetirement};

/// Honest display label required by ADR-007 / Wave 3 brief for Antigravity usage.
pub const ANTIGRAVITY_USAGE_LABEL: &str = "Session / Tool Activity · Tokens N/A";

/// Shared top header bar height (`dp`) inside the expanded panel.
pub const EXPANDED_HEADER_H_DP: f32 = 36.0;

// Theme colors (straight sRGB RGBA).
const BG_NOTCH: ColorRgba = ColorRgba::new(10, 12, 18, 244);
const BG_CARD: ColorRgba = ColorRgba::new(24, 28, 40, 220);
const BG_CHIP: ColorRgba = ColorRgba::new(38, 44, 62, 235);
const BG_CHIP_ACTIVE: ColorRgba = ColorRgba::new(56, 189, 248, 230);
const BORDER_SUBTLE: ColorRgba = ColorRgba::new(255, 255, 255, 28);
const BORDER_ALERT: ColorRgba = ColorRgba::new(255, 69, 58, 220);
const TEXT_PRIMARY: ColorRgba = ColorRgba::new(245, 247, 252, 255);
const TEXT_MUTED: ColorRgba = ColorRgba::new(165, 174, 194, 255);
const TEXT_DIM: ColorRgba = ColorRgba::new(115, 124, 145, 255);
const ACCENT_CYAN: ColorRgba = ColorRgba::new(56, 189, 248, 255);
const ACCENT_EMERALD: ColorRgba = ColorRgba::new(16, 185, 129, 255);
const ACCENT_AMBER: ColorRgba = ColorRgba::new(255, 214, 10, 255);
const ACCENT_RED: ColorRgba = ColorRgba::new(255, 69, 58, 255);
const ACCENT_PURPLE: ColorRgba = ColorRgba::new(167, 139, 250, 255);
const ACCENT_WHITE: ColorRgba = ColorRgba::new(255, 255, 255, 255);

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
            FontFamily::UiSans => {
                if matches!(
                    ch,
                    ' ' | 'i' | 'l' | 'I' | '.' | ',' | ':' | ';' | '!' | '|'
                ) {
                    0.28
                } else if matches!(ch, 'm' | 'w' | 'M' | 'W') {
                    0.82
                } else {
                    0.56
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

struct SceneEmitter {
    primitives: Vec<ScenePrimitive>,
    zones: Vec<HitZone>,
    actions: BTreeMap<HitZoneId, UiAction>,
    next_zone_id: u32,
    clip_depth: usize,
}

impl SceneEmitter {
    fn new() -> Self {
        Self {
            primitives: Vec::with_capacity(128),
            zones: Vec::with_capacity(48),
            actions: BTreeMap::new(),
            next_zone_id: 1,
            clip_depth: 0,
        }
    }

    fn push_clip(&mut self, shape: ClipShape) {
        self.clip_depth += 1;
        self.primitives.push(ScenePrimitive::ClipPush(shape));
    }

    fn pop_clip(&mut self) {
        if self.clip_depth > 0 {
            self.clip_depth -= 1;
            self.primitives.push(ScenePrimitive::ClipPop);
        }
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
        let s = text.into();
        let text_id = fnv1a_64(key.as_bytes()) ^ fnv1a_64(s.as_bytes());
        self.primitives.push(ScenePrimitive::TextRun(TextRun {
            text_id,
            text: s,
            rect,
            font_family,
            font_size_dp,
            font_weight,
            line_height_mult: 1.25,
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
    ) -> HitZoneId {
        let id = HitZoneId(self.next_zone_id);
        self.next_zone_id = self.next_zone_id.saturating_add(1);
        self.zones.push(HitZone {
            id,
            rect,
            label: Some(label.into()),
            cursor,
        });
        self.actions.insert(id, action);
        id
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        rect: Rect,
        label: &str,
        fill: ColorRgba,
        border: Option<ColorRgba>,
        text_color: ColorRgba,
        font_size_dp: f32,
        action: UiAction,
    ) {
        self.rrect(
            rect,
            rect.h.min(10.0) * 0.45,
            fill,
            border,
            if border.is_some() { 1.0 } else { 0.0 },
        );
        self.text(
            label,
            label,
            Rect::new(rect.x + 4.0, rect.y + 1.0, (rect.w - 8.0).max(0.0), rect.h),
            FontFamily::UiSans,
            font_size_dp,
            600,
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

    fn usage_ring(&mut self, center: Point, diameter_dp: f32, ratio: f32, critical: bool) {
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
            ACCENT_RED
        } else if ratio >= 0.75 {
            ACCENT_AMBER
        } else {
            ACCENT_CYAN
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
    let mut emit = SceneEmitter::new();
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
    emit.primitives.push(ScenePrimitive::NotchSilhouetteFill {
        silhouette,
        fill: BG_NOTCH,
        border_color: Some(if has_alert {
            BORDER_ALERT
        } else {
            BORDER_SUBTLE
        }),
        border_width_dp: 1.0,
    });

    let mut mask_shapes = Vec::new();
    let left_x = center_x - body_w * 0.5;

    emit.push_clip(ClipShape::Silhouette(silhouette));
    if state.expanded {
        build_expanded_scene(
            &mut emit,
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
        build_closed_scene(&mut emit, state, measurer, center_x, mono_s);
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
    if state.settings.reduced_motion {
        if let Some(wake) = state.active_lyric.next_wakeup_s {
            if wake.is_finite() && wake > mono_s {
                return FrameDemand::WakeAt { mono_s: wake };
            }
        }
        return FrameDemand::Idle;
    }
    if state.springs.is_animating() || state.is_alert_preempt_active(mono_s) {
        return FrameDemand::Animate { fps: 60 };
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
                return FrameDemand::WakeAt { mono_s: wake };
            }
        }
        return FrameDemand::Animate { fps: 8 };
    }
    if !state.sm.sorted_surfaced_keys().is_empty() {
        return FrameDemand::Animate { fps: 4 };
    }
    if let Some(wake) = state.active_lyric.next_wakeup_s {
        if wake.is_finite() && wake > mono_s {
            return FrameDemand::WakeAt { mono_s: wake };
        }
    }
    FrameDemand::Idle
}

fn build_closed_scene(
    emit: &mut SceneEmitter,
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

    // Subtle 2 dp art-color progress hairline along bottom edge when playing media.
    if let Some(ref media) = state.media {
        if media.is_playing && media.duration_s > 0.0 && layout.mode != ClosedNotchMode::IdleMinimal
        {
            let ratio = (media.position_s / media.duration_s).clamp(0.0, 1.0) as f32;
            let bar_col = state
                .active_lyric
                .metadata
                .art_color_rgb
                .map_or(ACCENT_CYAN, |[r, g, b]| ColorRgba::new(r, g, b, 220));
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
        emit.text(
            "closed.clock",
            &state.clock_label,
            Rect::new(body_x + 12.0, 7.0, body_w - 40.0, 20.0),
            FontFamily::UiSans,
            12.5,
            600,
            TEXT_PRIMARY,
            TextAlign::Center,
            false,
        );
        // Subtle sleeping dot.
        emit.rrect(
            Rect::new(body_x + body_w - 22.0, 14.0, 6.0, 6.0),
            3.0,
            ColorRgba::new(147, 197, 253, 180),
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
            emit.rrect(thumb_rect, 4.0, BG_CHIP, Some(BORDER_SUBTLE), 1.0);
            emit.text(
                "closed.thumb_note",
                "♪",
                thumb_rect,
                FontFamily::UiSans,
                11.0,
                600,
                ACCENT_CYAN,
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
                let badge = Rect::new(x + 16.0, 20.0, 9.0, 9.0);
                emit.rrect(badge, 4.5, ACCENT_CYAN, Some(BG_NOTCH), 1.0);
                emit.text(
                    "closed.sub_badge",
                    format!("{badge_num}"),
                    Rect::new(badge.x, badge.y - 0.5, badge.w, badge.h),
                    FontFamily::UiSans,
                    7.5,
                    700,
                    BG_NOTCH,
                    TextAlign::Center,
                    false,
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

    // Alert `!` / `?` badge (NEVER hidden during AlertPreempt!).
    if layout.show_alert_badge {
        if layout.visible_mascots > 0 {
            x += 4.0;
        }
        let is_perm = state.sm.any_waiting_permission();
        let badge_rect = Rect::new(x, 9.0, 16.0, 16.0);
        emit.rrect(
            badge_rect,
            8.0,
            if is_perm { ACCENT_RED } else { ACCENT_AMBER },
            None,
            0.0,
        );
        emit.text(
            "closed.alert_bang",
            if is_perm { "!" } else { "?" },
            badge_rect,
            FontFamily::UiSans,
            11.0,
            700,
            if is_perm { ACCENT_WHITE } else { BG_NOTCH },
            TextAlign::Center,
            false,
        );
        x += 16.0;
    }

    // Center content: AlertPreempt banner, Live Lyric line, or Clock.
    let mid_x = x + 8.0;
    if let Some(ref alert_text) = layout.alert_text {
        let rect = Rect::new(mid_x, 7.0, layout.lyric_box_w_dp, 20.0);
        emit.push_clip(ClipShape::Rect(rect));
        emit.text(
            "closed.alert_text",
            alert_text,
            rect,
            FontFamily::UiSans,
            12.0,
            600,
            ColorRgba::new(255, 190, 185, 255),
            TextAlign::Left,
            true,
        );
        emit.pop_clip();
    } else if layout.show_lyrics {
        let lyric_rect = Rect::new(mid_x, 7.0, layout.lyric_box_w_dp, 20.0);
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
            measurer.measure_text_width(0xC105_ED01, &line_text, FontFamily::UiSans, 12.5, 600);
        let scroll_x = if text_w > layout.lyric_box_w_dp && !state.settings.reduced_motion {
            if state.active_lyric.word_span_utf16.is_some() {
                state.springs.lyric_pan_x.value as f32
            } else {
                let overflow = text_w - layout.lyric_box_w_dp;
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
            font_family: FontFamily::UiSans,
            font_size_dp: 12.5,
            font_weight: 600,
            line_height_mult: 1.35,
            color: if state.active_lyric.is_buffering {
                TEXT_MUTED
            } else {
                TEXT_PRIMARY
            },
            align: if text_w <= layout.lyric_box_w_dp {
                TextAlign::Center
            } else {
                TextAlign::Left
            },
            ellipsis: false,
            highlight_span_utf16: if state.active_lyric.is_buffering {
                None
            } else {
                state.active_lyric.word_span_utf16
            },
            highlight_color: Some(ACCENT_CYAN),
            highlight_progress: state.active_lyric.word_progress,
            scroll_offset_x_dp: scroll_x,
        }));
        emit.pop_clip();
    } else if layout.show_clock {
        emit.text(
            "closed.clock_agents",
            &state.clock_label,
            Rect::new(mid_x, 7.0, 44.0, 20.0),
            FontFamily::UiSans,
            12.0,
            600,
            TEXT_PRIMARY,
            TextAlign::Center,
            false,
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
        emit.usage_ring(center, layout.ring_diameter_dp, ratio, crit);
        right_x -= 6.0;
    }

    if layout.show_eq {
        right_x -= EQ_WIDTH_DP;
        draw_equalizer_bars(
            emit,
            right_x,
            layout.height_dp * 0.5,
            state.active_lyric.is_buffering,
            state.settings.reduced_motion,
            state
                .active_lyric
                .metadata
                .art_color_rgb
                .map_or(ACCENT_CYAN, |[r, g, b]| ColorRgba::new(r, g, b, 255)),
            mono_s,
        );
    }
}

fn draw_equalizer_bars(
    emit: &mut SceneEmitter,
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
            if is_buffering { TEXT_DIM } else { color },
            None,
            0.0,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn build_expanded_scene(
    emit: &mut SceneEmitter,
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
    draw_expanded_header(emit, state, left_x, body_w);

    let content_y = EXPANDED_HEADER_H_DP + 4.0;
    let content_h = (body_h - content_y - 8.0).max(0.0);
    let content_rect = Rect::new(
        left_x + 16.0,
        content_y,
        (body_w - 32.0).max(0.0),
        content_h,
    );

    match state.active_tab {
        ActiveTab::Notchi => {
            build_tab_notchi(emit, state, content_rect, mono_s, local_hour, mask_shapes)
        }
        ActiveTab::Lyrics => build_tab_lyrics(emit, state, measurer, content_rect, mono_s),
        ActiveTab::Usage => build_tab_usage(emit, state, content_rect),
        ActiveTab::Settings => build_tab_settings(emit, state, content_rect),
    }
}

fn draw_expanded_header(emit: &mut SceneEmitter, state: &AppState, left_x: f32, body_w: f32) {
    let y = 7.0;
    let h = 24.0;

    // Left controls: Pin + Mute (or <- Back when drilled into subagent).
    let pin_rect = Rect::new(left_x + 32.0, y, 26.0, h);
    emit.button(
        pin_rect,
        if state.pinned { "P*" } else { "P" },
        if state.pinned {
            BG_CHIP_ACTIVE
        } else {
            BG_CHIP
        },
        Some(BORDER_SUBTLE),
        if state.pinned { BG_NOTCH } else { TEXT_PRIMARY },
        10.5,
        UiAction::TogglePin,
    );

    let second_left = Rect::new(left_x + 62.0, y, 28.0, h);
    if state.drilled_subagent.is_some() {
        emit.button(
            second_left,
            "←",
            BG_CHIP,
            Some(BORDER_SUBTLE),
            TEXT_PRIMARY,
            11.0,
            UiAction::BackFromSubagent,
        );
    } else {
        emit.button(
            second_left,
            if state.settings.muted { "M×" } else { "♪" },
            if state.settings.muted {
                ColorRgba::new(120, 40, 40, 220)
            } else {
                BG_CHIP
            },
            Some(BORDER_SUBTLE),
            TEXT_PRIMARY,
            10.5,
            UiAction::ToggleMute,
        );
    }

    // Center segmented tab capsule.
    let pill_w = 244.0_f32.min((body_w - 190.0).max(160.0));
    let pill_x = left_x + (body_w - pill_w) * 0.5;
    let pill_rect = Rect::new(pill_x, y, pill_w, h);
    emit.rrect(
        pill_rect,
        12.0,
        ColorRgba::new(20, 24, 34, 240),
        Some(BORDER_SUBTLE),
        1.0,
    );

    let tab_w = (pill_w - 6.0) / 4.0;
    let playing = state.media.as_ref().is_some_and(|m| m.is_playing);
    let unhealthy = !state.integrations.antigravity_health.is_healthy()
        || !state.integrations.opencode_health.is_healthy()
        || state.integrations.stale_antigravity_cli_warning;

    for tab in ActiveTab::ALL {
        let tx = pill_x + 3.0 + (tab.index() as f32) * tab_w;
        let t_rect = Rect::new(tx, y + 2.0, tab_w, h - 4.0);
        let active = state.active_tab == tab;
        emit.button(
            t_rect,
            tab.label(),
            if active {
                BG_CHIP_ACTIVE
            } else {
                ColorRgba::TRANSPARENT
            },
            None,
            if active { BG_NOTCH } else { TEXT_MUTED },
            10.5,
            UiAction::SwitchTab(tab),
        );
        // Status dots.
        let dot_color = match tab {
            ActiveTab::Notchi if state.sm.any_waiting_permission() => Some(ACCENT_RED),
            ActiveTab::Notchi if state.sm.any_asking_question() => Some(ACCENT_AMBER),
            ActiveTab::Lyrics if playing => Some(ACCENT_CYAN),
            ActiveTab::Settings if unhealthy => Some(ACCENT_AMBER),
            _ => None,
        };
        if let Some(dc) = dot_color {
            emit.rrect(
                Rect::new(t_rect.right() - 8.0, t_rect.y + 3.0, 5.0, 5.0),
                2.5,
                dc,
                None,
                0.0,
            );
        }
    }

    // Right close button.
    let close_rect = Rect::new(left_x + body_w - 58.0, y, 26.0, h);
    emit.button(
        close_rect,
        "×",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        12.0,
        UiAction::Collapse,
    );
}

fn build_tab_notchi(
    emit: &mut SceneEmitter,
    state: &AppState,
    rect: Rect,
    mono_s: f64,
    local_hour: f32,
    mask_shapes: &mut Vec<ClipShape>,
) {
    // 1. Grass Island header (112 dp tall).
    let island_h = 112.0_f32.min(rect.h);
    let island_rect = Rect::new(rect.x, rect.y, rect.w, island_h);
    let sky = compute_sky_palette(
        state.settings.sky_mode,
        state.settings.terrain,
        local_hour,
        mono_s,
    );
    emit.push_clip(ClipShape::RoundedRect {
        rect: island_rect,
        radius_dp: 12.0,
    });
    emit.primitives.push(ScenePrimitive::LinearGradient {
        rect: island_rect,
        radius_dp: 12.0,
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
            ColorRgba::new(241, 245, 249, 235),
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
                    ACCENT_AMBER,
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

        // Hover / status bubble pill above selected mascot.
        if state.sm.selected_session.as_ref() == Some(key) {
            let bubble = Rect::new(
                lane.bubble_anchor_x - 36.0,
                (lane.bubble_anchor_y - 16.0).max(island_rect.y + 4.0),
                72.0,
                15.0,
            );
            emit.rrect(
                bubble,
                7.5,
                ColorRgba::new(10, 12, 18, 210),
                Some(BORDER_SUBTLE),
                1.0,
            );
            emit.text(
                "island.bubble",
                rec.displayed_state.as_str(),
                bubble,
                FontFamily::UiSans,
                9.0,
                600,
                TEXT_PRIMARY,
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
            emit.rrect(pill, 7.0, BG_CHIP, None, 0.0);
            emit.text(
                "island.mini_overflow",
                format!("+{}", lane.overflow_minis),
                pill,
                FontFamily::UiSans,
                9.0,
                700,
                TEXT_PRIMARY,
                TextAlign::Center,
                false,
            );
        }
    }

    if overflow_parents > 0 {
        let badge = Rect::new(island_rect.right() - 34.0, island_rect.y + 8.0, 26.0, 16.0);
        emit.rrect(badge, 8.0, BG_CHIP, Some(BORDER_SUBTLE), 1.0);
        emit.text(
            "island.parent_overflow",
            format!("+{overflow_parents}"),
            badge,
            FontFamily::UiSans,
            10.0,
            700,
            TEXT_PRIMARY,
            TextAlign::Center,
            false,
        );
    }

    // Island-only toggle chevron in bottom-right of island.
    let chev = Rect::new(
        island_rect.right() - 28.0,
        island_rect.bottom() - 22.0,
        22.0,
        18.0,
    );
    emit.button(
        chev,
        if state.island_only { "▼" } else { "▲" },
        ColorRgba::new(10, 12, 18, 175),
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        9.5,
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
                let chip_w = 104.0_f32.min((rect.w - 12.0) / 4.0);
                let active = state.sm.selected_session.as_ref() == Some(key);
                let prov_tag = match rec.key.provider {
                    AgentProvider::Antigravity => "AG",
                    AgentProvider::OpenCode => "OC",
                };
                let chip = Rect::new(sx, y, chip_w, 22.0);
                emit.button(
                    chip,
                    &format!("{prov_tag} · {}", rec.workspace_label),
                    if active {
                        ColorRgba::new(56, 189, 248, 70)
                    } else {
                        BG_CHIP
                    },
                    Some(if active { ACCENT_CYAN } else { BORDER_SUBTLE }),
                    TEXT_PRIMARY,
                    10.0,
                    UiAction::SelectSession(key.clone()),
                );
                let dot_rgba = HUE_RAMPS[(rec.hue_slot as usize) % HUE_SLOT_COUNT][1];
                emit.rrect(
                    Rect::new(chip.x + 5.0, chip.y + 8.0, 6.0, 6.0),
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
        y += 28.0;
    }

    // 3. Active session header + Jump to Window + color dot popover.
    if let Some(rec) = state.sm.active_session() {
        let dot_rgba = HUE_RAMPS[(rec.hue_slot as usize) % HUE_SLOT_COUNT][1];
        let dot_rect = Rect::new(rect.x, y + 5.0, 14.0, 14.0);
        emit.rrect(
            dot_rect,
            7.0,
            ColorRgba::new(dot_rgba[0], dot_rgba[1], dot_rgba[2], 255),
            Some(TEXT_PRIMARY),
            1.0,
        );
        emit.zone(
            dot_rect,
            "session.color_dot",
            CursorKind::Pointer,
            UiAction::ToggleColorPopover,
        );

        let branch = rec.git_branch.as_deref().unwrap_or("main");
        emit.text(
            "session.title",
            format!(
                "{}  ·  {}  ({})",
                rec.key.provider.display_name(),
                rec.workspace_label,
                branch
            ),
            Rect::new(rect.x + 22.0, y + 2.0, rect.w - 134.0, 20.0),
            FontFamily::UiSans,
            11.5,
            600,
            TEXT_PRIMARY,
            TextAlign::Left,
            true,
        );
        let jump_rect = Rect::new(rect.right() - 104.0, y, 104.0, 22.0);
        emit.button(
            jump_rect,
            "Jump to Window",
            BG_CHIP,
            Some(BORDER_SUBTLE),
            TEXT_PRIMARY,
            10.0,
            UiAction::JumpToWindow(rec.key.clone()),
        );

        // Color popover if open.
        if state.color_popover_open {
            let pop = Rect::new(rect.x, y + 24.0, 136.0, 26.0);
            mask_shapes.push(ClipShape::RoundedRect {
                rect: pop,
                radius_dp: 8.0,
            });
            emit.rrect(pop, 8.0, BG_NOTCH, Some(BORDER_SUBTLE), 1.0);
            for (slot, ramp) in HUE_RAMPS.iter().enumerate() {
                let c = ramp[1];
                let sw = Rect::new(pop.x + 8.0 + (slot as f32) * 20.0, pop.y + 6.0, 14.0, 14.0);
                emit.rrect(sw, 7.0, ColorRgba::new(c[0], c[1], c[2], 255), None, 0.0);
                emit.zone(
                    sw,
                    format!("swatch.{slot}"),
                    CursorKind::Pointer,
                    UiAction::SetSessionColor {
                        key: rec.key.clone(),
                        hue_slot: slot as u8,
                    },
                );
            }
        }
        y += 30.0;

        // Permission / Question / Soft LongWaitHint banner.
        if rec.derived_state == NotchiState::WaitingPermission {
            let stale = rec.is_permission_stale(mono_s);
            let banner = Rect::new(rect.x, y, rect.w, 38.0);
            emit.rrect(
                banner,
                8.0,
                ColorRgba::new(110, 26, 26, 210),
                Some(ACCENT_RED),
                1.0,
            );
            let msg = rec.active_alert_summary().unwrap_or("Permission required");
            let label = if stale {
                format!("Stale (30m+): {msg}")
            } else {
                format!("Waiting permission: {msg}")
            };
            emit.text(
                "notchi.perm_banner",
                truncate_grapheme_ellipsis(&label, 42),
                Rect::new(banner.x + 10.0, banner.y + 9.0, banner.w - 92.0, 20.0),
                FontFamily::UiSans,
                11.0,
                600,
                TEXT_PRIMARY,
                TextAlign::Left,
                true,
            );
            emit.button(
                Rect::new(banner.right() - 74.0, banner.y + 8.0, 64.0, 22.0),
                "Dismiss",
                ACCENT_RED,
                None,
                ACCENT_WHITE,
                10.0,
                UiAction::DismissPermission(rec.key.clone()),
            );
            y += 44.0;
        } else if rec.long_wait_hint {
            let hint = Rect::new(rect.x, y, rect.w, 24.0);
            emit.rrect(
                hint,
                6.0,
                ColorRgba::new(88, 68, 12, 180),
                Some(ACCENT_AMBER),
                1.0,
            );
            emit.text(
                "notchi.long_wait",
                "Long wait (>15 s) — check terminal/IDE",
                Rect::new(hint.x + 8.0, hint.y + 3.0, hint.w - 16.0, 18.0),
                FontFamily::UiSans,
                10.5,
                500,
                ACCENT_AMBER,
                TextAlign::Left,
                true,
            );
            y += 30.0;
        }

        // 4. Scrollable live Activity Feed.
        let footer_h = 26.0;
        let feed_h = (rect.bottom() - y - footer_h - 6.0).max(40.0);
        let feed_rect = Rect::new(rect.x, y, rect.w, feed_h);
        emit.rrect(feed_rect, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
        emit.push_clip(ClipShape::RoundedRect {
            rect: feed_rect,
            radius_dp: 8.0,
        });

        let mut row_y = feed_rect.y + 6.0 - state.feed_scroll_dp;
        for entry in rec.activity.iter().rev().take(12) {
            if row_y > feed_rect.bottom() {
                break;
            }
            let (tag, col) = match &entry.kind {
                ActivityKind::Prompt => ("YOU", ACCENT_CYAN),
                ActivityKind::Tool { name, failed, .. } => (
                    name.as_str(),
                    if *failed { ACCENT_RED } else { ACCENT_EMERALD },
                ),
                ActivityKind::AssistantReply => ("BOT", ACCENT_PURPLE),
                ActivityKind::Subagent { role, .. } => (role.as_str(), ACCENT_CYAN),
                ActivityKind::PermissionAlert { .. } => ("PERM", ACCENT_RED),
                ActivityKind::QuestionPrompt { .. } => ("ASK", ACCENT_AMBER),
                ActivityKind::Error => ("ERR", ACCENT_RED),
            };
            let row = Rect::new(feed_rect.x + 8.0, row_y, feed_rect.w - 16.0, 22.0);
            emit.rrect(
                Rect::new(row.x, row.y + 3.0, 48.0, 16.0),
                4.0,
                ColorRgba::new(col.r, col.g, col.b, 48),
                None,
                0.0,
            );
            emit.text(
                "feed.tag",
                tag,
                Rect::new(row.x + 2.0, row.y + 3.0, 44.0, 16.0),
                FontFamily::UiMono,
                9.5,
                600,
                col,
                TextAlign::Center,
                true,
            );
            emit.text(
                "feed.summary",
                &entry.summary,
                Rect::new(row.x + 56.0, row.y + 2.0, row.w - 58.0, 18.0),
                FontFamily::UiSans,
                11.0,
                400,
                TEXT_PRIMARY,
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
                FontFamily::UiSans,
                11.5,
                400,
                TEXT_DIM,
                TextAlign::Center,
                false,
            );
        }
        emit.pop_clip();
    } else {
        let empty = Rect::new(rect.x, y + 12.0, rect.w, 80.0);
        emit.rrect(empty, 10.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
        emit.text(
            "notchi.no_sessions",
            "No active Antigravity or OpenCode sessions yet",
            empty,
            FontFamily::UiSans,
            12.0,
            500,
            TEXT_MUTED,
            TextAlign::Center,
            false,
        );
    }

    // 5. Mini usage footer.
    let footer = Rect::new(rect.x, rect.bottom() - 24.0, rect.w, 22.0);
    let oc_rollup = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        notchi_protocol::CostWindow::Today,
        state.now_epoch_ms,
        Some(AgentProvider::OpenCode),
        None,
    );
    let footer_txt = if let Some(usd) = oc_rollup.total_cost_usd {
        format!("Today · OpenCode ${usd:.2} · Antigravity Tokens N/A")
    } else {
        "Today · OpenCode — · Antigravity Tokens N/A".to_owned()
    };
    emit.button(
        footer,
        &footer_txt,
        BG_CARD,
        Some(BORDER_SUBTLE),
        TEXT_MUTED,
        10.5,
        UiAction::SwitchTab(ActiveTab::Usage),
    );
}

fn build_tab_lyrics(
    emit: &mut SceneEmitter,
    state: &AppState,
    measurer: &dyn TextMeasurer,
    rect: Rect,
    _mono_s: f64,
) {
    let left_w = 252.0_f32;
    let divider_x = rect.x + left_w + 8.0;
    let right_x = divider_x + 12.0;
    let right_w = (rect.right() - right_x).max(160.0);

    // Left Pane: 16:9 MV vs 1:1 album art detection.
    let is_wide = state.active_lyric.metadata.is_wide_art;
    let (art_rect, fit_mode, src_crop) =
        layout_media_artwork(is_wide, rect.x, rect.y + 4.0, left_w);
    if let Some(ref key) = state.media.as_ref().and_then(|m| m.art_image_key.clone()) {
        emit.primitives.push(ScenePrimitive::ImageBlit(ImageBlit {
            image_key: key.clone(),
            dest: art_rect,
            src_crop,
            fit: fit_mode,
            corner_radius_dp: 10.0,
            rotation_deg: 0.0,
            opacity: 1.0,
        }));
    } else {
        emit.rrect(art_rect, 10.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
        emit.text(
            "lyrics.art_placeholder",
            if is_wide { "16:9 MV" } else { "1:1 ART" },
            art_rect,
            FontFamily::UiMono,
            10.5,
            600,
            TEXT_DIM,
            TextAlign::Center,
            false,
        );
    }

    let (title_rect, artist_rect, badges_y) = if is_wide {
        (
            Rect::new(rect.x, art_rect.bottom() + 8.0, left_w, 22.0),
            Rect::new(rect.x, art_rect.bottom() + 30.0, left_w, 18.0),
            art_rect.bottom() + 52.0,
        )
    } else {
        let tx = art_rect.right() + 10.0;
        let tw = (left_w - 98.0).max(80.0);
        (
            Rect::new(tx, rect.y + 18.0, tw, 24.0),
            Rect::new(tx, rect.y + 44.0, tw, 20.0),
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
    emit.text(
        "lyrics.title",
        title,
        title_rect,
        FontFamily::UiSans,
        13.5,
        700,
        TEXT_PRIMARY,
        TextAlign::Left,
        true,
    );
    emit.text(
        "lyrics.artist",
        artist,
        artist_rect,
        FontFamily::UiSans,
        11.5,
        400,
        TEXT_MUTED,
        TextAlign::Left,
        true,
    );

    // Badges row: Source badge + conditional MV +Xs SponsorBlock badge (HIDDEN when 0.0!).
    let mut bx = rect.x;
    let src_label = match state.active_lyric.metadata.source {
        LyricSource::YouTubeCaptions => "YT Captions",
        other => other.badge_label(),
    };
    let src_rect = Rect::new(bx, badges_y, 76.0, 18.0);
    emit.rrect(src_rect, 5.0, BG_CHIP, Some(BORDER_SUBTLE), 1.0);
    emit.text(
        "lyrics.source_badge",
        src_label,
        src_rect,
        FontFamily::UiMono,
        9.5,
        600,
        ACCENT_CYAN,
        TextAlign::Center,
        false,
    );
    bx += 82.0;

    if state.show_mv_badge() {
        let mv_s = state.active_lyric.metadata.offtopic_total_s;
        let mv_label = format!("MV +{mv_s:.1}s");
        let mv_rect = Rect::new(bx, badges_y, 74.0, 18.0);
        emit.button(
            mv_rect,
            &mv_label,
            ColorRgba::new(16, 185, 129, 60),
            Some(ACCENT_EMERALD),
            ACCENT_EMERALD,
            9.5,
            UiAction::ToggleSponsorBlockBypass,
        );
    }

    // Seekable progress bar.
    let prog_y = badges_y + 32.0;
    let dur = state.media.as_ref().map_or(0.0, |m| m.duration_s);
    let pos = state.media.as_ref().map_or(0.0, |m| m.position_s);
    let ratio = if dur > 0.0 {
        (pos / dur).clamp(0.0, 1.0) as f32
    } else {
        0.0
    };
    let track_rect = Rect::new(rect.x, prog_y, left_w, 4.0);
    emit.rrect(
        track_rect,
        2.0,
        ColorRgba::new(255, 255, 255, 42),
        None,
        0.0,
    );
    emit.rrect(
        Rect::new(rect.x, prog_y, left_w * ratio, 4.0),
        2.0,
        ACCENT_CYAN,
        None,
        0.0,
    );
    emit.zone(
        Rect::new(rect.x, prog_y - 5.0, left_w, 14.0),
        "lyrics.seek_bar",
        CursorKind::ResizeHorizontal,
        UiAction::SeekSeconds((dur * 0.5).max(0.0)),
    );
    emit.text(
        "lyrics.pos_time",
        fmt_mmss(pos),
        Rect::new(rect.x, prog_y + 7.0, 56.0, 16.0),
        FontFamily::UiMono,
        10.0,
        500,
        TEXT_MUTED,
        TextAlign::Left,
        false,
    );
    emit.text(
        "lyrics.dur_time",
        format!("-{}", fmt_mmss((dur - pos).max(0.0))),
        Rect::new(rect.x + left_w - 60.0, prog_y + 7.0, 60.0, 16.0),
        FontFamily::UiMono,
        10.0,
        500,
        TEXT_MUTED,
        TextAlign::Right,
        false,
    );

    // Transport buttons + Focus Browser.
    let tr_y = prog_y + 30.0;
    emit.button(
        Rect::new(rect.x, tr_y, 38.0, 26.0),
        "Prev",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        10.5,
        UiAction::MediaCommand(MediaCommand::Prev),
    );
    let playing = state.media.as_ref().is_some_and(|m| m.is_playing);
    emit.button(
        Rect::new(rect.x + 44.0, tr_y, 58.0, 26.0),
        if playing { "Pause" } else { "Play" },
        BG_CHIP_ACTIVE,
        None,
        BG_NOTCH,
        11.0,
        UiAction::MediaCommand(MediaCommand::PlayPause),
    );
    emit.button(
        Rect::new(rect.x + 108.0, tr_y, 38.0, 26.0),
        "Next",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        10.5,
        UiAction::MediaCommand(MediaCommand::Next),
    );
    emit.button(
        Rect::new(rect.x + 154.0, tr_y, 98.0, 26.0),
        "Focus Browser",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        10.0,
        UiAction::FocusBrowser,
    );

    // Sync offset controls: +-0.5s primary + +-0.1s fine + reset pill.
    let off_y = tr_y + 38.0;
    let total_ds = state
        .settings
        .track_offset_ds
        .saturating_add(state.settings.global_offset_ds);
    let sign = if total_ds >= 0 { "+" } else { "" };
    emit.button(
        Rect::new(rect.x, off_y, 44.0, 24.0),
        "-0.5s",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        10.0,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: -5,
        },
    );
    emit.button(
        Rect::new(rect.x + 48.0, off_y, 34.0, 24.0),
        "-0.1",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_MUTED,
        9.5,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: -1,
        },
    );
    emit.button(
        Rect::new(rect.x + 86.0, off_y, 78.0, 24.0),
        &format!("{sign}{:.1}s", total_ds as f32 / 10.0),
        BG_CARD,
        Some(BORDER_SUBTLE),
        ACCENT_CYAN,
        10.5,
        UiAction::ResetTrackOffset,
    );
    emit.button(
        Rect::new(rect.x + 168.0, off_y, 34.0, 24.0),
        "+0.1",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_MUTED,
        9.5,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: 1,
        },
    );
    emit.button(
        Rect::new(rect.x + 206.0, off_y, 46.0, 24.0),
        "+0.5s",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        10.0,
        UiAction::AdjustOffsetDs {
            track: true,
            delta_ds: 5,
        },
    );

    // Vertical hairline divider.
    emit.rrect(
        Rect::new(divider_x, rect.y + 8.0, 1.0, rect.h - 16.0),
        0.0,
        BORDER_SUBTLE,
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
        emit.text(
            "lyrics.empty",
            msg,
            col_rect,
            FontFamily::UiSans,
            13.0,
            500,
            TEXT_MUTED,
            TextAlign::Center,
            false,
        );
        if !state.lyrics_loading {
            emit.button(
                Rect::new(
                    col_rect.x + (col_rect.w - 76.0) * 0.5,
                    col_rect.y + col_rect.h * 0.5 + 22.0,
                    76.0,
                    24.0,
                ),
                "Retry",
                BG_CHIP,
                Some(BORDER_SUBTLE),
                TEXT_PRIMARY,
                10.5,
                UiAction::RetryLyrics,
            );
        }
    } else {
        let heights: Vec<f32> = state
            .lyrics_lines
            .iter()
            .map(|line| {
                let w = measurer.measure_text_width(
                    fnv1a_64(line.text.as_bytes()),
                    &line.text,
                    FontFamily::UiSans,
                    15.0,
                    600,
                );
                let lines = (w / right_w.max(100.0)).ceil().max(1.0);
                lines * 20.0
            })
            .collect();
        let active_idx = state.active_lyric.line_index.unwrap_or(0);
        let placements = layout_lyrics_column_rows(
            &heights,
            active_idx,
            state.active_lyric.line_progress,
            col_rect.y,
            col_rect.h,
        );
        for row in placements {
            if row.y_dp + row.height_dp < col_rect.y - 8.0 || row.y_dp > col_rect.bottom() + 8.0 {
                continue;
            }
            let Some(line) = state.lyrics_lines.get(row.line_index) else {
                continue;
            };
            let line_rect = Rect::new(col_rect.x, row.y_dp, col_rect.w, row.height_dp);
            let alpha = (row.alpha * 255.0) as u8;
            emit.primitives.push(ScenePrimitive::TextRun(TextRun {
                text_id: fnv1a_64(line.text.as_bytes()) ^ (row.line_index as u64),
                text: line.text.clone(),
                rect: line_rect,
                font_family: FontFamily::UiSans,
                font_size_dp: if row.is_active { 15.5 } else { 14.0 },
                font_weight: if row.is_active { 700 } else { 500 },
                line_height_mult: 1.25,
                color: TEXT_PRIMARY.with_alpha(alpha),
                align: TextAlign::Left,
                ellipsis: false,
                highlight_span_utf16: if row.is_active {
                    state.active_lyric.word_span_utf16
                } else {
                    None
                },
                highlight_color: Some(ACCENT_CYAN),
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

fn build_tab_usage(emit: &mut SceneEmitter, state: &AppState, rect: Rect) {
    let mut y = rect.y + 4.0;

    // Provider filter chips.
    let mut px = rect.x;
    for (label, filter) in [
        ("All", None),
        ("Antigravity", Some(AgentProvider::Antigravity)),
        ("OpenCode", Some(AgentProvider::OpenCode)),
    ] {
        let active = state.usage_provider_filter == filter;
        let w = if filter.is_some() { 86.0 } else { 48.0 };
        emit.button(
            Rect::new(px, y, w, 24.0),
            label,
            if active { BG_CHIP_ACTIVE } else { BG_CHIP },
            Some(BORDER_SUBTLE),
            if active { BG_NOTCH } else { TEXT_PRIMARY },
            10.5,
            UiAction::SetUsageProvider(filter),
        );
        px += w + 6.0;
    }

    // Window selector: Session / Today / 7d / 30d.
    let mut wx = rect.right() - 206.0;
    for (label, win) in [
        ("Session", notchi_protocol::CostWindow::Session),
        ("Today", notchi_protocol::CostWindow::Today),
        ("7d", notchi_protocol::CostWindow::Days7),
        ("30d", notchi_protocol::CostWindow::Days30),
    ] {
        let active = state.usage_window == win;
        let w = if label.len() > 5 { 56.0 } else { 46.0 };
        emit.button(
            Rect::new(wx, y, w, 24.0),
            label,
            if active { BG_CHIP_ACTIVE } else { BG_CHIP },
            Some(BORDER_SUBTLE),
            if active { BG_NOTCH } else { TEXT_PRIMARY },
            10.0,
            UiAction::SetUsageWindow(win),
        );
        wx += w + 4.0;
    }
    y += 34.0;

    let rollup = state.compute_usage_rollup(state.now_epoch_ms);
    let ag_mode = state.usage_provider_filter == Some(AgentProvider::Antigravity)
        || (rollup.activity_only && state.usage_provider_filter != Some(AgentProvider::OpenCode));

    // Summary hero card.
    let hero = Rect::new(rect.x, y, rect.w, 60.0);
    emit.rrect(hero, 10.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    if ag_mode {
        // Honest Antigravity label — NEVER "$0.00"!
        emit.text(
            "usage.ag_label",
            ANTIGRAVITY_USAGE_LABEL,
            Rect::new(hero.x + 14.0, hero.y + 10.0, hero.w - 28.0, 22.0),
            FontFamily::UiSans,
            13.5,
            700,
            ACCENT_CYAN,
            TextAlign::Left,
            true,
        );
        emit.text(
            "usage.ag_counts",
            format!(
                "{} sessions  ·  {} tool calls  ·  token telemetry unavailable",
                rollup.session_count, rollup.total_tool_calls
            ),
            Rect::new(hero.x + 14.0, hero.y + 34.0, hero.w - 28.0, 18.0),
            FontFamily::UiSans,
            10.5,
            400,
            TEXT_MUTED,
            TextAlign::Left,
            true,
        );
    } else {
        let usd_label = rollup
            .total_cost_usd
            .map_or_else(|| "—".to_owned(), |u| format!("${u:.2}"));
        emit.text(
            "usage.oc_cost",
            format!("OpenCode Spend: {usd_label}"),
            Rect::new(hero.x + 14.0, hero.y + 10.0, hero.w - 28.0, 22.0),
            FontFamily::UiSans,
            14.0,
            700,
            ACCENT_EMERALD,
            TextAlign::Left,
            true,
        );
        emit.text(
            "usage.oc_tokens",
            format!(
                "{} tokens  ·  in {}  out {}  cache {}  ·  {} sessions",
                rollup.total_tokens(),
                rollup.total_input_tokens,
                rollup.total_output_tokens,
                rollup.total_cache_read_tokens + rollup.total_cache_write_tokens,
                rollup.session_count
            ),
            Rect::new(hero.x + 14.0, hero.y + 34.0, hero.w - 28.0, 18.0),
            FontFamily::UiMono,
            9.5,
            500,
            TEXT_MUTED,
            TextAlign::Left,
            true,
        );
    }
    y += 70.0;

    // Stacked token bar chart (110 dp) or Activity bar chart.
    let chart = Rect::new(rect.x, y, rect.w, 106.0);
    emit.rrect(chart, 10.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    let inner_x = chart.x + 14.0;
    let inner_w = chart.w - 28.0;
    if ag_mode {
        let frac = ((rollup.total_tool_calls as f32) / 100.0).clamp(0.05, 1.0);
        emit.rrect(
            Rect::new(inner_x, chart.y + 38.0, inner_w, 24.0),
            6.0,
            BG_CHIP,
            None,
            0.0,
        );
        emit.rrect(
            Rect::new(inner_x, chart.y + 38.0, inner_w * frac, 24.0),
            6.0,
            ACCENT_CYAN,
            None,
            0.0,
        );
        emit.text(
            "usage.ag_bar_caption",
            format!("Tool Activity ({} calls)", rollup.total_tool_calls),
            Rect::new(inner_x, chart.y + 14.0, inner_w, 18.0),
            FontFamily::UiSans,
            10.5,
            600,
            TEXT_PRIMARY,
            TextAlign::Left,
            false,
        );
    } else {
        let total = rollup.total_tokens().max(1) as f32;
        let buckets = [
            (rollup.total_input_tokens as f32, ACCENT_CYAN, "Input"),
            (rollup.total_output_tokens as f32, ACCENT_EMERALD, "Output"),
            (
                rollup.total_cache_read_tokens as f32,
                ACCENT_PURPLE,
                "Cache R",
            ),
            (
                rollup.total_cache_write_tokens as f32,
                ACCENT_AMBER,
                "Cache W",
            ),
        ];
        emit.text(
            "usage.stack_caption",
            "Token Breakdown (stacked)",
            Rect::new(inner_x, chart.y + 12.0, inner_w, 18.0),
            FontFamily::UiSans,
            10.5,
            600,
            TEXT_PRIMARY,
            TextAlign::Left,
            false,
        );
        let mut bx = inner_x;
        for (val, col, _) in buckets {
            let bw = if rollup.total_tokens() == 0 {
                0.0
            } else {
                (val / total) * inner_w
            };
            if bw > 1.0 {
                emit.rrect(Rect::new(bx, chart.y + 38.0, bw, 22.0), 3.0, col, None, 0.0);
                bx += bw;
            }
        }
        let mut lx = inner_x;
        for (_, col, name) in buckets {
            emit.rrect(Rect::new(lx, chart.y + 74.0, 8.0, 8.0), 2.0, col, None, 0.0);
            emit.text(
                "usage.legend",
                name,
                Rect::new(lx + 12.0, chart.y + 70.0, 68.0, 16.0),
                FontFamily::UiSans,
                9.5,
                500,
                TEXT_MUTED,
                TextAlign::Left,
                false,
            );
            lx += 88.0;
        }
    }
    y += 116.0;

    // Pace bar with elapsed tick mark.
    let pace_rect = Rect::new(rect.x, y, rect.w, 34.0);
    emit.rrect(pace_rect, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    let pace_bar = Rect::new(
        pace_rect.x + 12.0,
        pace_rect.y + 18.0,
        pace_rect.w - 24.0,
        6.0,
    );
    emit.rrect(pace_bar, 3.0, BG_CHIP, None, 0.0);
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
            ACCENT_RED
        } else {
            ACCENT_EMERALD
        },
        None,
        0.0,
    );
    let tick_x = pace_bar.x + pace_bar.w * (state.usage_elapsed_fraction.clamp(0.0, 1.0) as f32);
    emit.rrect(
        Rect::new(tick_x, pace_bar.y - 3.0, 2.0, 12.0),
        1.0,
        ACCENT_WHITE,
        None,
        0.0,
    );
    let pace_label = match pace_ratio {
        Some(r) if r <= 1.05 => format!("Pace: {r:.2}x · On pace"),
        Some(r) => format!("Pace: {r:.2}x · Above pace"),
        None => "Local usage only · no cap".to_owned(),
    };
    emit.text(
        "usage.pace",
        pace_label,
        Rect::new(
            pace_rect.x + 12.0,
            pace_rect.y + 3.0,
            pace_rect.w - 24.0,
            14.0,
        ),
        FontFamily::UiSans,
        9.5,
        600,
        TEXT_MUTED,
        TextAlign::Left,
        true,
    );
    y += 42.0;

    // Top-5 model breakdown table.
    let tbl_h = (rect.bottom() - y).max(28.0);
    let tbl = Rect::new(rect.x, y, rect.w, tbl_h);
    emit.rrect(tbl, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    emit.push_clip(ClipShape::RoundedRect {
        rect: tbl,
        radius_dp: 8.0,
    });
    let mut ry = tbl.y + 6.0;
    for model in rollup.by_model.iter().take(5) {
        emit.text(
            "usage.model_name",
            &model.model,
            Rect::new(tbl.x + 12.0, ry, 210.0, 16.0),
            FontFamily::UiMono,
            10.0,
            600,
            TEXT_PRIMARY,
            TextAlign::Left,
            true,
        );
        emit.text(
            "usage.model_tok",
            format!("{} tok", model.total_tokens()),
            Rect::new(tbl.x + 230.0, ry, 100.0, 16.0),
            FontFamily::UiMono,
            10.0,
            500,
            TEXT_MUTED,
            TextAlign::Right,
            false,
        );
        emit.text(
            "usage.model_usd",
            format!("${:.3}", model.cost_usd),
            Rect::new(tbl.right() - 88.0, ry, 76.0, 16.0),
            FontFamily::UiMono,
            10.0,
            600,
            ACCENT_EMERALD,
            TextAlign::Right,
            false,
        );
        ry += 18.0;
    }
    if rollup.by_model.is_empty() {
        emit.text(
            "usage.no_models",
            "No token model breakdowns recorded",
            tbl,
            FontFamily::UiSans,
            10.5,
            400,
            TEXT_DIM,
            TextAlign::Center,
            false,
        );
    }
    emit.pop_clip();
}

fn build_tab_settings(emit: &mut SceneEmitter, state: &AppState, rect: Rect) {
    emit.push_clip(ClipShape::Rect(rect));
    let mut y = rect.y + 2.0 - state.settings_scroll_dp;

    // 1. Integrations & Health LEDs.
    let ag_card = Rect::new(rect.x, y, rect.w, 60.0);
    emit.rrect(ag_card, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    let ag_led = health_led_color(state.integrations.antigravity_health);
    emit.rrect(
        Rect::new(ag_card.x + 10.0, ag_card.y + 12.0, 8.0, 8.0),
        4.0,
        ag_led,
        None,
        0.0,
    );
    emit.text(
        "settings.ag_title",
        "Antigravity Hooks",
        Rect::new(ag_card.x + 24.0, ag_card.y + 7.0, 150.0, 18.0),
        FontFamily::UiSans,
        11.5,
        700,
        TEXT_PRIMARY,
        TextAlign::Left,
        false,
    );
    emit.button(
        Rect::new(ag_card.right() - 188.0, ag_card.y + 6.0, 100.0, 22.0),
        "Install / Repair",
        BG_CHIP_ACTIVE,
        None,
        BG_NOTCH,
        10.0,
        UiAction::InstallAntigravityHooks,
    );
    emit.button(
        Rect::new(ag_card.right() - 82.0, ag_card.y + 6.0, 72.0, 22.0),
        "Test Hook",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        10.0,
        UiAction::TestHook,
    );
    if state.integrations.stale_antigravity_cli_warning {
        emit.text(
            "settings.ag_cli_warn",
            "Warning: stale antigravity-cli/hooks.json shadow entry detected",
            Rect::new(ag_card.x + 10.0, ag_card.y + 34.0, ag_card.w - 20.0, 16.0),
            FontFamily::UiSans,
            9.5,
            600,
            ACCENT_AMBER,
            TextAlign::Left,
            true,
        );
    } else if let Some(ref res) = state.integrations.last_test_hook_result {
        emit.text(
            "settings.ag_test_res",
            res,
            Rect::new(ag_card.x + 10.0, ag_card.y + 34.0, ag_card.w - 20.0, 16.0),
            FontFamily::UiMono,
            9.5,
            500,
            ACCENT_EMERALD,
            TextAlign::Left,
            true,
        );
    } else {
        emit.text(
            "settings.ag_sub",
            format!("Status: {:?}", state.integrations.antigravity_health),
            Rect::new(ag_card.x + 10.0, ag_card.y + 34.0, ag_card.w - 20.0, 16.0),
            FontFamily::UiSans,
            9.5,
            400,
            TEXT_MUTED,
            TextAlign::Left,
            true,
        );
    }
    y += 66.0;

    let oc_card = Rect::new(rect.x, y, rect.w, 56.0);
    emit.rrect(oc_card, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    let oc_led = health_led_color(state.integrations.opencode_health);
    emit.rrect(
        Rect::new(oc_card.x + 10.0, oc_card.y + 12.0, 8.0, 8.0),
        4.0,
        oc_led,
        None,
        0.0,
    );
    emit.text(
        "settings.oc_title",
        format!(
            "OpenCode Plugin ({})",
            state.integrations.opencode_detected_version
        ),
        Rect::new(oc_card.x + 24.0, oc_card.y + 7.0, 190.0, 18.0),
        FontFamily::UiSans,
        11.5,
        700,
        TEXT_PRIMARY,
        TextAlign::Left,
        true,
    );
    emit.button(
        Rect::new(oc_card.right() - 110.0, oc_card.y + 6.0, 100.0, 22.0),
        "Install / Repair",
        BG_CHIP_ACTIVE,
        None,
        BG_NOTCH,
        10.0,
        UiAction::InstallOpenCodePlugin,
    );
    let mut mx = oc_card.x + 10.0;
    for mode in OpenCodeModeOverride::ALL {
        let active = state.settings.opencode_mode == mode;
        emit.button(
            Rect::new(mx, oc_card.y + 31.0, 48.0, 19.0),
            mode.label(),
            if active { BG_CHIP_ACTIVE } else { BG_CHIP },
            Some(BORDER_SUBTLE),
            if active { BG_NOTCH } else { TEXT_PRIMARY },
            9.5,
            UiAction::SetOpenCodeMode(mode),
        );
        mx += 52.0;
    }
    y += 62.0;

    // 2. Closed Lyrics & 3 Privacy/Discovery Toggles.
    let priv_card = Rect::new(rect.x, y, rect.w, 106.0);
    emit.rrect(priv_card, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    draw_toggle_row(
        emit,
        priv_card.x + 10.0,
        priv_card.y + 6.0,
        priv_card.w - 20.0,
        "Closed-Notch Live Lyrics",
        state.settings.closed_lyrics_enabled,
        SettingToggle::ClosedLyrics,
    );
    draw_toggle_row(
        emit,
        priv_card.x + 10.0,
        priv_card.y + 30.0,
        priv_card.w - 20.0,
        "SponsorBlock MV Offset (4-hex k-anon)",
        state.settings.sponsorblock_enabled,
        SettingToggle::SponsorBlock,
    );
    draw_toggle_row(
        emit,
        priv_card.x + 10.0,
        priv_card.y + 54.0,
        priv_card.w - 20.0,
        "NetEase Fallback (opt-in)",
        state.settings.netease_enabled,
        SettingToggle::NetEase,
    );
    draw_toggle_row(
        emit,
        priv_card.x + 10.0,
        priv_card.y + 78.0,
        priv_card.w - 20.0,
        "YT TimedText Captions (opt-in)",
        state.settings.timedtext_enabled,
        SettingToggle::TimedText,
    );
    y += 112.0;

    // 3. Emotion Engine & Appearance.
    let emo_card = Rect::new(rect.x, y, rect.w, 54.0);
    emit.rrect(emo_card, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    draw_toggle_row(
        emit,
        emo_card.x + 10.0,
        emo_card.y + 6.0,
        emo_card.w - 20.0,
        "Emotion LLM API (local EN+VI fallback)",
        state.settings.emotion_config.remote_enabled,
        SettingToggle::EmotionRemote,
    );
    emit.button(
        Rect::new(emo_card.x + 10.0, emo_card.y + 30.0, 180.0, 19.0),
        "Configure API Key…",
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_MUTED,
        9.5,
        UiAction::FocusEmotionKeyInput,
    );
    emit.button(
        Rect::new(emo_card.x + 198.0, emo_card.y + 30.0, 108.0, 19.0),
        if state.settings.reduced_motion {
            "Motion: Reduced"
        } else {
            "Motion: Full"
        },
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        9.5,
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
        Rect::new(emo_card.x + 312.0, emo_card.y + 30.0, 126.0, 19.0),
        &format!("Sky: {:?}", state.settings.sky_mode),
        BG_CHIP,
        Some(BORDER_SUBTLE),
        TEXT_PRIMARY,
        9.5,
        UiAction::SetSkyMode(next_sky),
    );
    y += 60.0;

    // 4. System: Sounds / Autostart / Hotkey / Monitor (Follow Cursor deferred).
    let sys_card = Rect::new(rect.x, y, rect.w, 60.0);
    emit.rrect(sys_card, 8.0, BG_CARD, Some(BORDER_SUBTLE), 1.0);
    draw_toggle_row(
        emit,
        sys_card.x + 10.0,
        sys_card.y + 6.0,
        (sys_card.w - 30.0) * 0.5,
        "Sounds",
        state.settings.sounds_enabled,
        SettingToggle::Sounds,
    );
    draw_toggle_row(
        emit,
        sys_card.x + (sys_card.w * 0.5) + 4.0,
        sys_card.y + 6.0,
        (sys_card.w - 30.0) * 0.5,
        "Autostart",
        state.settings.autostart_enabled,
        SettingToggle::Autostart,
    );
    emit.text(
        "settings.sys_note",
        format!(
            "Hotkey: {}  ·  Monitor: Primary (Follow Cursor deferred post-v1)  ·  Sleep: {}",
            state.settings.hotkey,
            state.settings.sleep_retirement.label()
        ),
        Rect::new(
            sys_card.x + 10.0,
            sys_card.y + 34.0,
            sys_card.w - 20.0,
            18.0,
        ),
        FontFamily::UiSans,
        9.5,
        400,
        TEXT_MUTED,
        TextAlign::Left,
        true,
    );
    let _ = SleepRetirement::ALL;

    emit.pop_clip();
}

fn draw_toggle_row(
    emit: &mut SceneEmitter,
    x: f32,
    y: f32,
    w: f32,
    label: &str,
    on: bool,
    toggle: SettingToggle,
) {
    emit.text(
        label,
        label,
        Rect::new(x, y + 1.0, (w - 48.0).max(40.0), 18.0),
        FontFamily::UiSans,
        10.5,
        500,
        TEXT_PRIMARY,
        TextAlign::Left,
        true,
    );
    let sw = Rect::new(x + w - 42.0, y, 42.0, 20.0);
    emit.button(
        sw,
        if on { "ON" } else { "OFF" },
        if on { ACCENT_EMERALD } else { BG_CHIP },
        Some(BORDER_SUBTLE),
        if on { BG_NOTCH } else { TEXT_MUTED },
        9.5,
        UiAction::ToggleSetting(toggle),
    );
}

fn health_led_color(health: notchi_protocol::HookHealth) -> ColorRgba {
    match health {
        notchi_protocol::HookHealth::Healthy => ACCENT_EMERALD,
        notchi_protocol::HookHealth::Outdated | notchi_protocol::HookHealth::CliShadowWarning => {
            ACCENT_AMBER
        }
        notchi_protocol::HookHealth::Corrupt => ACCENT_RED,
        notchi_protocol::HookHealth::Missing | notchi_protocol::HookHealth::Disabled => TEXT_DIM,
    }
}

fn fmt_mmss(sec: f64) -> String {
    let total = sec.max(0.0).floor() as u64;
    format!("{}:{:02}", total / 60, total % 60)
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
        assert!(texts.iter().any(|t| t.contains("1100000 tokens")));
        assert!(texts.iter().any(|t| t.contains("claude-sonnet-4")));
    }
}
