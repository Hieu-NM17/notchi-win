//! Application UI state, settings, `UiAction` dispatch, and host side-effect queue.

use std::collections::BTreeMap;

use notchi_protocol::{
    ActiveLyricFrame, AgentProvider, CostRollup, CostWindow, HookEnvelope, HookHealth, LyricLine,
    MediaCommand, MediaSnapshot, OpenCodeApiVersion, PricingCatalog, ProviderSessionKey,
    UsageRecord, GLOBAL_OFFSET_MAX_DS, GLOBAL_OFFSET_MIN_DS, TRACK_OFFSET_MAX_DS,
    TRACK_OFFSET_MIN_DS,
};
use serde::{Deserialize, Serialize};

use crate::emotion::{EmotionConsentConfig, EmotionEngine};
use crate::sky::{SkyMode, TerrainKind};
use crate::spring::NotchSprings;
use crate::sprites::HUE_SLOT_COUNT;
use crate::state_machine::{NotchiStateMachine, SleepRetirement, StateEffect};

/// Expanded panel tabs with canonical spring-morphed dimensions (`ADR-007`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActiveTab {
    #[default]
    Notchi,
    Lyrics,
    Usage,
    Settings,
}

impl ActiveTab {
    /// Ordered tabs rendered in the shared `36 dp` header capsule.
    pub const ALL: [Self; 4] = [Self::Notchi, Self::Lyrics, Self::Usage, Self::Settings];

    /// Display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Notchi => "Notchi",
            Self::Lyrics => "Lyrics",
            Self::Usage => "Usage",
            Self::Settings => "Settings",
        }
    }

    /// Numeric tab index `0..=3`.
    pub const fn index(self) -> usize {
        match self {
            Self::Notchi => 0,
            Self::Lyrics => 1,
            Self::Usage => 2,
            Self::Settings => 3,
        }
    }

    /// Canonical expanded body size `(width_dp, height_dp)` per ADR-007.
    pub const fn panel_size_dp(self, island_only: bool) -> (f32, f32) {
        match self {
            Self::Notchi if island_only => (480.0, 155.0),
            Self::Notchi => (480.0, 420.0),
            Self::Lyrics => (560.0, 340.0),
            Self::Usage => (480.0, 400.0),
            Self::Settings => (480.0, 420.0),
        }
    }
}

/// User override for closed-notch coexistence selection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum CoexistenceOverride {
    #[default]
    Auto,
    AgentsPriority,
    LyricsPriority,
    AgentsOnly,
}

/// OpenCode plugin API mode selector in Settings.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum OpenCodeModeOverride {
    #[default]
    Auto,
    V1,
    V2,
}

impl OpenCodeModeOverride {
    pub const ALL: [Self; 3] = [Self::Auto, Self::V1, Self::V2];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::V1 => "V1",
            Self::V2 => "V2",
        }
    }
}

/// Monitor pinning preference (`Follow Cursor` intentionally deferred post-v1 per ADR-007).
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MonitorChoice {
    #[default]
    Primary,
    DeviceId {
        id: String,
        label: String,
    },
}

/// Boolean toggles surfaced in the Settings tab.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SettingToggle {
    ClosedLyrics,
    SponsorBlock,
    NetEase,
    TimedText,
    UiaBrowserUrl,
    Sounds,
    Autostart,
    ReducedMotion,
    EmotionRemote,
    EmotionLocalHttpLoopback,
}

/// User-switchable design direction for the opened Notchi overlay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DesignStyle {
    /// Google Material 3 Dark tonal system.
    #[default]
    Google,
    /// Anthropic Warm Ink Editorial system.
    Anthropic,
}

impl DesignStyle {
    /// All supported design directions in display order.
    pub const ALL: [Self; 2] = [Self::Google, Self::Anthropic];

    /// Compact display label.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Google => "Google",
            Self::Anthropic => "Anthropic",
        }
    }

    /// Full descriptive display label for Settings preview cards.
    pub const fn full_label(self) -> &'static str {
        match self {
            Self::Google => "Google Standard",
            Self::Anthropic => "Anthropic Standard",
        }
    }

    /// Returns the opposite design direction for single-click toggling.
    pub const fn toggled(self) -> Self {
        match self {
            Self::Google => Self::Anthropic,
            Self::Anthropic => Self::Google,
        }
    }
}

impl<'de> Deserialize<'de> for DesignStyle {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        // Tolerant deserialization: unknown future strings or null fall back to `Google`
        // rather than discarding all saved preferences in `settings.json`.
        struct DesignStyleVisitor;

        impl serde::de::Visitor<'_> for DesignStyleVisitor {
            type Value = DesignStyle;

            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a design style string (\"google\" or \"anthropic\") or null")
            }

            fn visit_str<E>(self, v: &str) -> Result<Self::Value, E> {
                if v.eq_ignore_ascii_case("anthropic") {
                    Ok(DesignStyle::Anthropic)
                } else {
                    Ok(DesignStyle::Google)
                }
            }

            fn visit_unit<E>(self) -> Result<Self::Value, E> {
                Ok(DesignStyle::Google)
            }

            fn visit_none<E>(self) -> Result<Self::Value, E> {
                Ok(DesignStyle::Google)
            }
        }

        deserializer.deserialize_any(DesignStyleVisitor)
    }
}

