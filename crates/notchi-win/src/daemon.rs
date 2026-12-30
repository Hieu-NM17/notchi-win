//! Shared daemon state, debug DTOs, and message contracts used by both `--headless`
//! and the Win32 GUI overlay shell.

use std::sync::{mpsc, Arc, Mutex};

use notchi_lyrics::{is_wide_art, make_track_key, media_kind, MediaBackend};
use notchi_protocol::{
    ActiveLyricFrame, AgentProvider, CostRollup, CostWindow, EmotionState, FrameDemand,
    HitTestFrame, HitZone, HookEnvelope, MediaCommand, MediaControls, MediaSnapshot,
    NotchSilhouette, NotchiState, ProviderSessionKey, RenderScene, ScenePrimitive, SubagentStatus,
    UsageRecord,
};
use notchi_ui::{
    build_scene_with_actions, compute_closed_notch_layout, ActiveTab, AppState, BuiltScene,
    ClosedNotchMode, DeterministicTextMeasurer, HostEffect, SessionRecord, UiAction,
};
use serde::{Deserialize, Serialize};

/// Health response returned by `GET /v1/health`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HealthSnapshot {
    pub status: String,
    pub started_ms: u64,
    pub sessions: usize,
    pub opencode_enabled: bool,
    pub antigravity_enabled: bool,
}

/// Serialized summary of one tracked subagent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DebugSubagentInfo {
    pub parent_provider: AgentProvider,
    pub parent_session_id: String,
    pub id: String,
    pub role: String,
    pub status: SubagentStatus,
    pub displayed_state: NotchiState,
    pub summary: String,
    pub has_alert: bool,
}

/// Serialized summary of one active coding-agent session.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugSessionInfo {
    pub provider: AgentProvider,
    pub session_id: String,
    pub workspace_label: String,
    pub model: Option<String>,
    pub state: NotchiState,
    pub derived_state: NotchiState,
    pub emotion: EmotionState,
    pub hue_slot: u8,
    pub surfaced: bool,
    pub pending_permissions: usize,
    pub pending_questions: usize,
    pub long_wait_hint: bool,
    pub tool_calls_today: u32,
    pub subagents: Vec<DebugSubagentInfo>,
}

/// Usage rollup snapshot exposing both active filter and per-provider honest summaries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugUsageSummary {
    pub activity_only: bool,
    pub display_note: Option<String>,
    pub total_cost_usd: Option<f64>,
    pub total_tokens: u64,
    pub total_tool_calls: u64,
    pub record_count: usize,
    pub all: CostRollup,
    pub antigravity: CostRollup,
    pub open_code: CostRollup,
}

/// Closed-notch layout summary for E2E verification.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugClosedLayout {
    pub mode: ClosedNotchMode,
    pub max_total_w_dp: f32,
    pub body_w_dp: f32,
    pub total_w_with_ears_dp: f32,
    pub height_dp: f32,
    pub compact: bool,
    pub visible_mascots: usize,
    pub show_alert_badge: bool,
    pub show_lyrics: bool,
    pub show_eq: bool,
    pub show_ring: bool,
    pub alert_text: Option<String>,
}

/// Scene-graph summary returned by `GET /v1/debug/state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugSceneSummary {
    pub canvas_size_dp: (f32, f32),
    pub primitive_count: usize,
    pub sprite_blits: usize,
    pub image_blits: usize,
    pub text_run_count: usize,
    pub text_runs: Vec<String>,
    pub balanced_clips: bool,
    pub wants_keyboard_focus: bool,
    pub show_mv_badge: bool,
    pub mv_badge_text: Option<String>,
}

/// Hit-test geometry summary returned by `GET /v1/debug/state`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugHitTestSummary {
    pub silhouette: NotchSilhouette,
    pub extra_margin_dip: f32,
    pub shrink_immediate: bool,
    pub zone_count: usize,
    pub zones: Vec<HitZone>,
}

/// Complete live daemon snapshot returned by headless-only debug routes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DebugStateSnapshot {
    pub active_sessions: Vec<DebugSessionInfo>,
    pub subagents: Vec<DebugSubagentInfo>,
    pub primary_state: NotchiState,
    pub active_emotion: EmotionState,
    pub usage_rollup: DebugUsageSummary,
    pub lyrics_frame: ActiveLyricFrame,
    pub lyrics_lines_count: usize,
    pub is_wide_art: bool,
    pub closed_notch_mode: ClosedNotchMode,
    pub closed_notch_layout: DebugClosedLayout,
    pub expanded: bool,
    pub active_tab: ActiveTab,
    pub expanded_scene_summary: DebugSceneSummary,
    pub hit_test_summary: DebugHitTestSummary,
    pub frame_demand: FrameDemand,
    pub seek_history: Vec<f64>,
    pub media: Option<MediaSnapshot>,
    pub now_epoch_ms: u64,
    pub now_mono_s: f64,
}

