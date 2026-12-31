//! Closed-notch co-existence width budgets, 6 adaptive modes, and expanded tab geometry.

use notchi_protocol::{truncate_grapheme_ellipsis, FitMode, Rect, CLOSED_TOP_RADIUS_DP};
use serde::{Deserialize, Serialize};

use crate::app_state::{AppState, CoexistenceOverride, CLOSED_NOTCH_HEIGHT_DP};

/// Total horizontal width added by the two closed concave ears (`2 * 6.0 = 12.0 dp`).
pub const CLOSED_EARS_TOTAL_DP: f32 = 2.0 * CLOSED_TOP_RADIUS_DP;

/// Absolute maximum closed-notch ear-to-ear width (`dp`) per ADR-007.
pub const CLOSED_MAX_TOTAL_W_DP: f32 = 460.0;

/// Compact-tier threshold (`W_dp < 1280.0`, e.g., `1366x768 @ 125%` = `1092.8 dp`).
pub const COMPACT_SCREEN_THRESHOLD_DP: f32 = 1280.0;

/// Compact-tier cap (ear-to-ear `390.0 dp` => body `378.0 dp`).
pub const COMPACT_MAX_TOTAL_W_DP: f32 = 390.0;

/// Standard collapsed usage ring diameter (`dp`).
pub const RING_STANDARD_DP: f32 = 15.0;
/// Critical (`>= 90%`) usage ring diameter (`dp`).
pub const RING_CRITICAL_DP: f32 = 20.0;
/// Width of the 5-bar animated equalizer (`5 * 2.2 + 4 * 2.0 = 19.0 dp`).
pub const EQ_WIDTH_DP: f32 = 19.0;

/// The 6 adaptive closed-notch co-existence modes (`ADR-007`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ClosedNotchMode {
    IdleMinimal,
    AgentsOnly,
    LyricsOnly,
    CoexistFull,
    CoexistCompact,
    AlertPreempt,
}

/// Computed slot widths and visibility flags for rendering the `34 dp` closed notch.
#[derive(Clone, Debug, PartialEq)]
pub struct ClosedNotchLayout {
    pub mode: ClosedNotchMode,
    pub max_total_w_dp: f32,
    pub body_w_dp: f32,
    pub height_dp: f32,
    pub compact: bool,
    pub visible_mascots: usize,
    pub show_alert_badge: bool,
    pub show_lyrics: bool,
    pub show_eq: bool,
    pub show_ring: bool,
    pub ring_diameter_dp: f32,
    pub show_clock: bool,
    pub lyric_box_w_dp: f32,
    pub alert_text: Option<String>,
}

/// Computes the closed-notch ear-to-ear maximum width budget (`<= min(460, 0.36 * screen_w_dp)`).
pub fn closed_notch_max_total_width_dp(screen_w_dp: f32) -> f32 {
    let ratio_cap = 0.36 * screen_w_dp.max(0.0);
    let base_cap = CLOSED_MAX_TOTAL_W_DP.min(ratio_cap);
    if screen_w_dp < COMPACT_SCREEN_THRESHOLD_DP {
        base_cap.min(COMPACT_MAX_TOTAL_W_DP)
    } else {
        base_cap
    }
}