/// Persistent user preferences for `notchi-win`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NotchSettings {
    #[serde(default)]
    pub design_style: DesignStyle,
    pub monitor: MonitorChoice,
    pub closed_lyrics_enabled: bool,
    pub coexistence_mode: CoexistenceOverride,
    /// Opt-in SponsorBlock MV intro skipping (default ON; dormant without `video_id`).
    pub sponsorblock_enabled: bool,
    /// Opt-in NetEase Cloud Music fallback (default **OFF**).
    pub netease_enabled: bool,
    /// Opt-in experimental YouTube TimedText captions (default **OFF**).
    pub timedtext_enabled: bool,
    /// Opt-in UIA browser URL inspection (default **OFF**).
    pub uia_browser_url_enabled: bool,
    /// Global lyric timing offset in deciseconds (`±50` = `±5.0 s`, `+` delays lyrics).
    pub global_offset_ds: i32,
    /// Current per-track lyric timing offset in deciseconds (`±300` = `±30.0 s`, `+` delays lyrics).
    pub track_offset_ds: i32,
    pub sky_mode: SkyMode,
    pub terrain: TerrainKind,
    pub reduced_motion: bool,
    pub sleep_retirement: SleepRetirement,
    pub sounds_enabled: bool,
    pub muted: bool,
    pub autostart_enabled: bool,
    pub hotkey: String,
    pub opencode_mode: OpenCodeModeOverride,
    pub emotion_config: EmotionConsentConfig,
}

impl Default for NotchSettings {
    fn default() -> Self {
        Self {
            design_style: DesignStyle::Google,
            monitor: MonitorChoice::Primary,
            closed_lyrics_enabled: true,
            coexistence_mode: CoexistenceOverride::Auto,
            sponsorblock_enabled: true,
            netease_enabled: false,
            timedtext_enabled: false,
            uia_browser_url_enabled: false,
            global_offset_ds: 0,
            track_offset_ds: 0,
            sky_mode: SkyMode::AutoSolar,
            terrain: TerrainKind::Grassland,
            reduced_motion: false,
            sleep_retirement: SleepRetirement::Hour2,
            sounds_enabled: true,
            muted: false,
            autostart_enabled: false,
            hotkey: "Win+Shift+N".to_owned(),
            opencode_mode: OpenCodeModeOverride::Auto,
            emotion_config: EmotionConsentConfig::default(),
        }
    }
}

/// Live integration health telemetry displayed as LEDs in the Settings tab.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct IntegrationStatus {
    pub antigravity_health: HookHealth,
    pub opencode_health: HookHealth,
    pub opencode_detected_version: OpenCodeApiVersion,
    pub stale_antigravity_cli_warning: bool,
    pub last_test_hook_result: Option<String>,
    /// Active progress label while Antigravity install/repair/uninstall/test runs.
    #[serde(default)]
    pub antigravity_busy: Option<String>,
    /// Active progress label while OpenCode install/repair/uninstall runs.
    #[serde(default)]
    pub opencode_busy: Option<String>,
    /// Most recent Antigravity action outcome `(ok, message)`.
    #[serde(default)]
    pub antigravity_feedback: Option<(bool, String)>,
    /// Most recent OpenCode action outcome `(ok, message)`.
    #[serde(default)]
    pub opencode_feedback: Option<(bool, String)>,
}

impl Default for IntegrationStatus {
    fn default() -> Self {
        Self {
            antigravity_health: HookHealth::Missing,
            opencode_health: HookHealth::Missing,
            opencode_detected_version: OpenCodeApiVersion::Unknown,
            stale_antigravity_cli_warning: false,
            last_test_hook_result: None,
            antigravity_busy: None,
            opencode_busy: None,
            antigravity_feedback: None,
            opencode_feedback: None,
        }
    }
}

/// Transient status pill/toast shown during hook operations and completions.
#[derive(Clone, Debug, PartialEq)]
pub struct StatusToast {
    pub ok: bool,
    pub busy: bool,
    pub message: String,
    pub until_mono_s: f64,
}

/// Interactive actions emitted by clicking hit zones or host commands.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum UiAction {
    Expand,
    Collapse,
    ToggleExpand,
    TogglePin,
    ToggleMute,
    SwitchTab(ActiveTab),
    SelectSession(ProviderSessionKey),
    SetSessionColor {
        key: ProviderSessionKey,
        hue_slot: u8,
    },
    ToggleColorPopover,
    JumpToWindow(ProviderSessionKey),
    DrillSubagent(String),
    BackFromSubagent,
    ToggleIslandOnly,
    DismissPermission(ProviderSessionKey),
    SeekLyricLine(usize),
    SeekSeconds(f64),
    MediaCommand(MediaCommand),
    FocusBrowser,
    RetryLyrics,
    ToggleSponsorBlockBypass,
    ToggleSetting(SettingToggle),
    AdjustOffsetDs {
        track: bool,
        delta_ds: i32,
    },
    ResetTrackOffset,
    SetCoexistenceMode(CoexistenceOverride),
    SetDesignStyle(DesignStyle),
    ToggleDesignStyle,
    /// Scrolls the active tab's scrollable viewport (`delta_dp > 0` scrolls down).
    ScrollVertical {
        delta_dp: f32,
    },
    SetSkyMode(SkyMode),
    SetTerrainKind(TerrainKind),
    SetSleepRetirement(SleepRetirement),
    SetUsageWindow(CostWindow),
    SetUsageProvider(Option<AgentProvider>),
    SetOpenCodeMode(OpenCodeModeOverride),
    SetMonitor(MonitorChoice),
    InstallAntigravityHooks,
    UninstallAntigravityHooks,
    InstallOpenCodePlugin,
    UninstallOpenCodePlugin,
    TestHook,
    FocusEmotionKeyInput,
    BlurInput,
}