/// Simulated media payload accepted by `POST /v1/debug/media` (headless mode only).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DebugMediaRequest {
    #[serde(default)]
    pub clear: bool,
    #[serde(default)]
    pub track_key: Option<String>,
    #[serde(default = "default_app_id")]
    pub app_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub album: Option<String>,
    #[serde(default)]
    pub duration_s: f64,
    #[serde(default)]
    pub position_s: f64,
    #[serde(default = "default_true")]
    pub is_playing: bool,
    #[serde(default = "default_playback_rate")]
    pub playback_rate: f64,
    #[serde(default)]
    pub art_size: Option<[u32; 2]>,
    #[serde(default)]
    pub art_width: Option<u32>,
    #[serde(default)]
    pub art_height: Option<u32>,
    #[serde(default)]
    pub art_color_rgb: Option<[u8; 3]>,
    #[serde(default)]
    pub video_id: Option<String>,
    #[serde(default = "default_true")]
    pub force_lookup: bool,
}

fn default_app_id() -> String {
    "chrome.exe".to_owned()
}

const fn default_true() -> bool {
    true
}

const fn default_playback_rate() -> f64 {
    1.0
}

impl DebugMediaRequest {
    /// Converts this debug injection request into a normalized [`MediaSnapshot`].
    #[must_use]
    pub fn into_snapshot(self, mono_s: f64) -> Option<MediaSnapshot> {
        if self.clear {
            return None;
        }
        let (art_width, art_height) = self
            .art_size
            .map(|[w, h]| (w, h))
            .unwrap_or((self.art_width.unwrap_or(0), self.art_height.unwrap_or(0)));
        let track_key = self
            .track_key
            .filter(|k| !k.trim().is_empty())
            .unwrap_or_else(|| make_track_key(&self.title, &self.artist));
        let wide = is_wide_art(art_width, art_height);
        let art_dims = (art_width > 0 && art_height > 0).then_some((art_width, art_height));
        let kind = media_kind(wide, art_dims);
        let art_image_key = if art_width > 0 && art_height > 0 {
            Some(format!(
                "debug:{track_key}:{art_width}x{art_height}:wide={wide}"
            ))
        } else {
            None
        };
        Some(MediaSnapshot {
            track_key,
            app_id: self.app_id,
            title: self.title,
            artist: self.artist,
            album: self.album,
            duration_s: self.duration_s,
            position_s: self.position_s,
            position_updated_mono_s: mono_s,
            is_playing: self.is_playing,
            playback_rate: self.playback_rate,
            kind,
            controls: MediaControls {
                can_play: true,
                can_pause: true,
                can_next: true,
                can_prev: true,
                can_seek: true,
            },
            art_width,
            art_height,
            art_image_key,
            video_id: self.video_id,
        })
    }
}

/// Messages sent from the IPC HTTP server threads to the daemon runtime thread.
pub enum DaemonMessage {
    HookEvent(Box<HookEnvelope>),
    GetHealth {
        reply: mpsc::SyncSender<HealthSnapshot>,
    },
    GetDebugState {
        reply: mpsc::SyncSender<DebugStateSnapshot>,
    },
    InjectDebugMedia {
        req: Box<DebugMediaRequest>,
        reply: mpsc::SyncSender<DebugStateSnapshot>,
    },
    DispatchDebugUi {
        action: UiAction,
        reply: mpsc::SyncSender<Result<DebugStateSnapshot, String>>,
    },
}

/// Shared recording sink capturing media commands (and forwarding seeks to `seek_history`).
#[derive(Clone, Default)]
pub struct RecordingMediaBackend {
    seek_history: Arc<Mutex<Vec<f64>>>,
    sink: Option<Arc<dyn MediaBackend>>,
}

impl RecordingMediaBackend {
    /// Creates a new recording backend with an optional downstream OS media sender.
    #[must_use]
    pub fn new(sink: Option<Arc<dyn MediaBackend>>) -> Self {
        Self {
            seek_history: Arc::new(Mutex::new(Vec::new())),
            sink,
        }
    }

    /// Returns a cloned snapshot of all recorded `SeekSeconds` targets.
    #[must_use]
    pub fn seek_history(&self) -> Vec<f64> {
        self.seek_history
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }
}

impl MediaBackend for RecordingMediaBackend {
    fn send(&self, cmd: MediaCommand) {
        if let MediaCommand::SeekSeconds(sec) = cmd {
            if let Ok(mut guard) = self.seek_history.lock() {
                guard.push(sec);
            }
        }
        if let Some(ref sink) = self.sink {
            sink.send(cmd);
        }
    }
}