/// Computes the exact adaptive closed-notch layout honoring `body + 12 dp ears <= max_total_w_dp`.
pub fn compute_closed_notch_layout(state: &AppState, now_mono_s: f64) -> ClosedNotchLayout {
    let screen_w = state.screen_w_dp.max(640.0);
    let compact = screen_w < COMPACT_SCREEN_THRESHOLD_DP;
    let max_total_w = closed_notch_max_total_width_dp(screen_w);
    let max_body_w = (max_total_w - CLOSED_EARS_TOTAL_DP).max(120.0);

    let surfaced = state.sm.sorted_surfaced_keys();
    let has_agents = !surfaced.is_empty();
    let has_media_playing = state
        .media
        .as_ref()
        .is_some_and(|m| m.is_playing || state.active_lyric.is_buffering);
    let want_lyrics = state.settings.closed_lyrics_enabled
        && has_media_playing
        && state.settings.coexistence_mode != CoexistenceOverride::AgentsOnly;
    let has_alert_badge = state.sm.any_waiting_permission() || state.sm.any_asking_question();
    let preempt_active = state.is_alert_preempt_active(now_mono_s);

    // Determine critical usage ring visibility.
    let usage_ratio = state.collapsed_usage_ratio(state.now_epoch_ms);
    let critical_ring = usage_ratio >= 0.90;
    let ring_diameter = if critical_ring {
        RING_CRITICAL_DP
    } else {
        RING_STANDARD_DP
    };

    let mode = if preempt_active {
        ClosedNotchMode::AlertPreempt
    } else if has_agents && want_lyrics {
        match state.settings.coexistence_mode {
            CoexistenceOverride::AgentsOnly => ClosedNotchMode::AgentsOnly,
            CoexistenceOverride::LyricsPriority if !has_alert_badge => ClosedNotchMode::LyricsOnly,
            _ if compact => ClosedNotchMode::CoexistCompact,
            _ => ClosedNotchMode::CoexistFull,
        }
    } else if has_agents {
        ClosedNotchMode::AgentsOnly
    } else if want_lyrics {
        ClosedNotchMode::LyricsOnly
    } else {
        ClosedNotchMode::IdleMinimal
    };

    let toast_active = state.active_status_toast(now_mono_s).is_some();

    match mode {
        ClosedNotchMode::IdleMinimal => ClosedNotchLayout {
            mode,
            max_total_w_dp: max_total_w,
            body_w_dp: if toast_active {
                260.0_f32.min(max_body_w)
            } else {
                150.0_f32.min(max_body_w)
            },
            height_dp: CLOSED_NOTCH_HEIGHT_DP,
            compact,
            visible_mascots: 0,
            show_alert_badge: false,
            show_lyrics: false,
            show_eq: false,
            show_ring: false,
            ring_diameter_dp: 0.0,
            show_clock: true,
            lyric_box_w_dp: 0.0,
            alert_text: None,
        },
        ClosedNotchMode::AgentsOnly => {
            let visible_mascots = surfaced.len().min(2);
            let mascots_w =
                (visible_mascots as f32) * 24.0 + if visible_mascots > 1 { 3.0 } else { 0.0 };
            let alert_w = if has_alert_badge { 20.0 } else { 0.0 };
            let desired = 10.0 + mascots_w + alert_w + 8.0 + 44.0 + 8.0 + ring_diameter + 10.0;
            let body_w = if toast_active {
                260.0_f32.max(desired).min(max_body_w)
            } else {
                desired.clamp(170.0_f32.min(max_body_w), max_body_w.min(220.0))
            };
            ClosedNotchLayout {
                mode,
                max_total_w_dp: max_total_w,
                body_w_dp: body_w,
                height_dp: CLOSED_NOTCH_HEIGHT_DP,
                compact,
                visible_mascots,
                show_alert_badge: has_alert_badge,
                show_lyrics: false,
                show_eq: false,
                show_ring: true,
                ring_diameter_dp: ring_diameter,
                show_clock: true,
                lyric_box_w_dp: 0.0,
                alert_text: None,
            }
        }
        ClosedNotchMode::LyricsOnly => {
            let body_w = max_body_w;
            // Left thumb pill (36) + sep (8) + EQ (19) + pads (20).
            let fixed = 10.0 + 36.0 + 8.0 + 8.0 + EQ_WIDTH_DP + 10.0;
            let lyric_box_w = (body_w - fixed).max(120.0);
            ClosedNotchLayout {
                mode,
                max_total_w_dp: max_total_w,
                body_w_dp: body_w,
                height_dp: CLOSED_NOTCH_HEIGHT_DP,
                compact,
                visible_mascots: 0,
                show_alert_badge: false,
                show_lyrics: true,
                show_eq: true,
                show_ring: false,
                ring_diameter_dp: 0.0,
                show_clock: false,
                lyric_box_w_dp: lyric_box_w,
                alert_text: None,
            }
        }
        ClosedNotchMode::CoexistFull => {
            let body_w = max_body_w; // 448.0 dp at >=1280
            let visible_mascots = surfaced.len().min(2);
            let mascots_w =
                (visible_mascots as f32) * 24.0 + if visible_mascots > 1 { 3.0 } else { 0.0 };
            let alert_w = if has_alert_badge { 20.0 } else { 0.0 }; // 4 gap + 16 badge
            let ring_w = 6.0 + ring_diameter;
            let fixed = 10.0 + mascots_w + alert_w + 8.0 + 8.0 + EQ_WIDTH_DP + ring_w + 10.0;
            let lyric_box_w = (body_w - fixed).max(180.0);
            ClosedNotchLayout {
                mode,
                max_total_w_dp: max_total_w,
                body_w_dp: body_w,
                height_dp: CLOSED_NOTCH_HEIGHT_DP,
                compact: false,
                visible_mascots,
                show_alert_badge: has_alert_badge,
                show_lyrics: true,
                show_eq: true,
                show_ring: true,
                ring_diameter_dp: ring_diameter,
                show_clock: false,
                lyric_box_w_dp: lyric_box_w,
                alert_text: None,
            }
        }
        ClosedNotchMode::CoexistCompact => {
            let body_w = max_body_w; // <=378.0 dp
            let visible_mascots = usize::from(has_agents);
            let alert_w = if has_alert_badge { 20.0 } else { 0.0 };
            let show_ring = critical_ring;
            let ring_w = if show_ring {
                6.0 + RING_CRITICAL_DP
            } else {
                0.0
            };
            let fixed = 10.0 + 24.0 + alert_w + 8.0 + 8.0 + EQ_WIDTH_DP + ring_w + 10.0;
            let lyric_box_w = (body_w - fixed).max(160.0);
            ClosedNotchLayout {
                mode,
                max_total_w_dp: max_total_w,
                body_w_dp: body_w,
                height_dp: CLOSED_NOTCH_HEIGHT_DP,
                compact: true,
                visible_mascots,
                show_alert_badge: has_alert_badge,
                show_lyrics: true,
                show_eq: true,
                show_ring,
                ring_diameter_dp: if show_ring { RING_CRITICAL_DP } else { 0.0 },
                show_clock: false,
                lyric_box_w_dp: lyric_box_w,
                alert_text: None,
            }
        }
        ClosedNotchMode::AlertPreempt => {
            // NEVER hide `!` alert badge; hide EQ in compact mode to reclaim +27 dp!
            let body_w = max_body_w;
            let visible_mascots = usize::from(has_agents);
            let mascots_w = if visible_mascots > 0 { 24.0 + 4.0 } else { 0.0 };
            let show_eq = !compact;
            let eq_w = if show_eq { 8.0 + EQ_WIDTH_DP } else { 0.0 };
            let show_ring = !compact || critical_ring;
            let ring_w = if show_ring { 6.0 + ring_diameter } else { 0.0 };
            let fixed = 10.0 + mascots_w + 16.0 + 8.0 + eq_w + ring_w + 10.0;
            let lyric_box_w = (body_w - fixed).max(160.0);
            let raw_alert = if state.alert_preempt_text.is_empty() {
                state
                    .sm
                    .top_alert()
                    .and_then(|(s, _)| s.active_alert_summary())
                    .unwrap_or("Permission required")
            } else {
                state.alert_preempt_text.as_str()
            };
            let max_graphemes = if compact { 32 } else { 44 };
            let truncated = truncate_grapheme_ellipsis(raw_alert, max_graphemes);
            ClosedNotchLayout {
                mode,
                max_total_w_dp: max_total_w,
                body_w_dp: body_w,
                height_dp: CLOSED_NOTCH_HEIGHT_DP,
                compact,
                visible_mascots,
                show_alert_badge: true,
                show_lyrics: false,
                show_eq,
                show_ring,
                ring_diameter_dp: if show_ring { ring_diameter } else { 0.0 },
                show_clock: false,
                lyric_box_w_dp: lyric_box_w,
                alert_text: Some(truncated),
            }
        }
    }
}