/// Outbound side-effects queued for the Win32/daemon host to execute.
#[derive(Clone, Debug, PartialEq)]
pub enum HostEffect {
    JumpToWindow(ProviderSessionKey),
    MediaCommand(MediaCommand),
    FocusBrowser,
    RetryLyrics,
    InstallAntigravityHooks,
    UninstallAntigravityHooks,
    InstallOpenCodePlugin(OpenCodeModeOverride),
    UninstallOpenCodePlugin,
    TestHook,
    PlaySound(&'static str),
    PersistSettings,
    SetAutostart(bool),
    EmotionPrompt {
        key: ProviderSessionKey,
        prompt: String,
    },
}

/// Duration of transient `AlertPreempt` banner on OpenCode `WaitingPermission`.
pub const ALERT_PREEMPT_DURATION_S: f64 = 4.0;
/// Closed notch height (`dp`) preserving Vietnamese stacked-diacritic headroom.
pub const CLOSED_NOTCH_HEIGHT_DP: f32 = 34.0;
/// Total laid-out height (`dp`) of the Settings tab scrollable column.
pub const SETTINGS_TOTAL_CONTENT_H_DP: f32 = 520.0;
/// Viewport height (`dp`) of the expanded `420 dp` body below header + bottom margin (`420 - 40 - 8`).
pub const SETTINGS_VIEWPORT_H_DP: f32 = 372.0;

/// Central headless UI state shared across event ingestion, action dispatch, and scene building.
#[derive(Clone, Debug)]
pub struct AppState {
    pub expanded: bool,
    pub pinned: bool,
    pub active_tab: ActiveTab,
    pub island_only: bool,
    pub color_popover_open: bool,
    pub drilled_subagent: Option<String>,
    pub screen_w_dp: f32,
    pub dpi_scale: f32,
    pub clock_label: String,
    pub settings: NotchSettings,
    pub integrations: IntegrationStatus,
    pub sm: NotchiStateMachine,
    pub emotions: BTreeMap<ProviderSessionKey, EmotionEngine>,
    pub media: Option<MediaSnapshot>,
    pub active_lyric: ActiveLyricFrame,
    pub lyrics_lines: Vec<LyricLine>,
    pub lyrics_loading: bool,
    pub sponsorblock_bypassed: bool,
    pub usage_records: Vec<UsageRecord>,
    pub pricing: PricingCatalog,
    pub usage_window: CostWindow,
    pub usage_provider_filter: Option<AgentProvider>,
    pub usage_budget_usd: f64,
    pub usage_elapsed_fraction: f64,
    pub springs: NotchSprings,
    pub alert_preempt_until_mono_s: Option<f64>,
    pub alert_preempt_text: String,
    pub status_toast: Option<StatusToast>,
    pub wants_keyboard_focus: bool,
    pub shrink_immediate_pending: bool,
    pub hovered_zone: Option<u32>,
    pub feed_scroll_dp: f32,
    pub lyrics_plain_scroll_dp: f32,
    pub settings_scroll_dp: f32,
    pub active_lyric_line_changed_mono_s: f64,
    last_line_index: Option<usize>,
    last_mono_s: f64,
    pub now_epoch_ms: u64,
    pub host_effects: Vec<HostEffect>,
}

impl Default for AppState {
    fn default() -> Self {
        Self::new(1920.0, 1.0)
    }
}

impl AppState {
    /// Creates a new collapsed `AppState` configured for `screen_w_dp` at `dpi_scale`.
    pub fn new(screen_w_dp: f32, dpi_scale: f32) -> Self {
        Self {
            expanded: false,
            pinned: false,
            active_tab: ActiveTab::Notchi,
            island_only: false,
            color_popover_open: false,
            drilled_subagent: None,
            screen_w_dp: screen_w_dp.max(640.0),
            dpi_scale: dpi_scale.max(0.5),
            clock_label: "12:00".to_owned(),
            settings: NotchSettings::default(),
            integrations: IntegrationStatus::default(),
            sm: NotchiStateMachine::new(),
            emotions: BTreeMap::new(),
            media: None,
            active_lyric: ActiveLyricFrame::default(),
            lyrics_lines: Vec::new(),
            lyrics_loading: false,
            sponsorblock_bypassed: false,
            usage_records: Vec::new(),
            pricing: PricingCatalog::default_catalog(),
            usage_window: CostWindow::Today,
            usage_provider_filter: None,
            usage_budget_usd: 20.0,
            usage_elapsed_fraction: 0.5,
            springs: NotchSprings::new(150.0, CLOSED_NOTCH_HEIGHT_DP as f64, 6.0, 12.0),
            alert_preempt_until_mono_s: None,
            alert_preempt_text: String::new(),
            status_toast: None,
            wants_keyboard_focus: false,
            shrink_immediate_pending: false,
            hovered_zone: None,
            feed_scroll_dp: 0.0,
            lyrics_plain_scroll_dp: 0.0,
            settings_scroll_dp: 0.0,
            active_lyric_line_changed_mono_s: 0.0,
            last_line_index: None,
            last_mono_s: 0.0,
            now_epoch_ms: 0,
            host_effects: Vec::new(),
        }
    }

    /// Sets or replaces the transient status toast displayed in Settings and closed notch.
    pub fn set_status_toast(
        &mut self,
        ok: bool,
        busy: bool,
        message: impl Into<String>,
        now_mono_s: f64,
        ttl_s: f64,
    ) {
        self.status_toast = Some(StatusToast {
            ok,
            busy,
            message: message.into(),
            until_mono_s: now_mono_s + ttl_s.max(0.5),
        });
    }