/// Extracts a `UsageRecord` from a normalized `HookEnvelope` when applicable.
///
/// - OpenCode events carrying `usage_hint` emit token-bearing records (`tokens_available = true`).
/// - Antigravity tool invocations without `usage_hint` emit activity-only records
///   (`tokens_available = false`) so the Usage tab honestly displays `"Activity only · Tokens N/A"`.
#[must_use]
pub fn usage_record_from_envelope(
    env: &HookEnvelope,
    fallback_epoch_ms: u64,
) -> Option<UsageRecord> {
    let ts_ms = if env.ts_ms > 0 {
        env.ts_ms
    } else {
        fallback_epoch_ms
    };
    if let Some(hint) = env.usage_hint {
        let tokens_available = env.provider == AgentProvider::OpenCode || hint.total_tokens() > 0;
        return Some(UsageRecord {
            provider: env.provider,
            session_id: env.session_id.clone(),
            message_id: env.tool_call_id.clone(),
            model: env.model.clone(),
            ts_ms,
            input_tokens: hint.input_tokens,
            output_tokens: hint.output_tokens,
            cache_read_tokens: hint.cache_read_tokens,
            cache_write_tokens: hint.cache_write_tokens,
            reported_cost_usd: hint.cost_usd,
            tokens_available,
            tool_calls: u32::from(matches!(
                env.event,
                notchi_protocol::EventKind::PreToolUse | notchi_protocol::EventKind::PostToolUse
            )),
        });
    }
    if env.provider == AgentProvider::Antigravity
        && matches!(env.event, notchi_protocol::EventKind::PreToolUse)
    {
        return Some(UsageRecord {
            provider: AgentProvider::Antigravity,
            session_id: env.session_id.clone(),
            message_id: env.tool_call_id.clone(),
            model: env.model.clone(),
            ts_ms,
            input_tokens: 0,
            output_tokens: 0,
            cache_read_tokens: 0,
            cache_write_tokens: 0,
            reported_cost_usd: None,
            tokens_available: false,
            tool_calls: 1,
        });
    }
    None
}

/// Builds a full [`DebugStateSnapshot`] from the current [`AppState`] and seek history.
#[must_use]
pub fn build_debug_snapshot(
    state: &AppState,
    seek_history: Vec<f64>,
    now_mono_s: f64,
    local_hour: f32,
) -> DebugStateSnapshot {
    let built: BuiltScene =
        build_scene_with_actions(state, &DeterministicTextMeasurer, now_mono_s, local_hour);
    let closed = compute_closed_notch_layout(state, now_mono_s);

    let mut active_sessions = Vec::with_capacity(state.sm.sessions.len());
    let mut all_subagents = Vec::new();
    for (key, rec) in &state.sm.sessions {
        let emotion = state
            .emotions
            .get(key)
            .map_or(EmotionState::Neutral, |e| e.current_state());
        let subs: Vec<DebugSubagentInfo> = rec
            .subagents
            .values()
            .map(|sub| {
                let info = DebugSubagentInfo {
                    parent_provider: key.provider,
                    parent_session_id: key.session_id.clone(),
                    id: sub.info.id.clone(),
                    role: sub.info.role.clone(),
                    status: sub.info.status,
                    displayed_state: sub.displayed_task,
                    summary: sub.summary.clone(),
                    has_alert: sub.has_alert,
                };
                all_subagents.push(info.clone());
                info
            })
            .collect();
        active_sessions.push(DebugSessionInfo {
            provider: key.provider,
            session_id: key.session_id.clone(),
            workspace_label: rec.workspace_label.clone(),
            model: rec.model.clone(),
            state: rec.displayed_state,
            derived_state: rec.derived_state,
            emotion,
            hue_slot: rec.hue_slot,
            surfaced: rec.surfaced,
            pending_permissions: rec.pending_permissions.len(),
            pending_questions: rec.pending_questions.len(),
            long_wait_hint: rec.long_wait_hint,
            tool_calls_today: rec.tool_calls_today,
            subagents: subs,
        });
    }

    let (primary_state, active_emotion) = pick_primary_session_state(state);
    let usage_rollup = compute_usage_summary(state);
    let is_wide = state
        .media
        .as_ref()
        .is_some_and(|m| is_wide_art(m.art_width, m.art_height))
        || state.active_lyric.metadata.is_wide_art;

    let mv_badge_text = if state.show_mv_badge() {
        Some(format!(
            "MV +{:.1}s",
            state.active_lyric.metadata.offtopic_total_s
        ))
    } else {
        None
    };

    let closed_notch_layout = DebugClosedLayout {
        mode: closed.mode,
        max_total_w_dp: closed.max_total_w_dp,
        body_w_dp: closed.body_w_dp,
        total_w_with_ears_dp: closed.body_w_dp + notchi_ui::CLOSED_EARS_TOTAL_DP,
        height_dp: closed.height_dp,
        compact: closed.compact,
        visible_mascots: closed.visible_mascots,
        show_alert_badge: closed.show_alert_badge,
        show_lyrics: closed.show_lyrics,
        show_eq: closed.show_eq,
        show_ring: closed.show_ring,
        alert_text: closed.alert_text,
    };

    let expanded_scene_summary =
        summarize_scene(&built.scene, state.show_mv_badge(), mv_badge_text);
    let hit_test_summary = summarize_hit_test(&built.scene.hit_test);

    DebugStateSnapshot {
        active_sessions,
        subagents: all_subagents,
        primary_state,
        active_emotion,
        usage_rollup,
        lyrics_frame: state.active_lyric.clone(),
        lyrics_lines_count: state.lyrics_lines.len(),
        is_wide_art: is_wide,
        closed_notch_mode: closed.mode,
        closed_notch_layout,
        expanded: state.expanded,
        active_tab: state.active_tab,
        expanded_scene_summary,
        hit_test_summary,
        frame_demand: built.scene.frame_demand,
        seek_history,
        media: state.media.clone(),
        now_epoch_ms: state.now_epoch_ms,
        now_mono_s,
    }
}

