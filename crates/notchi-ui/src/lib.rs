#![forbid(unsafe_code)]

//! Pure-Rust `NotchiStateMachine`, bilingual EN+VI `EmotionEngine`, 4-bpp
//! clean-room mascot sprites, analytic `Spring`, Grass Island, adaptive layout,
//! and OS-agnostic `RenderScene` builder.

pub mod app_state;
pub mod emotion;
pub mod layout;
pub mod scene_builder;
pub mod sky;
pub mod spring;
pub mod sprites;
pub mod state_machine;
pub mod theme;
pub mod theme_anthropic;
pub mod theme_google;

pub use app_state::{
    ActiveTab, AppState, CoexistenceOverride, DesignStyle, HostEffect, IntegrationStatus,
    MonitorChoice, NotchSettings, OpenCodeModeOverride, SettingToggle, StatusToast, UiAction,
    ALERT_PREEMPT_DURATION_S, CLOSED_NOTCH_HEIGHT_DP,
};
pub use emotion::{
    analyze_local_bilingual, validate_emotion_endpoint_url, EmotionCategory, EmotionConsentConfig,
    EmotionEngine, EmotionError, EmotionLlmProvider, EmotionProvider, EmotionSample, EmotionSource,
    HALF_LIFE_MIN,
};
pub use layout::{
    closed_notch_max_total_width_dp, compute_closed_notch_layout, layout_lyrics_column_rows,
    layout_lyrics_column_rows_themed, layout_media_artwork, smoothstep, ClosedNotchLayout,
    ClosedNotchMode, LyricRowPlacement, CLOSED_EARS_TOTAL_DP, CLOSED_MAX_TOTAL_W_DP,
    COMPACT_MAX_TOTAL_W_DP, COMPACT_SCREEN_THRESHOLD_DP, EQ_WIDTH_DP, RING_CRITICAL_DP,
    RING_STANDARD_DP,
};
pub use scene_builder::{
    build_scene, build_scene_with_actions, BuiltScene, DeterministicTextMeasurer,
    ANTIGRAVITY_USAGE_LABEL, EXPANDED_HEADER_H_DP,
};
pub use sky::{
    compute_sky_palette, compute_sky_palette_themed, grass_blade_sway_px, layout_grass_blades,
    layout_mascot_lanes, phase_palette, resolve_sky_phase, GrassBlade, MiniPlacement,
    ParentLaneInput, ParentLanePlacement, SkyMode, SkyPalette, SkyPhase, TerrainKind,
    ISLAND_MINI_SIZE_DP, ISLAND_PARENT_SIZE_DP, MAX_ISLAND_PARENTS, MAX_VISIBLE_MINIS_PER_PARENT,
};
pub use spring::{presets as spring_presets, NotchSprings, Spring, MAX_STEP_DT_S};
pub use sprites::{
    build_palette, decode_sprite_rgba, decode_sprite_with_visor_rgba, default_hue_slot, fnv1a_64,
    snap_sprite_rect_dip, sprite_phase_offset_s, SpriteSheet, SpriteState, VisorOverlay, HUE_NAMES,
    HUE_RAMPS, HUE_SLOT_COUNT, MINI_FRAME_BYTES, MINI_SIZE, PARENT_FRAME_BYTES, PARENT_SIZE,
    VISOR_FRAME_BYTES,
};
pub use state_machine::{
    ActivityEntry, ActivityKind, NotchiStateMachine, PendingRequest, SessionRecord,
    SleepRetirement, StateEffect, TrackedSubagent, COMPACTING_MAX_HOLD_S, LAUNCH_WAVE_DURATION_S,
    LONG_WAIT_HINT_S, MAX_ACTIVITY_ENTRIES, MIN_NON_PRIORITY_DWELL_S, PENDING_SESSION_START_TTL_S,
    PERMISSION_STALE_S, PROCESS_MISS_LIMIT, READING_MAX_HOLD_S, READING_MIN_HOLD_S, SLEEP_DELAY_S,
    SUBAGENT_SETTLE_GRACE_S, SUBAGENT_STALE_REAP_S, SYNC_DEBOUNCE_S,
};
pub use theme::{tokens_for, SwitchStyle, TabIndicatorStyle, ThemeTokens};
pub use theme_anthropic::ANTHROPIC_TOKENS;
pub use theme_google::GOOGLE_TOKENS;

/// Crate protocol compatibility marker across sibling dependencies.
pub fn protocol_version() -> u32 {
    let _ = notchi_agents::protocol_version();
    let _ = notchi_lyrics::protocol_version();
    notchi_protocol::PROTOCOL_VERSION
}

#[cfg(test)]
mod tests {
    use super::protocol_version;

    #[test]
    fn smoke_protocol_version() {
        assert_eq!(protocol_version(), 1);
    }
}