    /// Returns the currently visible status toast, if any.
    #[must_use]
    pub fn active_status_toast(&self, now_mono_s: f64) -> Option<&StatusToast> {
        self.status_toast
            .as_ref()
            .filter(|t| t.busy || now_mono_s < t.until_mono_s)
    }

    /// Removes all tracked sessions and emotion state for an uninstalled provider.
    pub fn purge_provider_sessions(&mut self, provider: AgentProvider) {
        self.sm.remove_provider_sessions(provider);
        self.emotions.retain(|k, _| k.provider != provider);
        if self.drilled_subagent.is_some()
            && self.sm.active_session().is_none_or(|s| {
                !s.subagents
                    .contains_key(self.drilled_subagent.as_deref().unwrap_or(""))
            })
        {
            self.drilled_subagent = None;
        }
        if !self.sm.any_waiting_permission() {
            self.alert_preempt_until_mono_s = None;
            self.alert_preempt_text.clear();
            self.springs.set_alert_visible(false);
        }
    }

    /// Updates wall-clock Unix epoch timestamp (ms) used for Usage cost/token rollups.
    pub fn set_now_epoch_ms(&mut self, epoch_ms: u64) {
        self.now_epoch_ms = epoch_ms;
    }

    /// Ingests an agent hook envelope into the state machine and bilingual emotion engine.
    pub fn ingest_envelope(&mut self, env: &HookEnvelope, now_mono_s: f64) {
        let effects = self.sm.apply_envelope(env, now_mono_s);
        for effect in effects {
            match effect {
                StateEffect::AlertPreempt(key) => {
                    let msg = self
                        .sm
                        .sessions
                        .get(&key)
                        .and_then(|s| s.active_alert_summary())
                        .unwrap_or("Allow tool call?")
                        .to_owned();
                    self.alert_preempt_text = msg;
                    self.alert_preempt_until_mono_s = Some(now_mono_s + ALERT_PREEMPT_DURATION_S);
                    self.springs.set_alert_visible(true);
                }
                StateEffect::ChimePermission => {
                    if self.settings.sounds_enabled && !self.settings.muted {
                        self.host_effects.push(HostEffect::PlaySound("permission"));
                    }
                }
                StateEffect::ChimeQuestion => {
                    if self.settings.sounds_enabled && !self.settings.muted {
                        self.host_effects.push(HostEffect::PlaySound("question"));
                    }
                }
                StateEffect::ChimeComplete => {
                    if self.settings.sounds_enabled && !self.settings.muted {
                        self.host_effects.push(HostEffect::PlaySound("complete"));
                    }
                }
                StateEffect::HopMascot(_) => {
                    self.springs.trigger_mascot_hop(-140.0);
                }
                StateEffect::EmotionPrompt { key, prompt } => {
                    let engine = self.emotions.entry(key.clone()).or_default();
                    engine.ingest_prompt(&prompt, now_mono_s);
                    if self.settings.emotion_config.remote_enabled
                        && self.settings.emotion_config.consent_granted
                    {
                        self.host_effects
                            .push(HostEffect::EmotionPrompt { key, prompt });
                    }
                }
                StateEffect::SessionRemoved(key) => {
                    self.emotions.remove(&key);
                }
            }
        }
        if !self.sm.any_waiting_permission() {
            self.alert_preempt_until_mono_s = None;
            self.alert_preempt_text.clear();
            self.springs.set_alert_visible(false);
        }
    }

    /// Updates media snapshot and current evaluated lyric frame.
    pub fn update_media(
        &mut self,
        media: Option<MediaSnapshot>,
        active_lyric: ActiveLyricFrame,
        now_mono_s: f64,
    ) {
        let track_changed = self.media.as_ref().map(|m| m.track_key.as_str())
            != media.as_ref().map(|m| m.track_key.as_str());
        if track_changed {
            self.sponsorblock_bypassed = false;
            self.lyrics_plain_scroll_dp = 0.0;
            self.settings.track_offset_ds = active_lyric.metadata.track_offset_ds;
        }
        if active_lyric.line_index != self.last_line_index {
            self.last_line_index = active_lyric.line_index;
            self.active_lyric_line_changed_mono_s = now_mono_s;
            self.springs.lyric_pan_x.snap(0.0);
        }
        self.media = media;
        self.active_lyric = active_lyric;
    }