/// Computes `16:9` MV thumbnail vs `1:1` square album-art layout rect and crop mode.
pub fn layout_media_artwork(
    is_wide_art: bool,
    left_x: f32,
    top_y: f32,
    _col_w: f32,
) -> (Rect, FitMode, Option<Rect>) {
    if is_wide_art {
        // 16:9 MV thumbnail above track title (160x90 dp).
        (Rect::new(left_x, top_y, 160.0, 90.0), FitMode::Cover, None)
    } else {
        // 1:1 album art beside track title (88x88 dp).
        (Rect::new(left_x, top_y, 88.0, 88.0), FitMode::Cover, None)
    }
}

/// Smoothstep helper `3t^2 - 2t^3` clamped to `0..=1`.
pub fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

/// Positioned row inside the scrolling Lyrics tab karaoke column (zero overlap invariant).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LyricRowPlacement {
    pub line_index: usize,
    pub y_dp: f32,
    pub height_dp: f32,
    pub is_active: bool,
    pub alpha: f32,
}

/// Computes vertically centered dynamic lyric row positions guaranteeing pairwise gap `>= 5 dp`.
pub fn layout_lyrics_column_rows(
    heights: &[f32],
    active_index: usize,
    line_progress: f32,
    col_y: f32,
    col_h: f32,
) -> Vec<LyricRowPlacement> {
    layout_lyrics_column_rows_themed(
        heights,
        active_index,
        line_progress,
        col_y,
        col_h,
        19.2,
        0.60,
        0.55,
    )
}