fn pick_primary_session_state(state: &AppState) -> (NotchiState, EmotionState) {
    let pick_key: Option<&ProviderSessionKey> = state
        .sm
        .selected_session
        .as_ref()
        .filter(|k| state.sm.sessions.contains_key(*k))
        .or_else(|| state.sm.sessions.keys().next());

    let Some(key) = pick_key else {
        return (NotchiState::Idle, EmotionState::Neutral);
    };
    let rec: Option<&SessionRecord> = state.sm.sessions.get(key);
    let st = rec.map_or(NotchiState::Idle, |r| {
        if r.derived_state.is_alert() {
            r.derived_state
        } else {
            r.displayed_state
        }
    });
    let emo = state
        .emotions
        .get(key)
        .map_or(EmotionState::Neutral, |e| e.current_state());
    (st, emo)
}

fn compute_usage_summary(state: &AppState) -> DebugUsageSummary {
    let now_ms = state.now_epoch_ms;
    let active = state.compute_usage_rollup(now_ms);
    let all = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        state.usage_window,
        now_ms,
        None,
        None,
    );
    let antigravity = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        CostWindow::Today,
        now_ms,
        Some(AgentProvider::Antigravity),
        None,
    );
    let open_code = notchi_protocol::CostRollup::compute_rollup(
        &state.usage_records,
        &state.pricing,
        CostWindow::Today,
        now_ms,
        Some(AgentProvider::OpenCode),
        None,
    );
    DebugUsageSummary {
        activity_only: active.activity_only,
        display_note: active.display_note.clone(),
        total_cost_usd: active.total_cost_usd,
        total_tokens: active.total_tokens(),
        total_tool_calls: active.total_tool_calls,
        record_count: state.usage_records.len(),
        all,
        antigravity,
        open_code,
    }
}

fn summarize_scene(
    scene: &RenderScene,
    show_mv_badge: bool,
    mv_badge_text: Option<String>,
) -> DebugSceneSummary {
    let mut sprite_blits = 0usize;
    let mut image_blits = 0usize;
    let mut text_runs = Vec::new();
    for prim in &scene.primitives {
        match prim {
            ScenePrimitive::SpriteBlit(_) => sprite_blits += 1,
            ScenePrimitive::ImageBlit(_) => image_blits += 1,
            ScenePrimitive::TextRun(run) if !run.text.is_empty() => {
                text_runs.push(run.text.clone());
            }
            _ => {}
        }
    }
    DebugSceneSummary {
        canvas_size_dp: scene.canvas_size_dp,
        primitive_count: scene.primitives.len(),
        sprite_blits,
        image_blits,
        text_run_count: text_runs.len(),
        text_runs,
        balanced_clips: scene.has_balanced_clips(),
        wants_keyboard_focus: scene.wants_keyboard_focus,
        show_mv_badge,
        mv_badge_text,
    }
}

fn summarize_hit_test(hit_test: &HitTestFrame) -> DebugHitTestSummary {
    DebugHitTestSummary {
        silhouette: hit_test.silhouette,
        extra_margin_dip: hit_test.extra_margin_dip,
        shrink_immediate: hit_test.shrink_immediate,
        zone_count: hit_test.zones.len(),
        zones: hit_test.zones.clone(),
    }
}

/// Logs any unhandled `HostEffect` in headless mode cleanly without external side effects.
pub fn log_ignored_headless_effect(effect: &HostEffect) {
    tracing::debug!(?effect, "headless host effect noted");
}