    /// Dispatches a [`UiAction`] and updates springs, state, focus, and host effects.
    pub fn apply_action(&mut self, action: UiAction, now_mono_s: f64) {
        match action {
            UiAction::Expand => {
                if !self.expanded {
                    self.expanded = true;
                    self.shrink_immediate_pending = false;
                    let (w, h) = self.active_tab.panel_size_dp(self.island_only);
                    self.springs.morph_notch(
                        w as f64,
                        h as f64,
                        notchi_protocol::OPEN_TOP_RADIUS_DP as f64,
                        notchi_protocol::OPEN_BOTTOM_RADIUS_DP as f64,
                        true,
                    );
                }
            }
            UiAction::Collapse => {
                if self.expanded {
                    self.expanded = false;
                    self.color_popover_open = false;
                    self.wants_keyboard_focus = false;
                    self.shrink_immediate_pending = true;
                    let closed_w =
                        crate::layout::compute_closed_notch_layout(self, now_mono_s).body_w_dp;
                    self.springs.morph_notch(
                        closed_w as f64,
                        CLOSED_NOTCH_HEIGHT_DP as f64,
                        notchi_protocol::CLOSED_TOP_RADIUS_DP as f64,
                        12.0,
                        false,
                    );
                }
            }
            UiAction::ToggleExpand => {
                if self.expanded {
                    self.apply_action(UiAction::Collapse, now_mono_s);
                } else {
                    self.apply_action(UiAction::Expand, now_mono_s);
                }
            }
            UiAction::TogglePin => {
                self.pinned = !self.pinned;
            }
            UiAction::ToggleMute => {
                self.settings.muted = !self.settings.muted;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::SwitchTab(tab) => {
                let (old_w, old_h) = self.active_tab.panel_size_dp(self.island_only);
                let (new_w, new_h) = tab.panel_size_dp(self.island_only);
                if new_w < old_w || new_h < old_h {
                    self.shrink_immediate_pending = true;
                }
                self.active_tab = tab;
                self.color_popover_open = false;
                self.drilled_subagent = None;
                // Declarative focus hygiene: always clear keyboard focus on tab change.
                self.wants_keyboard_focus = false;
                self.springs.set_tab(tab.index() as f64);
                if self.expanded {
                    self.springs.morph_notch(
                        new_w as f64,
                        new_h as f64,
                        notchi_protocol::OPEN_TOP_RADIUS_DP as f64,
                        notchi_protocol::OPEN_BOTTOM_RADIUS_DP as f64,
                        true,
                    );
                }
            }
            UiAction::SelectSession(key) => {
                if self.sm.sessions.contains_key(&key) {
                    self.sm.selected_session = Some(key);
                    self.drilled_subagent = None;
                    self.color_popover_open = false;
                    self.springs.trigger_mascot_hop(-110.0);
                }
            }
            UiAction::SetSessionColor { key, hue_slot } => {
                if let Some(rec) = self.sm.sessions.get_mut(&key) {
                    rec.hue_slot = hue_slot % (HUE_SLOT_COUNT as u8);
                }
                self.color_popover_open = false;
            }
            UiAction::ToggleColorPopover => {
                self.color_popover_open = !self.color_popover_open;
            }
            UiAction::JumpToWindow(key) => {
                self.host_effects.push(HostEffect::JumpToWindow(key));
            }
            UiAction::DrillSubagent(id) => {
                self.drilled_subagent = Some(id);
            }
            UiAction::BackFromSubagent => {
                self.drilled_subagent = None;
            }
            UiAction::ToggleIslandOnly => {
                self.island_only = !self.island_only;
                if self.island_only {
                    self.shrink_immediate_pending = true;
                }
                if self.expanded && self.active_tab == ActiveTab::Notchi {
                    let (w, h) = self.active_tab.panel_size_dp(self.island_only);
                    self.springs.morph_notch(
                        w as f64,
                        h as f64,
                        notchi_protocol::OPEN_TOP_RADIUS_DP as f64,
                        notchi_protocol::OPEN_BOTTOM_RADIUS_DP as f64,
                        true,
                    );
                }
            }
            UiAction::DismissPermission(key) => {
                if self.sm.dismiss_permission(&key, now_mono_s) && !self.sm.any_waiting_permission()
                {
                    self.alert_preempt_until_mono_s = None;
                    self.alert_preempt_text.clear();
                    self.springs.set_alert_visible(false);
                }
            }
            UiAction::SeekLyricLine(idx) => {
                self.host_effects
                    .push(HostEffect::MediaCommand(MediaCommand::SeekLine(idx)));
            }
            UiAction::SeekSeconds(sec) => {
                self.host_effects
                    .push(HostEffect::MediaCommand(MediaCommand::SeekSeconds(sec)));
            }
            UiAction::MediaCommand(cmd) => {
                self.host_effects.push(HostEffect::MediaCommand(cmd));
            }
            UiAction::FocusBrowser => {
                self.host_effects.push(HostEffect::FocusBrowser);
            }
            UiAction::RetryLyrics => {
                if self.media.is_some() {
                    self.lyrics_loading = true;
                }
                self.host_effects.push(HostEffect::RetryLyrics);
            }
            UiAction::ToggleSponsorBlockBypass => {
                self.sponsorblock_bypassed = !self.sponsorblock_bypassed;
            }
            UiAction::ToggleSetting(toggle) => {
                match toggle {
                    SettingToggle::ClosedLyrics => {
                        self.settings.closed_lyrics_enabled = !self.settings.closed_lyrics_enabled;
                    }
                    SettingToggle::SponsorBlock => {
                        self.settings.sponsorblock_enabled = !self.settings.sponsorblock_enabled;
                    }
                    SettingToggle::NetEase => {
                        self.settings.netease_enabled = !self.settings.netease_enabled;
                    }
                    SettingToggle::TimedText => {
                        self.settings.timedtext_enabled = !self.settings.timedtext_enabled;
                    }
                    SettingToggle::UiaBrowserUrl => {
                        self.settings.uia_browser_url_enabled =
                            !self.settings.uia_browser_url_enabled;
                    }
                    SettingToggle::Sounds => {
                        self.settings.sounds_enabled = !self.settings.sounds_enabled;
                    }
                    SettingToggle::Autostart => {
                        self.settings.autostart_enabled = !self.settings.autostart_enabled;
                        self.host_effects
                            .push(HostEffect::SetAutostart(self.settings.autostart_enabled));
                    }
                    SettingToggle::ReducedMotion => {
                        self.settings.reduced_motion = !self.settings.reduced_motion;
                        self.springs
                            .set_reduced_motion(self.settings.reduced_motion);
                    }
                    SettingToggle::EmotionRemote => {
                        let next = !self.settings.emotion_config.remote_enabled;
                        self.settings.emotion_config.remote_enabled = next;
                        if next {
                            self.settings.emotion_config.consent_granted = true;
                        }
                    }
                    SettingToggle::EmotionLocalHttpLoopback => {
                        self.settings.emotion_config.allow_local_http_loopback =
                            !self.settings.emotion_config.allow_local_http_loopback;
                    }
                }
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::AdjustOffsetDs { track, delta_ds } => {
                if track {
                    self.settings.track_offset_ds = self
                        .settings
                        .track_offset_ds
                        .saturating_add(delta_ds)
                        .clamp(TRACK_OFFSET_MIN_DS, TRACK_OFFSET_MAX_DS);
                    self.active_lyric.metadata.track_offset_ds = self.settings.track_offset_ds;
                    self.host_effects.push(HostEffect::MediaCommand(
                        MediaCommand::AdjustTrackOffsetDs(delta_ds),
                    ));
                } else {
                    self.settings.global_offset_ds = self
                        .settings
                        .global_offset_ds
                        .saturating_add(delta_ds)
                        .clamp(GLOBAL_OFFSET_MIN_DS, GLOBAL_OFFSET_MAX_DS);
                    self.active_lyric.metadata.global_offset_ds = self.settings.global_offset_ds;
                    self.host_effects.push(HostEffect::MediaCommand(
                        MediaCommand::AdjustGlobalOffsetDs(delta_ds),
                    ));
                }
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::ResetTrackOffset => {
                let delta = -self.settings.track_offset_ds;
                self.settings.track_offset_ds = 0;
                self.active_lyric.metadata.track_offset_ds = 0;
                if delta != 0 {
                    self.host_effects.push(HostEffect::MediaCommand(
                        MediaCommand::AdjustTrackOffsetDs(delta),
                    ));
                }
            }
            UiAction::SetCoexistenceMode(mode) => {
                self.settings.coexistence_mode = mode;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::SetDesignStyle(style) => {
                self.settings.design_style = style;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::ToggleDesignStyle => {
                self.settings.design_style = self.settings.design_style.toggled();
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::ScrollVertical { delta_dp } => {
                if !self.expanded || !delta_dp.is_finite() {
                    return;
                }
                match self.active_tab {
                    ActiveTab::Notchi => {
                        let max_feed = self.sm.active_session().map_or(0.0, |rec| {
                            let mut used = 112.0_f32 + 8.0 + 30.0; // island + gap + session row
                            if self.sm.sorted_surfaced_keys().len() >= 2 {
                                used += 30.0;
                            }
                            if rec.derived_state == notchi_protocol::NotchiState::WaitingPermission
                            {
                                used += 46.0;
                            } else if rec.long_wait_hint {
                                used += 32.0;
                            }
                            // Expanded Notchi content_h = 420 - 40 - 8 = 372; footer + gap = 30.
                            let feed_h = (SETTINGS_VIEWPORT_H_DP - used - 30.0).max(40.0);
                            let rows = rec.activity.len().min(12) as f32;
                            (rows * 24.0 + 12.0 - feed_h).max(0.0)
                        });
                        self.feed_scroll_dp = (self.feed_scroll_dp + delta_dp).clamp(0.0, max_feed);
                    }
                    ActiveTab::Lyrics => {
                        // Lyrics col_rect.h = 340 - 40 - 8 - 12 = 280 dp.
                        let max_lyrics = (self.lyrics_lines.len() as f32 * 24.0 - 280.0).max(0.0);
                        self.lyrics_plain_scroll_dp =
                            (self.lyrics_plain_scroll_dp + delta_dp).clamp(0.0, max_lyrics);
                    }
                    ActiveTab::Settings => {
                        let max_settings =
                            (SETTINGS_TOTAL_CONTENT_H_DP - SETTINGS_VIEWPORT_H_DP).max(0.0);
                        self.settings_scroll_dp =
                            (self.settings_scroll_dp + delta_dp).clamp(0.0, max_settings);
                    }
                    ActiveTab::Usage => {}
                }
            }
            UiAction::SetSkyMode(mode) => {
                self.settings.sky_mode = mode;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::SetTerrainKind(terrain) => {
                self.settings.terrain = terrain;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::SetSleepRetirement(preset) => {
                self.settings.sleep_retirement = preset;
                self.sm.sleep_retirement = preset;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::SetUsageWindow(win) => {
                self.usage_window = win;
            }
            UiAction::SetUsageProvider(provider) => {
                self.usage_provider_filter = provider;
            }
            UiAction::SetOpenCodeMode(mode) => {
                self.settings.opencode_mode = mode;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::SetMonitor(monitor) => {
                self.settings.monitor = monitor;
                self.host_effects.push(HostEffect::PersistSettings);
            }
            UiAction::InstallAntigravityHooks => {
                self.integrations.antigravity_busy =
                    Some("Installing / repairing hooks…".to_owned());
                self.integrations.last_test_hook_result = None;
                self.integrations.antigravity_feedback = None;
                self.set_status_toast(
                    true,
                    true,
                    "Antigravity: installing hooks…",
                    now_mono_s,
                    15.0,
                );
                self.host_effects.push(HostEffect::InstallAntigravityHooks);
            }
            UiAction::UninstallAntigravityHooks => {
                self.integrations.antigravity_busy = Some("Uninstalling hooks…".to_owned());
                self.integrations.last_test_hook_result = None;
                self.integrations.antigravity_feedback = None;
                self.purge_provider_sessions(AgentProvider::Antigravity);
                self.set_status_toast(
                    true,
                    true,
                    "Antigravity: uninstalling hooks…",
                    now_mono_s,
                    15.0,
                );
                self.host_effects
                    .push(HostEffect::UninstallAntigravityHooks);
            }
            UiAction::InstallOpenCodePlugin => {
                self.integrations.opencode_busy = Some("Installing / repairing plugin…".to_owned());
                self.integrations.opencode_feedback = None;
                self.set_status_toast(true, true, "OpenCode: installing plugin…", now_mono_s, 15.0);
                self.host_effects.push(HostEffect::InstallOpenCodePlugin(
                    self.settings.opencode_mode,
                ));
            }
            UiAction::UninstallOpenCodePlugin => {
                self.integrations.opencode_busy = Some("Uninstalling plugin…".to_owned());
                self.integrations.opencode_feedback = None;
                self.purge_provider_sessions(AgentProvider::OpenCode);
                self.set_status_toast(
                    true,
                    true,
                    "OpenCode: uninstalling plugin…",
                    now_mono_s,
                    15.0,
                );
                self.host_effects.push(HostEffect::UninstallOpenCodePlugin);
            }
            UiAction::TestHook => {
                self.integrations.antigravity_busy = Some("Testing hook…".to_owned());
                self.set_status_toast(true, true, "Running hook self-test…", now_mono_s, 15.0);
                self.host_effects.push(HostEffect::TestHook);
            }
            UiAction::FocusEmotionKeyInput => {
                self.wants_keyboard_focus = self.expanded && self.active_tab == ActiveTab::Settings;
            }
            UiAction::BlurInput => {
                self.wants_keyboard_focus = false;
            }
        }
    }

    /// Advances state machine timers, emotion decay, alert banner timeout, and analytic springs.
    pub fn tick(&mut self, now_mono_s: f64) {
        let dt = (now_mono_s - self.last_mono_s).max(0.0);
        self.last_mono_s = now_mono_s;

        self.sm.tick(now_mono_s);
        for engine in self.emotions.values_mut() {
            engine.tick(now_mono_s);
        }
        if let Some(until) = self.alert_preempt_until_mono_s {
            if now_mono_s >= until && !self.sm.any_waiting_permission() {
                self.alert_preempt_until_mono_s = None;
                self.alert_preempt_text.clear();
            }
        }
        if let Some(ref toast) = self.status_toast {
            if !toast.busy && now_mono_s >= toast.until_mono_s {
                self.status_toast = None;
            }
        }

        if !self.expanded {
            let target_w = crate::layout::compute_closed_notch_layout(self, now_mono_s).body_w_dp;
            if (target_w as f64) < self.springs.width.value - 0.5 {
                self.shrink_immediate_pending = true;
            }
            self.springs.width.set_target(target_w as f64);
            self.springs
                .height
                .set_target(CLOSED_NOTCH_HEIGHT_DP as f64);
        }
        self.springs.step(dt);
    }

    /// Clears and returns the one-shot `shrink_immediate` flag after scene emission.
    pub fn take_shrink_immediate(&mut self) -> bool {
        let flag = self.shrink_immediate_pending;
        self.shrink_immediate_pending = false;
        flag
    }

    /// Drains queued outbound host side-effects.
    pub fn drain_host_effects(&mut self) -> Vec<HostEffect> {
        std::mem::take(&mut self.host_effects)
    }

    /// Computes the current Usage-tab [`CostRollup`] honoring Antigravity's honest activity-only rule.
    pub fn compute_usage_rollup(&self, now_epoch_ms: u64) -> CostRollup {
        CostRollup::compute_rollup(
            &self.usage_records,
            &self.pricing,
            self.usage_window,
            now_epoch_ms,
            self.usage_provider_filter,
            self.sm.selected_session.as_ref(),
        )
    }

    /// Returns whether the `MV +Xs` SponsorBlock badge should be visible.
    ///
    /// Strictly hidden when `offtopic_total_s == 0.0` or `!mv_shifted` (ADR-007).
    pub fn show_mv_badge(&self) -> bool {
        !self.sponsorblock_bypassed && self.active_lyric.metadata.show_mv_badge()
    }

    /// Returns peak collapsed usage ring ratio (`0.0..=1.0`, `>= 0.90` enters critical `20 dp` ring).
    pub fn collapsed_usage_ratio(&self, now_epoch_ms: u64) -> f32 {
        let rollup = CostRollup::compute_rollup(
            &self.usage_records,
            &self.pricing,
            CostWindow::Today,
            now_epoch_ms,
            None,
            None,
        );
        if self.usage_budget_usd <= 0.0 || rollup.activity_only {
            return 0.0;
        }
        rollup
            .total_cost_usd
            .map(|usd| (usd / self.usage_budget_usd).clamp(0.0, 1.0) as f32)
            .unwrap_or(0.0)
    }

    /// Returns `true` when an `AlertPreempt` banner is currently active.
    pub fn is_alert_preempt_active(&self, now_mono_s: f64) -> bool {
        self.sm.any_waiting_permission()
            || self
                .alert_preempt_until_mono_s
                .is_some_and(|until| now_mono_s < until)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offset_adjustments_clamp_in_deciseconds_and_reset() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(
            UiAction::AdjustOffsetDs {
                track: true,
                delta_ds: 500,
            },
            1.0,
        );
        assert_eq!(st.settings.track_offset_ds, TRACK_OFFSET_MAX_DS);
        st.apply_action(
            UiAction::AdjustOffsetDs {
                track: true,
                delta_ds: -1000,
            },
            1.0,
        );
        assert_eq!(st.settings.track_offset_ds, TRACK_OFFSET_MIN_DS);
        st.apply_action(UiAction::ResetTrackOffset, 1.0);
        assert_eq!(st.settings.track_offset_ds, 0);

        st.apply_action(
            UiAction::AdjustOffsetDs {
                track: false,
                delta_ds: 99,
            },
            1.0,
        );
        assert_eq!(st.settings.global_offset_ds, GLOBAL_OFFSET_MAX_DS);
        st.apply_action(
            UiAction::AdjustOffsetDs {
                track: false,
                delta_ds: -200,
            },
            1.0,
        );
        assert_eq!(st.settings.global_offset_ds, GLOBAL_OFFSET_MIN_DS);
    }

    #[test]
    fn ui_actions_emit_expected_host_effects_and_toggle_settings() {
        let mut st = AppState::new(1920.0, 1.0);
        let key = ProviderSessionKey::new(AgentProvider::OpenCode, "oc-1");
        st.apply_action(UiAction::JumpToWindow(key.clone()), 1.0);
        st.apply_action(UiAction::InstallAntigravityHooks, 1.0);
        st.apply_action(UiAction::SetOpenCodeMode(OpenCodeModeOverride::V2), 1.0);
        st.apply_action(UiAction::InstallOpenCodePlugin, 1.0);
        st.apply_action(UiAction::TestHook, 1.0);
        st.apply_action(UiAction::FocusBrowser, 1.0);
        st.apply_action(UiAction::ToggleSetting(SettingToggle::NetEase), 1.0);
        assert!(st.settings.netease_enabled);

        let effects = st.drain_host_effects();
        assert!(effects.contains(&HostEffect::JumpToWindow(key)));
        assert!(effects.contains(&HostEffect::InstallAntigravityHooks));
        assert!(effects.contains(&HostEffect::InstallOpenCodePlugin(OpenCodeModeOverride::V2)));
        assert!(effects.contains(&HostEffect::TestHook));
        assert!(effects.contains(&HostEffect::FocusBrowser));
        assert!(effects.contains(&HostEffect::PersistSettings));
    }

    #[test]
    fn subagent_and_color_actions_update_state_cleanly() {
        let mut st = AppState::new(1920.0, 1.0);
        let key = ProviderSessionKey::new(AgentProvider::Antigravity, "ag-1");
        let env = HookEnvelope {
            v: 1,
            provider: AgentProvider::Antigravity,
            session_id: "ag-1".to_owned(),
            event: notchi_protocol::EventKind::Thinking,
            ts_ms: 1000,
            cwd: Some("C:\\app".to_owned()),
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
            confidence: notchi_protocol::Confidence::Exact,
            usage_hint: None,
        };
        st.ingest_envelope(&env, 1.0);
        st.apply_action(UiAction::ToggleColorPopover, 1.0);
        assert!(st.color_popover_open);
        st.apply_action(
            UiAction::SetSessionColor {
                key: key.clone(),
                hue_slot: 4,
            },
            1.0,
        );
        assert!(!st.color_popover_open);
        assert_eq!(st.sm.sessions.get(&key).map(|s| s.hue_slot), Some(4));

        st.apply_action(UiAction::Expand, 1.0);
        st.apply_action(UiAction::ToggleIslandOnly, 1.0);
        assert!(st.island_only);
        assert_eq!(st.springs.height.target, 155.0);
        st.apply_action(UiAction::DrillSubagent("sub-1".to_owned()), 1.0);
        assert_eq!(st.drilled_subagent.as_deref(), Some("sub-1"));
        st.apply_action(UiAction::BackFromSubagent, 1.0);
        assert!(st.drilled_subagent.is_none());
    }

    #[test]
    fn switching_tab_clears_keyboard_focus_and_shrink_flags_collapse() {
        let mut st = AppState::new(1920.0, 1.0);
        st.apply_action(UiAction::Expand, 1.0);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Settings), 1.0);
        st.apply_action(UiAction::FocusEmotionKeyInput, 1.0);
        assert!(st.wants_keyboard_focus);
        st.apply_action(UiAction::SwitchTab(ActiveTab::Usage), 1.0);
        assert!(!st.wants_keyboard_focus);
        assert!(st.take_shrink_immediate());
    }

    #[test]
    fn permission_replied_clears_alert_preempt_immediately() {
        let mut st = AppState::new(1920.0, 1.0);
        let asked = HookEnvelope {
            v: 1,
            provider: AgentProvider::OpenCode,
            session_id: "oc-perm".to_owned(),
            event: notchi_protocol::EventKind::PermissionAsked,
            ts_ms: 1000,
            cwd: None,
            model: None,
            prompt_snippet: None,
            tool_name: Some("bash".to_owned()),
            tool_category: Some(notchi_protocol::ToolCategory::Exec),
            tool_call_id: Some("perm-1".to_owned()),
            tool_input_summary: Some("rm -rf target/tmp".to_owned()),
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: notchi_protocol::Confidence::Exact,
            usage_hint: None,
        };
        st.ingest_envelope(&asked, 10.0);
        assert!(st.is_alert_preempt_active(10.0));
        assert!(st.alert_preempt_until_mono_s.is_some());
        assert_eq!(st.alert_preempt_text, "rm -rf target/tmp");

        let replied = HookEnvelope {
            event: notchi_protocol::EventKind::PermissionReplied,
            ts_ms: 1100,
            ..asked
        };
        st.ingest_envelope(&replied, 10.1);
        assert!(!st.is_alert_preempt_active(10.1));
        assert!(st.alert_preempt_until_mono_s.is_none());
        assert!(st.alert_preempt_text.is_empty());
    }
}