/// Computes vertically centered dynamic lyric row positions with theme-driven minimum row height
/// (e.g., `21.6 dp` for `16 dp` `Cambria` `vi-VN` diacritics) and WCAG-compliant inactive alphas.
#[allow(clippy::too_many_arguments)]
pub fn layout_lyrics_column_rows_themed(
    heights: &[f32],
    active_index: usize,
    line_progress: f32,
    col_y: f32,
    col_h: f32,
    min_row_h_dp: f32,
    alpha_near: f32,
    alpha_far: f32,
) -> Vec<LyricRowPlacement> {
    if heights.is_empty() {
        return Vec::new();
    }
    let gap = 5.0_f32;
    let floor_h = min_row_h_dp.max(19.2);
    let mut centers = Vec::with_capacity(heights.len());
    let mut cursor = 0.0_f32;
    for (i, &h) in heights.iter().enumerate() {
        let clamped_h = h.max(floor_h);
        if i == 0 {
            centers.push(clamped_h * 0.5);
            cursor = clamped_h;
        } else {
            let c = cursor + gap + clamped_h * 0.5;
            centers.push(c);
            cursor += gap + clamped_h;
        }
    }

    let safe_active = active_index.min(centers.len() - 1);
    let anchor = if safe_active + 1 < centers.len() {
        let p = smoothstep((line_progress - 0.85) / 0.15);
        centers[safe_active] + (centers[safe_active + 1] - centers[safe_active]) * p
    } else {
        centers[safe_active]
    };
    let mid_y = col_y + col_h * 0.5;

    let mut out = Vec::with_capacity(heights.len());
    for (i, &h) in heights.iter().enumerate() {
        let clamped_h = h.max(floor_h);
        let y = mid_y + (centers[i] - anchor) - clamped_h * 0.5;
        let dist = i.abs_diff(safe_active);
        let is_active = i == safe_active;
        let alpha = if is_active {
            1.0
        } else if dist == 1 {
            alpha_near.clamp(0.0, 1.0)
        } else {
            alpha_far.clamp(0.0, 1.0)
        };
        out.push(LyricRowPlacement {
            line_index: i,
            y_dp: y,
            height_dp: clamped_h,
            is_active,
            alpha,
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use notchi_protocol::{
        AgentProvider, Confidence, EventKind, HookEnvelope, MediaSnapshot, ToolCategory,
    };

    fn make_playing_state(screen_w_dp: f32) -> AppState {
        let mut st = AppState::new(screen_w_dp, 1.0);
        st.media = Some(MediaSnapshot {
            track_key: "t1".to_owned(),
            app_id: "chrome".to_owned(),
            title: "Em ơi đừng khóc".to_owned(),
            artist: "Test".to_owned(),
            is_playing: true,
            playback_rate: 1.0,
            ..MediaSnapshot::default()
        });
        st
    }

    fn add_agent(st: &mut AppState, provider: AgentProvider, sid: &str, ev: EventKind) {
        let env = HookEnvelope {
            v: 1,
            provider,
            session_id: sid.to_owned(),
            event: ev,
            ts_ms: 1000,
            cwd: Some("C:\\repo".to_owned()),
            model: None,
            prompt_snippet: None,
            tool_name: Some("bash".to_owned()),
            tool_category: Some(ToolCategory::Exec),
            tool_call_id: Some(format!("id-{sid}")),
            tool_input_summary: Some("Allow bash: git push origin main --force".to_owned()),
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: Confidence::Exact,
            usage_hint: None,
        };
        st.ingest_envelope(&env, 1.0);
    }

    #[test]
    fn closed_notch_respects_width_budget_with_ears_at_1366_1920_2560() {
        for (screen_w, expect_compact) in [
            (1092.8_f32, true), // 1366x768 @ 125%
            (1280.0_f32, false),
            (1366.0_f32, false),
            (1920.0_f32, false),
            (2560.0_f32, false),
        ] {
            let mut st = make_playing_state(screen_w);
            add_agent(
                &mut st,
                AgentProvider::Antigravity,
                "ag-1",
                EventKind::Thinking,
            );
            add_agent(
                &mut st,
                AgentProvider::OpenCode,
                "oc-1",
                EventKind::Thinking,
            );
            let layout = compute_closed_notch_layout(&st, 2.0);
            let cap = CLOSED_MAX_TOTAL_W_DP.min(0.36 * screen_w);
            assert!(
                layout.body_w_dp + CLOSED_EARS_TOTAL_DP <= cap + 1e-3,
                "exceeded cap at W_dp={screen_w}: {}+12 > {cap}",
                layout.body_w_dp
            );
            assert_eq!(layout.compact, expect_compact);
            if expect_compact {
                assert_eq!(layout.mode, ClosedNotchMode::CoexistCompact);
                assert!(layout.lyric_box_w_dp >= 253.0);
            } else {
                assert_eq!(layout.mode, ClosedNotchMode::CoexistFull);
                assert!(layout.lyric_box_w_dp >= 296.0);
            }
        }
    }

    #[test]
    fn alert_preempt_hides_eq_in_compact_and_never_hides_bang() {
        let mut st = make_playing_state(1092.8);
        add_agent(
            &mut st,
            AgentProvider::OpenCode,
            "oc-perm",
            EventKind::PermissionAsked,
        );
        let layout = compute_closed_notch_layout(&st, 2.0);
        assert_eq!(layout.mode, ClosedNotchMode::AlertPreempt);
        assert!(layout.show_alert_badge, "bang alert MUST never be hidden");
        assert!(!layout.show_eq, "EQ must hide during compact AlertPreempt");
        assert!(layout.alert_text.is_some());
    }

    #[test]
    fn lyrics_column_rows_preserve_minimum_gap() {
        let rows = layout_lyrics_column_rows(&[22.0, 44.0, 22.0, 38.0], 1, 0.4, 52.0, 260.0);
        assert_eq!(rows.len(), 4);
        for pair in rows.windows(2) {
            let gap = pair[1].y_dp - (pair[0].y_dp + pair[0].height_dp);
            assert!(gap >= 4.99, "lyric row collision: gap={gap}");
        }
    }
}
