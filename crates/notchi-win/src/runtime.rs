//! Shared daemon runtime loop (`--headless` and GUI background coordinator),
//! loopback-rewriting HTTP transport for tests, and CLI installer/doctor helpers.

use std::collections::{HashSet, VecDeque};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use notchi_agents::{
    check_antigravity_health, collect_usage_from_db, detect_opencode_api_version,
    install_antigravity_hooks, install_opencode_plugin_with_ipc, legacy_appdata_warning,
    read_ipc_discovery, resolve_antigravity_paths_from, resolve_ipc_discovery_path,
    resolve_opencode_paths_from, resolve_opencode_storage_paths, uninstall_antigravity_hooks,
    uninstall_opencode_plugin, AntigravityHealth, AntigravityPaths, HookPlatform, OpenCodeDbSource,
    OpenCodePaths, TranscriptTailer,
};
use notchi_lyrics::{
    DiskCacheStore, HttpBytesResponse, HttpError, HttpRequestOptions, HttpResponse, HttpTransport,
    LookupRequest, LookupResult, LyricsConfig, LyricsService, MediaBackend, PlaybackTimeline,
    SystemClock, Timeline, UreqTransport, UreqTransportConfig, VideoIdHint, VideoIdResolver,
};
use notchi_protocol::{
    FrameDemand, HookEnvelope, HookHealth, MediaCommand, OpenCodeApiVersion, ProviderSessionKey,
    UsageRecord,
};
use notchi_ui::{
    AppState, HostEffect, IntegrationStatus, OpenCodeModeOverride, SettingToggle, UiAction,
};
use serde::Serialize;

use crate::config::{
    current_epoch_ms, enforce_emotion_consent, lyrics_cache_dir, resolve_data_dir,
    write_atomic_file, AppConfig,
};
use crate::daemon::{
    build_debug_snapshot, log_ignored_headless_effect, usage_record_from_envelope, DaemonMessage,
    DebugMediaRequest, DebugStateSnapshot, HealthSnapshot, RecordingMediaBackend,
};
use crate::server::{IpcServer, IpcServerConfig, CHANNEL_CAPACITY};
use crate::sqlite_loader::SystemSqliteDb;

/// Options controlling `--headless` execution.
#[derive(Debug, Clone)]
pub struct HeadlessOptions {
    pub data_dir: PathBuf,
    pub ipc_file: PathBuf,
    pub lrclib_base: Option<String>,
    pub sponsorblock_base: Option<String>,
    pub allow_http_loopback: bool,
    pub ready_file: Option<PathBuf>,
    pub quit_after_ms: Option<u64>,
    pub antigravity_enabled: bool,
    pub opencode_enabled: bool,
    pub screen_w_dp: f32,
    pub dpi_scale: f32,
    pub emotion_remote_consent: bool,
}

impl Default for HeadlessOptions {
    fn default() -> Self {
        let data_dir = resolve_data_dir();
        let ipc_file = resolve_ipc_discovery_path().unwrap_or_else(|| data_dir.join("ipc.json"));
        Self {
            data_dir,
            ipc_file,
            lrclib_base: None,
            sponsorblock_base: None,
            allow_http_loopback: false,
            ready_file: None,
            quit_after_ms: None,
            antigravity_enabled: true,
            opencode_enabled: true,
            screen_w_dp: 1920.0,
            dpi_scale: 1.0,
            emotion_remote_consent: false,
        }
    }
}

/// Optional URL-rewriting wrapper around [`UreqTransport`] so `--headless` E2E tests
/// can redirect SponsorBlock (`https://sponsor.ajay.app/...`) strictly to a loopback mock.
pub struct RoutingTransport {
    inner: UreqTransport,
    sponsorblock_base: Option<String>,
    allow_http_loopback: bool,
}

impl RoutingTransport {
    /// Builds a transport wrapper; refuses non-loopback `http://` overrides.
    pub fn new(
        sponsorblock_base: Option<String>,
        allow_http_loopback: bool,
    ) -> Result<Self, String> {
        if let Some(ref base) = sponsorblock_base {
            let trimmed = base.trim();
            if trimmed.starts_with("http://") && !(allow_http_loopback && is_loopback_http(trimmed))
            {
                return Err(format!(
                    "refusing non-loopback insecure --sponsorblock-base: {trimmed}"
                ));
            }
        }
        let inner = UreqTransport::new(UreqTransportConfig {
            allow_http_loopback,
            ..UreqTransportConfig::default()
        });
        Ok(Self {
            inner,
            sponsorblock_base: sponsorblock_base.map(|s| s.trim_end_matches('/').to_owned()),
            allow_http_loopback,
        })
    }

    fn rewrite_url(&self, url: &str) -> String {
        if self.allow_http_loopback {
            if let Some(ref sb_base) = self.sponsorblock_base {
                const SB_FULL: &str = "https://sponsor.ajay.app/api/skipSegments";
                const SB_ORIGIN: &str = "https://sponsor.ajay.app";
                if let Some(rest) = url.strip_prefix(SB_FULL) {
                    if sb_base.ends_with("/api/skipSegments") {
                        return format!("{sb_base}{rest}");
                    }
                    return format!("{sb_base}/api/skipSegments{rest}");
                }
                if let Some(rest) = url.strip_prefix(SB_ORIGIN) {
                    return format!("{sb_base}{rest}");
                }
            }
        }
        url.to_owned()
    }
}

impl HttpTransport for RoutingTransport {
    fn get_bytes(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        options: &HttpRequestOptions,
    ) -> Result<HttpBytesResponse, HttpError> {
        let target = self.rewrite_url(url);
        self.inner.get_bytes(&target, headers, options)
    }

    fn get_text(
        &self,
        url: &str,
        headers: &[(&str, &str)],
        options: &HttpRequestOptions,
    ) -> Result<HttpResponse, HttpError> {
        let target = self.rewrite_url(url);
        self.inner.get_text(&target, headers, options)
    }
}

/// Checks whether a URL uses plain `http://` strictly targeting `127.0.0.1` or `[::1]`.
#[must_use]
pub fn is_loopback_http(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or("");
    authority == "127.0.0.1"
        || authority.starts_with("127.0.0.1:")
        || authority == "[::1]"
        || authority.starts_with("[::1]:")
}

/// Host `VideoIdResolver` defaulting to no-op (ADR-005: UIA URL inspection is opt-in OFF).
pub struct HostVideoIdResolver;

impl VideoIdResolver for HostVideoIdResolver {
    fn resolve(&self, _app_id: &str, _media_title: &str) -> VideoIdHint {
        VideoIdHint::Unknown
    }
}

/// Maximum retained age for usage records (`30 days`, S7).
pub const USAGE_MAX_AGE_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
/// Maximum retained usage records (`10_000`, S7).
pub const USAGE_MAX_RECORDS: usize = 50_000;

/// Stateful core runtime coordinating `AppState`, `LyricsService`, `PlaybackTimeline`,
/// `TranscriptTailer`, and optional `SystemSqliteDb` usage polling.
pub struct DaemonRuntime {
    pub config: AppConfig,
    pub data_dir: PathBuf,
    pub app_state: AppState,
    pub lyrics_service:
        LyricsService<DiskCacheStore, RoutingTransport, SystemClock, HostVideoIdResolver>,
    pub timeline: PlaybackTimeline,
    pub media_backend: RecordingMediaBackend,
    pub transcript_tailer: TranscriptTailer,
    pub sqlite_db: Option<SystemSqliteDb>,
    pub started_ms: u64,
    pub emotion_consent_confirmed: bool,
    /// When `true` (GUI mode), `HostEffect::RetryLyrics` is returned unhandled for `LyricsWorker`.
    pub defer_lyrics_retry: bool,
    /// When `true` (GUI mode), SQLite polling is offloaded to a background worker thread.
    pub defer_db_poll: bool,
    origin: Instant,
    seen_usage_ids: HashSet<String>,
    seen_usage_order: VecDeque<String>,
    last_usage_prune_ms: u64,
    last_db_poll_mono_s: f64,
    last_db_seen_ms: u64,
    pending_transcript_paths: Vec<PathBuf>,
    home_dir: Option<PathBuf>,
}

impl DaemonRuntime {
    /// Constructs a new runtime rooted at `data_dir`.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        data_dir: PathBuf,
        config: AppConfig,
        lrclib_base: Option<String>,
        sponsorblock_base: Option<String>,
        allow_http_loopback: bool,
        screen_w_dp: f32,
        dpi_scale: f32,
        emotion_consent_confirmed: bool,
        downstream_media: Option<Arc<dyn MediaBackend>>,
    ) -> Result<Self, String> {
        if let Some(ref base) = lrclib_base {
            let trimmed = base.trim();
            if trimmed.starts_with("http://") && !(allow_http_loopback && is_loopback_http(trimmed))
            {
                return Err(format!(
                    "refusing non-loopback insecure --lrclib-base: {trimmed}"
                ));
            }
        }

        let transport = RoutingTransport::new(sponsorblock_base.clone(), allow_http_loopback)?;
        let cache_dir = lyrics_cache_dir(&data_dir);
        let cache_store = DiskCacheStore::new(cache_dir, notchi_lyrics::CacheConfig::default());
        let has_mock_override = lrclib_base.is_some() || sponsorblock_base.is_some();

        let mut lyrics_cfg = LyricsConfig {
            online_enabled: true,
            sponsorblock_enabled: config.ui.sponsorblock_enabled,
            netease_enabled: config.ui.netease_enabled,
            experimental_yt_captions: config.ui.timedtext_enabled,
            uia_browser_url_enabled: config.ui.uia_browser_url_enabled,
            global_offset_ds: config.ui.global_offset_ds,
            lrclib_base_url_override: lrclib_base,
            ..LyricsConfig::default()
        };
        // Disable rapid-skip debounce only when explicitly running against a local mock override.
        if allow_http_loopback && has_mock_override {
            lyrics_cfg.cache.negative_debounce_s = 0.0;
        }

        let lyrics_service = LyricsService::new(
            lyrics_cfg,
            cache_store,
            transport,
            SystemClock::new(),
            HostVideoIdResolver,
        );

        let mut app_state = AppState::new(screen_w_dp, dpi_scale);
        app_state.settings = config.ui.clone();
        enforce_emotion_consent(&mut app_state.settings, emotion_consent_confirmed);
        app_state.sm.sleep_retirement = app_state.settings.sleep_retirement;
        app_state
            .springs
            .set_reduced_motion(app_state.settings.reduced_motion);
        let now_ms = current_epoch_ms();
        app_state.set_now_epoch_ms(now_ms);
        app_state.clock_label = format_clock_hhmm(now_ms);

        let (db_path_opt, _) = resolve_opencode_storage_paths();
        let sqlite_db = db_path_opt.map(SystemSqliteDb::open);

        let home_dir = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from);

        Ok(Self {
            config,
            data_dir,
            app_state,
            lyrics_service,
            timeline: PlaybackTimeline::new(),
            media_backend: RecordingMediaBackend::new(downstream_media),
            transcript_tailer: TranscriptTailer::new(),
            sqlite_db,
            started_ms: now_ms,
            emotion_consent_confirmed,
            defer_lyrics_retry: false,
            defer_db_poll: false,
            origin: Instant::now(),
            seen_usage_ids: HashSet::new(),
            seen_usage_order: VecDeque::new(),
            last_usage_prune_ms: now_ms,
            last_db_poll_mono_s: -100.0,
            last_db_seen_ms: 0,
            pending_transcript_paths: Vec::new(),
            home_dir,
        })
    }

    /// Returns monotonic elapsed seconds since runtime startup.
    #[must_use]
    pub fn now_mono_s(&self) -> f64 {
        self.origin.elapsed().as_secs_f64()
    }

    /// Registers a transcript path for incremental polling (allowlist enforced by `TranscriptTailer`).
    #[allow(dead_code)]
    pub fn track_transcript(&mut self, path: PathBuf) {
        if !self.pending_transcript_paths.contains(&path) {
            self.pending_transcript_paths.push(path);
        }
    }

    /// Advances wall clock, state machine, springs, lyrics timeline, transcripts, and optional DB poll.
    pub fn tick(&mut self) -> FrameDemand {
        let now_mono = self.now_mono_s();
        let now_ms = current_epoch_ms();
        self.app_state.set_now_epoch_ms(now_ms);
        self.app_state.clock_label = format_clock_hhmm(now_ms);
        if now_ms.saturating_sub(self.last_usage_prune_ms) >= 60_000 {
            self.prune_usage_records(now_ms);
        }

        // Update active lyric evaluation if media is loaded.
        if self.app_state.media.is_some() {
            let frame = self.timeline.evaluate(now_mono);
            self.app_state.active_lyric = frame;
        }

        self.app_state.tick(now_mono);
        self.poll_transcripts();
        if !self.defer_db_poll {
            self.maybe_poll_opencode_db(now_mono);
        }

        // Return coarse frame demand hint.
        if self.app_state.expanded
            || self.app_state.springs.is_animating()
            || self
                .app_state
                .media
                .as_ref()
                .is_some_and(|m| m.is_playing && !self.app_state.active_lyric.is_buffering)
        {
            FrameDemand::Animate { fps: 60 }
        } else if let Some(wake) = self.app_state.active_lyric.next_wakeup_s {
            FrameDemand::WakeAt { mono_s: wake }
        } else {
            FrameDemand::Idle
        }
    }

    /// Inserts a usage record while enforcing bounded 30-day / `10_000`-record retention and dedup (S7).
    pub fn push_usage_record(&mut self, rec: UsageRecord, now_ms: u64) {
        if rec.ts_ms > 0 && now_ms.saturating_sub(rec.ts_ms) > USAGE_MAX_AGE_MS {
            return;
        }
        let dedup_key = rec
            .message_id
            .as_ref()
            .map(|id| format!("{}:{}", rec.provider.as_str(), id));
        if let Some(k) = dedup_key {
            if !self.seen_usage_ids.insert(k.clone()) {
                return;
            }
            self.seen_usage_order.push_back(k);
        }
        self.app_state.usage_records.push(rec);
        if self.app_state.usage_records.len() > USAGE_MAX_RECORDS
            || self.seen_usage_ids.len() > USAGE_MAX_RECORDS.saturating_mul(2)
        {
            self.prune_usage_records(now_ms);
        }
    }

    /// Prunes usage records older than 30 days and caps retained records at `10_000` (S7).
    pub fn prune_usage_records(&mut self, now_ms: u64) {
        self.last_usage_prune_ms = now_ms;
        let cutoff = now_ms.saturating_sub(USAGE_MAX_AGE_MS);
        let before = self.app_state.usage_records.len();
        self.app_state
            .usage_records
            .retain(|r| r.ts_ms == 0 || r.ts_ms >= cutoff);
        if self.app_state.usage_records.len() > USAGE_MAX_RECORDS {
            let excess = self.app_state.usage_records.len() - USAGE_MAX_RECORDS;
            self.app_state.usage_records.drain(0..excess);
        }
        if self.app_state.usage_records.len() != before
            || self.seen_usage_ids.len() > USAGE_MAX_RECORDS
        {
            self.seen_usage_ids.clear();
            self.seen_usage_order.clear();
            for rec in &self.app_state.usage_records {
                if let Some(ref id) = rec.message_id {
                    let key = format!("{}:{}", rec.provider.as_str(), id);
                    if self.seen_usage_ids.insert(key.clone()) {
                        self.seen_usage_order.push_back(key);
                    }
                }
            }
        }
    }

    /// Applies an asynchronous lyrics lookup result onto `app_state` and `timeline` (S3).
    #[allow(dead_code)]
    pub fn apply_lyrics_result(&mut self, track_key: &str, res: LookupResult) {
        let current_matches = self
            .app_state
            .media
            .as_ref()
            .is_some_and(|m| m.track_key == track_key);
        if !current_matches {
            return;
        }
        let now_mono = self.now_mono_s();
        self.app_state.lyrics_lines = res.lines.clone();
        self.timeline.set_lyrics(res.lines, res.metadata);
        self.app_state.active_lyric = self.timeline.evaluate(now_mono);
        self.app_state.lyrics_loading = false;
    }

    /// Returns a cloned [`LyricsConfig`] reflecting current user settings (for background worker).
    #[allow(dead_code)]
    #[must_use]
    pub fn current_lyrics_config(&self) -> LyricsConfig {
        self.lyrics_service.config().clone()
    }

    /// Ingests one validated IPC `HookEnvelope`.
    pub fn handle_envelope(&mut self, env: HookEnvelope) {
        let now_mono = self.now_mono_s();
        let now_ms = current_epoch_ms();
        self.app_state.set_now_epoch_ms(now_ms);

        self.app_state.ingest_envelope(&env, now_mono);
        if let Some(rec) = usage_record_from_envelope(&env, now_ms) {
            self.push_usage_record(rec, now_ms);
        }
        // Keep springs updated immediately for synchronous debug snapshot reads.
        self.app_state.tick(now_mono);
    }

    /// Handles a debug media injection request (`POST /v1/debug/media`).
    pub fn handle_debug_media(&mut self, req: DebugMediaRequest) -> DebugStateSnapshot {
        let now_mono = self.now_mono_s();
        let now_ms = current_epoch_ms();
        self.app_state.set_now_epoch_ms(now_ms);

        let force_lookup = req.force_lookup;
        let art_color_rgb = req.art_color_rgb;
        let maybe_snap = req.into_snapshot(now_mono);

        let Some(snap) = maybe_snap else {
            self.timeline.clear();
            self.app_state.lyrics_lines.clear();
            self.app_state
                .update_media(None, Default::default(), now_mono);
            return self.debug_snapshot();
        };

        let track_changed = self.app_state.media.as_ref().map(|m| m.track_key.as_str())
            != Some(snap.track_key.as_str());

        if track_changed || force_lookup && self.app_state.lyrics_lines.is_empty() {
            self.sync_lyrics_config_from_settings();
            let lookup_req = LookupRequest {
                app_id: snap.app_id.clone(),
                title: snap.title.clone(),
                artist: snap.artist.clone(),
                album: snap.album.clone().unwrap_or_default(),
                duration_s: (snap.duration_s > 0.0).then_some(snap.duration_s),
                video_id: snap.video_id.clone(),
                is_wide_art: notchi_lyrics::is_wide_art(snap.art_width, snap.art_height),
                art_color_rgb,
                force_refresh: false,
            };
            let res = self.lyrics_service.lookup(&lookup_req);
            self.app_state.lyrics_lines = res.lines.clone();
            self.timeline.set_lyrics(res.lines, res.metadata);
        }

        let tl = Timeline {
            position_s: snap.position_s,
            duration_s: snap.duration_s,
            sampled_at_s: now_mono,
            playing: snap.is_playing,
            reported_rate: snap.playback_rate,
            app_id: snap.app_id.clone(),
        };
        self.timeline.update_timeline(tl, now_mono);
        let frame = self.timeline.evaluate(now_mono);
        self.app_state.update_media(Some(snap), frame, now_mono);
        self.app_state.tick(now_mono);
        self.debug_snapshot()
    }

    /// Dispatches a `UiAction` and processes its resulting `HostEffect`s.
    pub fn apply_ui_action(&mut self, action: UiAction) -> Vec<HostEffect> {
        let now_mono = self.now_mono_s();
        let now_ms = current_epoch_ms();
        self.app_state.set_now_epoch_ms(now_ms);

        let is_emotion_toggle = matches!(
            action,
            UiAction::ToggleSetting(SettingToggle::EmotionRemote)
        );
        self.app_state.apply_action(action, now_mono);

        if is_emotion_toggle
            && !enforce_emotion_consent(
                &mut self.app_state.settings,
                self.emotion_consent_confirmed,
            )
        {
            tracing::info!("remote emotion kept disabled until explicit consent is granted");
        }

        // Sync lyrics privacy toggles immediately.
        self.sync_lyrics_config_from_settings();

        let effects = self.app_state.drain_host_effects();
        let mut unhandled = Vec::new();
        for effect in effects {
            match effect {
                HostEffect::MediaCommand(cmd) => self.handle_media_command(cmd, now_mono),
                HostEffect::RetryLyrics if self.defer_lyrics_retry => {
                    self.app_state.lyrics_loading = true;
                    unhandled.push(HostEffect::RetryLyrics);
                }
                HostEffect::RetryLyrics => {
                    if let Some(snap) = self.app_state.media.clone() {
                        let req = LookupRequest {
                            app_id: snap.app_id,
                            title: snap.title,
                            artist: snap.artist,
                            album: snap.album.unwrap_or_default(),
                            duration_s: (snap.duration_s > 0.0).then_some(snap.duration_s),
                            video_id: snap.video_id,
                            is_wide_art: notchi_lyrics::is_wide_art(
                                snap.art_width,
                                snap.art_height,
                            ),
                            art_color_rgb: None,
                            force_refresh: true,
                        };
                        let res = self.lyrics_service.lookup(&req);
                        self.app_state.lyrics_lines = res.lines.clone();
                        self.timeline.set_lyrics(res.lines, res.metadata);
                        self.app_state.active_lyric = self.timeline.evaluate(now_mono);
                        self.app_state.lyrics_loading = false;
                    }
                }
                HostEffect::PersistSettings => {
                    self.config.ui = self.app_state.settings.clone();
                    if let Err(err) = self.config.save_to_dir(&self.data_dir) {
                        tracing::warn!(%err, "failed to persist settings.json");
                    }
                }
                other => unhandled.push(other),
            }
        }
        self.app_state.tick(now_mono);
        unhandled
    }

    fn handle_media_command(&mut self, cmd: MediaCommand, now_mono: f64) {
        match cmd {
            MediaCommand::SeekLine(idx) => {
                let _ = self
                    .lyrics_service
                    .seek_line(&mut self.timeline, &self.media_backend, idx);
                self.app_state.active_lyric = self.timeline.evaluate(now_mono);
            }
            MediaCommand::SeekSeconds(sec) => {
                self.media_backend.send(MediaCommand::SeekSeconds(sec));
            }
            MediaCommand::AdjustTrackOffsetDs(delta_ds) => {
                if let Some(ref media) = self.app_state.media {
                    let next = self
                        .lyrics_service
                        .adjust_track_offset_ds(&media.track_key, delta_ds);
                    self.timeline.set_track_offset_ds(next);
                    self.app_state.settings.track_offset_ds = next;
                    self.app_state.active_lyric = self.timeline.evaluate(now_mono);
                }
            }
            MediaCommand::AdjustGlobalOffsetDs(delta_ds) => {
                let next = self.lyrics_service.adjust_global_offset_ds(delta_ds);
                self.timeline.set_global_offset_ds(next);
                self.app_state.settings.global_offset_ds = next;
                self.app_state.active_lyric = self.timeline.evaluate(now_mono);
            }
            other => {
                self.media_backend.send(other);
            }
        }
    }

    fn sync_lyrics_config_from_settings(&mut self) {
        let mut cfg = self.lyrics_service.config().clone();
        cfg.sponsorblock_enabled = self.app_state.settings.sponsorblock_enabled;
        cfg.netease_enabled = self.app_state.settings.netease_enabled;
        cfg.experimental_yt_captions = self.app_state.settings.timedtext_enabled;
        cfg.uia_browser_url_enabled = self.app_state.settings.uia_browser_url_enabled;
        cfg.global_offset_ds = self.app_state.settings.global_offset_ds;
        self.lyrics_service.set_config(cfg);
    }

    /// Returns a compact health snapshot for `GET /v1/health`.
    #[must_use]
    pub fn health_snapshot(&self) -> HealthSnapshot {
        HealthSnapshot {
            status: "ok".to_owned(),
            started_ms: self.started_ms,
            sessions: self.app_state.sm.sessions.len(),
            opencode_enabled: self.config.opencode_enabled,
            antigravity_enabled: self.config.antigravity_enabled,
        }
    }

    /// Returns a full serialized state snapshot for headless debug routes.
    #[must_use]
    pub fn debug_snapshot(&self) -> DebugStateSnapshot {
        build_debug_snapshot(
            &self.app_state,
            self.media_backend.seek_history(),
            self.now_mono_s(),
            current_local_hour(self.app_state.now_epoch_ms),
        )
    }

    /// Handles one message from the loopback IPC server threads.
    pub fn handle_daemon_message(&mut self, msg: DaemonMessage) {
        match msg {
            DaemonMessage::HookEvent(env) => self.handle_envelope(*env),
            DaemonMessage::GetHealth { reply } => {
                let _ = reply.send(self.health_snapshot());
            }
            DaemonMessage::GetDebugState { reply } => {
                let _ = reply.send(self.debug_snapshot());
            }
            DaemonMessage::InjectDebugMedia { req, reply } => {
                let snap = self.handle_debug_media(*req);
                let _ = reply.send(snap);
            }
            DaemonMessage::DispatchDebugUi { action, reply } => {
                let unhandled = self.apply_ui_action(action);
                for eff in &unhandled {
                    log_ignored_headless_effect(eff);
                }
                let _ = reply.send(Ok(self.debug_snapshot()));
            }
        }
    }

    fn poll_transcripts(&mut self) {
        let Some(ref home) = self.home_dir else {
            return;
        };
        for path in &self.pending_transcript_paths {
            let _ = self.transcript_tailer.poll_with_home(path, home);
        }
    }

    fn maybe_poll_opencode_db(&mut self, now_mono: f64) {
        let interval = if self.app_state.sm.sessions.is_empty() {
            30.0
        } else {
            5.0
        };
        if now_mono - self.last_db_poll_mono_s < interval {
            return;
        }
        self.last_db_poll_mono_s = now_mono;
        let Some(ref db) = self.sqlite_db else {
            return;
        };
        if let Ok(records) = collect_usage_from_db(db, self.last_db_seen_ms) {
            for rec in records {
                if rec.ts_ms > self.last_db_seen_ms {
                    self.last_db_seen_ms = rec.ts_ms;
                }
                self.push_usage_record(rec, current_epoch_ms());
            }
        }
    }

    /// Returns the currently selected session key if any.
    #[allow(dead_code)]
    #[must_use]
    pub fn selected_session(&self) -> Option<&ProviderSessionKey> {
        self.app_state.sm.selected_session.as_ref()
    }
}

/// Runs the complete headless daemon loop with debug inspection routes enabled.
pub fn run_headless(opts: HeadlessOptions) -> Result<(), String> {
    let _ = tracing_subscriber::fmt()
        .with_writer(io::stderr)
        .with_target(false)
        .try_init();

    std::fs::create_dir_all(&opts.data_dir).map_err(|e| {
        format!(
            "failed to create data dir '{}': {e}",
            opts.data_dir.display()
        )
    })?;

    let mut cfg = AppConfig::load_from_dir(&opts.data_dir);
    cfg.antigravity_enabled = opts.antigravity_enabled;
    cfg.opencode_enabled = opts.opencode_enabled;

    let mut runtime = DaemonRuntime::new(
        opts.data_dir.clone(),
        cfg,
        opts.lrclib_base,
        opts.sponsorblock_base,
        opts.allow_http_loopback,
        opts.screen_w_dp,
        opts.dpi_scale,
        opts.emotion_remote_consent,
        None,
    )?;

    let (tx, rx) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let mut server = IpcServer::start(
        IpcServerConfig {
            ipc_file: opts.ipc_file.clone(),
            antigravity_enabled: opts.antigravity_enabled,
            opencode_enabled: opts.opencode_enabled,
            allow_debug_routes: true,
            on_event: None,
        },
        tx,
    )
    .map_err(|e| format!("failed to start IPC server: {e}"))?;

    runtime.started_ms = server.started_ms();

    if let Some(ref ready_path) = opts.ready_file {
        let ready_json = serde_json::json!({
            "v": 1,
            "port": server.port(),
            "pid": std::process::id(),
            "started_ms": server.started_ms(),
            "ipc_file": opts.ipc_file,
        })
        .to_string();
        write_atomic_file(ready_path, ready_json.as_bytes())
            .map_err(|e| format!("failed to write ready file '{}': {e}", ready_path.display()))?;
    }

    tracing::info!(
        port = server.port(),
        ipc_file = %opts.ipc_file.display(),
        "notchi-win headless daemon running"
    );

    let deadline = opts
        .quit_after_ms
        .map(|ms| Instant::now() + Duration::from_millis(ms));

    loop {
        if let Some(dl) = deadline {
            if Instant::now() >= dl {
                break;
            }
        }
        let demand = runtime.tick();
        let mut wait = match demand {
            FrameDemand::Animate { .. } => Duration::from_millis(20),
            FrameDemand::WakeAt { mono_s } => {
                let rem = (mono_s - runtime.now_mono_s()).clamp(0.01, 0.25);
                Duration::from_secs_f64(rem)
            }
            FrameDemand::Idle => Duration::from_millis(50),
        };
        if let Some(dl) = deadline {
            let rem = dl.saturating_duration_since(Instant::now());
            wait = wait.min(rem);
        }

        match rx.recv_timeout(wait) {
            Ok(msg) => {
                runtime.handle_daemon_message(msg);
                while let Ok(next_msg) = rx.try_recv() {
                    runtime.handle_daemon_message(next_msg);
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }

    server.shutdown();
    Ok(())
}

/// Formats local `HH:MM` clock label using Win32 `GetLocalTime` on Windows (UTC fallback elsewhere, S7).
#[must_use]
pub fn format_clock_hhmm(epoch_ms: u64) -> String {
    #[cfg(windows)]
    {
        let _ = epoch_ms;
        // SAFETY: `GetLocalTime` writes into a valid stack `SYSTEMTIME`.
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        format!("{:02}:{:02}", st.wHour, st.wMinute)
    }
    #[cfg(not(windows))]
    {
        let total_mins = (epoch_ms / 60_000) % (24 * 60);
        let h = total_mins / 60;
        let m = total_mins % 60;
        format!("{h:02}:{m:02}")
    }
}

/// Returns fractional local hour-of-day (`0.0..24.0`) using Win32 `GetLocalTime` on Windows (S7).
#[must_use]
pub fn current_local_hour(epoch_ms: u64) -> f32 {
    #[cfg(windows)]
    {
        let _ = epoch_ms;
        // SAFETY: `GetLocalTime` writes into a valid stack `SYSTEMTIME`.
        let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        f32::from(st.wHour) + f32::from(st.wMinute) / 60.0 + f32::from(st.wSecond) / 3600.0
    }
    #[cfg(not(windows))]
    {
        let total_secs = (epoch_ms / 1_000) % 86_400;
        (total_secs as f32) / 3600.0
    }
}

/// Resolves hermetic Antigravity paths using optional `--home` and `--data-dir` overrides.
pub fn resolve_ag_paths_with_overrides(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
) -> Result<AntigravityPaths, String> {
    resolve_antigravity_paths_from(|key| match key {
        "USERPROFILE" | "HOME" => home_override
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| std::env::var(key).ok()),
        "NOTCHI_WIN_DATA_DIR" | "LOCALAPPDATA" => {
            if let Some(dir) = data_dir_override {
                if key == "NOTCHI_WIN_DATA_DIR" {
                    return Some(dir.to_string_lossy().into_owned());
                }
            }
            std::env::var(key).ok()
        }
        "NOTCHI_ANTIGRAVITY_HOOKS_PATH" if home_override.is_some() => None,
        _ => std::env::var(key).ok(),
    })
    .map(|mut paths| {
        if let Some(dir) = data_dir_override {
            paths.metadata_path = dir.join("installed_hooks.json");
            paths.staging_bin_dir = dir.join("bin");
        }
        paths
    })
    .map_err(|e| e.to_string())
}

/// Resolves hermetic OpenCode paths using optional overrides.
pub fn resolve_oc_paths_with_overrides(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
    config_dir_override: Option<&Path>,
) -> Result<OpenCodePaths, String> {
    resolve_opencode_paths_from(|key| match key {
        "OPENCODE_CONFIG_DIR" => config_dir_override
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| {
                if home_override.is_some() {
                    None
                } else {
                    std::env::var(key).ok()
                }
            }),
        "XDG_CONFIG_HOME" if config_dir_override.is_some() || home_override.is_some() => None,
        "USERPROFILE" | "HOME" => home_override
            .map(|p| p.to_string_lossy().into_owned())
            .or_else(|| std::env::var(key).ok()),
        _ => std::env::var(key).ok(),
    })
    .map(|mut paths| {
        if let Some(dir) = data_dir_override {
            paths.metadata_path = dir.join("installed_plugins.json");
        }
        paths
    })
    .map_err(|e| e.to_string())
}

/// Locates the sibling `notchi-hook` / `notchi-hook.exe` executable next to `current_exe()`.
///
/// Never falls back to a bare relative executable name (blocks CWD binary planting, S4).
#[must_use]
pub fn default_hook_exe_path() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "notchi-hook.exe"
    } else {
        "notchi-hook"
    };
    let cur = std::env::current_exe().ok()?;
    let parent = cur.parent()?;
    let sibling = parent.join(exe_name);
    sibling.is_file().then_some(sibling)
}

#[cfg(has_embedded_hook)]
const EMBEDDED_HOOK_BYTES: &[u8] = include_bytes!(env!("NOTCHI_EMBEDDED_HOOK_FILE"));

#[cfg(has_embedded_hook)]
fn file_matches_bytes_streaming(path: &Path, expected: &[u8]) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() != expected.len() as u64 {
        return false;
    }
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let mut buf = [0u8; 8192];
    let mut offset = 0usize;
    loop {
        match file.read(&mut buf) {
            Ok(0) => return offset == expected.len(),
            Ok(n) => {
                let end = offset.saturating_add(n);
                if end > expected.len() || buf[..n] != expected[offset..end] {
                    return false;
                }
                offset = end;
            }
            Err(_) => return false,
        }
    }
}

/// Locates sibling `notchi-hook(.exe)`, or in portable builds with an embedded hook
/// extracts it atomically into `<data_dir>/bin/notchi-hook(.exe)` using length + streaming compare.
#[must_use]
pub fn resolve_or_extract_hook_exe(data_dir: &Path) -> Option<PathBuf> {
    if let Some(sibling) = default_hook_exe_path() {
        return Some(sibling);
    }
    #[cfg(has_embedded_hook)]
    {
        let exe_name = if cfg!(windows) {
            "notchi-hook.exe"
        } else {
            "notchi-hook"
        };
        let target = data_dir.join("bin").join(exe_name);
        if !file_matches_bytes_streaming(&target, EMBEDDED_HOOK_BYTES) {
            if let Err(err) = write_atomic_file(&target, EMBEDDED_HOOK_BYTES) {
                tracing::warn!(%err, path = %target.display(), "failed extracting embedded notchi-hook");
                return None;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755));
            }
        }
        return Some(target);
    }
    #[cfg(not(has_embedded_hook))]
    {
        let _ = data_dir;
        None
    }
}

/// JSON summary emitted by `install-hooks`.
#[derive(Debug, Serialize)]
pub struct InstallHooksReport {
    pub antigravity: Option<serde_json::Value>,
    pub opencode: Option<serde_json::Value>,
}

/// Installs Antigravity hooks and/or OpenCode plugin hermetically with an optional baked-in
/// `custom_ipc_path` for portable installs.
#[allow(clippy::too_many_arguments)]
pub fn run_install_hooks_with_ipc(
    hook_exe: &Path,
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
    opencode_config_override: Option<&Path>,
    opencode_mode: OpenCodeModeOverride,
    platform: HookPlatform,
    skip_antigravity: bool,
    skip_opencode: bool,
    force: bool,
    custom_ipc_path: Option<&Path>,
) -> Result<InstallHooksReport, String> {
    let antigravity = if skip_antigravity {
        None
    } else {
        let paths = resolve_ag_paths_with_overrides(home_override, data_dir_override)?;
        let outcome = install_antigravity_hooks(
            &paths.global_hooks_path,
            hook_exe,
            &paths.metadata_path,
            &paths.staging_bin_dir,
            platform,
            false,
        )
        .map_err(|e| e.to_string())?;
        Some(serde_json::json!({
            "outcome": format!("{outcome:?}"),
            "hooks_path": paths.global_hooks_path,
            "metadata_path": paths.metadata_path,
            "stale_cli_shadow": notchi_agents::has_stale_cli_shadow(&paths.cli_hooks_path),
        }))
    };

    let opencode = if skip_opencode {
        None
    } else {
        let paths = resolve_oc_paths_with_overrides(
            home_override,
            data_dir_override,
            opencode_config_override,
        )?;
        let requested = match opencode_mode {
            OpenCodeModeOverride::Auto => OpenCodeApiVersion::Unknown,
            OpenCodeModeOverride::V1 => OpenCodeApiVersion::V1,
            OpenCodeModeOverride::V2 => OpenCodeApiVersion::V2,
        };
        let (db_path, _) = resolve_opencode_storage_paths();
        let db = db_path.map(SystemSqliteDb::open);
        let version = detect_opencode_api_version(
            requested,
            matches!(opencode_mode, OpenCodeModeOverride::Auto),
            db.as_ref()
                .map(|d| d as &dyn notchi_agents::OpenCodeDbSource),
        );
        let outcome = install_opencode_plugin_with_ipc(&paths, version, force, custom_ipc_path)
            .map_err(|e| e.to_string())?;
        Some(serde_json::json!({
            "outcome": format!("{outcome:?}"),
            "plugin_path": paths.plugin_path,
            "metadata_path": paths.metadata_path,
            "api_version": version.to_string(),
            "legacy_appdata_warning": legacy_appdata_warning(&paths),
            "custom_ipc_path": custom_ipc_path,
        }))
    };

    Ok(InstallHooksReport {
        antigravity,
        opencode,
    })
}

/// Uninstalls ONLY `notchi-win` Antigravity hooks (S6).
pub fn run_uninstall_antigravity_hooks(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
) -> Result<String, String> {
    let ag_paths = resolve_ag_paths_with_overrides(home_override, data_dir_override)?;
    let ag_out =
        uninstall_antigravity_hooks(&ag_paths.global_hooks_path, Some(&ag_paths.metadata_path))
            .map_err(|e| e.to_string())?;
    if ag_paths.cli_hooks_path.is_file() {
        let _ = uninstall_antigravity_hooks(&ag_paths.cli_hooks_path, None);
    }
    Ok(format!("{ag_out:?}"))
}

/// Uninstalls ONLY the `notchi-win` OpenCode plugin (S6).
pub fn run_uninstall_opencode_plugin(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
    opencode_config_override: Option<&Path>,
    force: bool,
) -> Result<String, String> {
    let oc_paths = resolve_oc_paths_with_overrides(
        home_override,
        data_dir_override,
        opencode_config_override,
    )?;
    let oc_out = uninstall_opencode_plugin(&oc_paths, force).map_err(|e| e.to_string())?;
    Ok(format!("{oc_out:?}"))
}

/// Uninstalls both `notchi-win` Antigravity hooks and OpenCode plugin cleanly without short-circuiting.
pub fn run_uninstall_hooks(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
    opencode_config_override: Option<&Path>,
    force: bool,
) -> Result<serde_json::Value, String> {
    let ag_res = run_uninstall_antigravity_hooks(home_override, data_dir_override);
    let oc_res = run_uninstall_opencode_plugin(
        home_override,
        data_dir_override,
        opencode_config_override,
        force,
    );
    match (ag_res, oc_res) {
        (Ok(ag), Ok(oc)) => Ok(serde_json::json!({
            "antigravity": ag,
            "opencode": oc,
        })),
        (Err(e1), Err(e2)) => Err(format!("AG: {e1}; OC: {e2}")),
        (Err(e1), Ok(_)) => Err(format!("AG: {e1}")),
        (Ok(_), Err(e2)) => Err(format!("OC: {e2}")),
    }
}

fn is_managed_opencode_plugin_file(path: &Path, custom_ipc: Option<&Path>) -> bool {
    const MAX_PLUGIN_READ_BYTES: u64 = 256 * 1024;
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if meta.len() > MAX_PLUGIN_READ_BYTES {
        return false;
    }
    let Ok(raw) = std::fs::read_to_string(path) else {
        return false;
    };
    for ver in [OpenCodeApiVersion::V1, OpenCodeApiVersion::V2] {
        let base = notchi_agents::plugin_template_for_version(ver);
        if raw == base {
            return true;
        }
        if let Some(ipc) = custom_ipc {
            if raw == notchi_agents::render_plugin_template(ver, Some(ipc)) {
                return true;
            }
        }
    }
    // Also recognize valid portable CUSTOM_IPC_DISCOVERY line normalized back to null.
    const PREFIX: &str = "const CUSTOM_IPC_DISCOVERY = ";
    let mut found = false;
    let mut normalized = String::with_capacity(raw.len());
    for chunk in raw.split_inclusive('\n') {
        let (line, eol) = if let Some(s) = chunk.strip_suffix("\r\n") {
            (s, "\r\n")
        } else if let Some(s) = chunk.strip_suffix('\n') {
            (s, "\n")
        } else {
            (chunk, "")
        };
        if !found {
            if let Some(rest) = line.strip_prefix(PREFIX) {
                if let Some(val) = rest.strip_suffix(';') {
                    if serde_json::from_str::<String>(val).is_ok() {
                        normalized.push_str(PREFIX);
                        normalized.push_str("null;");
                        normalized.push_str(eol);
                        found = true;
                        continue;
                    }
                }
            }
        }
        normalized.push_str(chunk);
    }
    found
        && (normalized == notchi_agents::plugin_template_for_version(OpenCodeApiVersion::V1)
            || normalized == notchi_agents::plugin_template_for_version(OpenCodeApiVersion::V2))
}

/// Probes current Antigravity & OpenCode hook health for populating Settings LEDs (S6).
#[allow(dead_code)]
#[must_use]
pub fn query_integration_status(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
    opencode_config_override: Option<&Path>,
    custom_ipc_path: Option<&Path>,
    last_test_hook_result: Option<String>,
) -> IntegrationStatus {
    let (ag_health, stale_cli) =
        match resolve_ag_paths_with_overrides(home_override, data_dir_override) {
            Ok(ag_paths) => {
                let h = check_antigravity_health(
                    &ag_paths.global_hooks_path,
                    &ag_paths.cli_hooks_path,
                    &ag_paths.metadata_path,
                );
                match h {
                    AntigravityHealth::Healthy { enabled, .. } => {
                        if enabled {
                            (HookHealth::Healthy, false)
                        } else {
                            (HookHealth::Disabled, false)
                        }
                    }
                    AntigravityHealth::Missing { .. } => (HookHealth::Missing, false),
                    AntigravityHealth::StaleBinaryHash { .. } => (HookHealth::Outdated, false),
                    AntigravityHealth::CorruptJson { .. } => (HookHealth::Corrupt, false),
                    AntigravityHealth::CliShadowWarning { .. } => {
                        (HookHealth::CliShadowWarning, true)
                    }
                }
            }
            Err(_) => (HookHealth::Missing, false),
        };

    let (oc_health, oc_ver) = match resolve_oc_paths_with_overrides(
        home_override,
        data_dir_override,
        opencode_config_override,
    ) {
        Ok(oc_paths) => {
            let meta = notchi_agents::load_plugin_metadata(&oc_paths.metadata_path)
                .ok()
                .flatten();
            let detected = meta
                .as_ref()
                .map(|m| m.api_version)
                .unwrap_or(OpenCodeApiVersion::Unknown);
            let health = if !oc_paths.plugin_path.is_file() {
                HookHealth::Missing
            } else if is_managed_opencode_plugin_file(&oc_paths.plugin_path, custom_ipc_path) {
                if meta.is_some() {
                    HookHealth::Healthy
                } else {
                    HookHealth::Outdated
                }
            } else {
                HookHealth::Corrupt
            };
            (health, detected)
        }
        Err(_) => (HookHealth::Missing, OpenCodeApiVersion::Unknown),
    };

    IntegrationStatus {
        antigravity_health: ag_health,
        opencode_health: oc_health,
        opencode_detected_version: oc_ver,
        stale_antigravity_cli_warning: stale_cli,
        last_test_hook_result,
        ..IntegrationStatus::default()
    }
}

/// Runs diagnostic health checks without mutating configuration.
pub fn run_doctor(
    home_override: Option<&Path>,
    data_dir_override: Option<&Path>,
    opencode_config_override: Option<&Path>,
    ipc_file_override: Option<&Path>,
) -> Result<serde_json::Value, String> {
    let ag_paths = resolve_ag_paths_with_overrides(home_override, data_dir_override)?;
    let ag_health: AntigravityHealth = check_antigravity_health(
        &ag_paths.global_hooks_path,
        &ag_paths.cli_hooks_path,
        &ag_paths.metadata_path,
    );
    let oc_paths = resolve_oc_paths_with_overrides(
        home_override,
        data_dir_override,
        opencode_config_override,
    )?;
    let (db_path, legacy_storage) = resolve_opencode_storage_paths();
    let sqlite_available = db_path
        .as_ref()
        .is_some_and(|p| SystemSqliteDb::open(p.clone()).is_available());
    let ipc_path = ipc_file_override
        .map(Path::to_path_buf)
        .or_else(resolve_ipc_discovery_path);
    let ipc_ok = ipc_path
        .as_ref()
        .is_some_and(|p| read_ipc_discovery(p).is_ok());

    Ok(serde_json::json!({
        "protocol_version": notchi_protocol::PROTOCOL_VERSION,
        "antigravity": ag_health,
        "opencode": {
            "plugin_path": oc_paths.plugin_path,
            "plugin_exists": oc_paths.plugin_path.is_file(),
            "legacy_appdata_warning": legacy_appdata_warning(&oc_paths),
            "db_path": db_path,
            "legacy_storage_dir": legacy_storage,
            "sqlite_available": sqlite_available,
        },
        "ipc": {
            "path": ipc_path,
            "reachable_discovery": ipc_ok,
        }
    }))
}

fn spawn_bounded_pipe_reader<R: Read + Send + 'static>(
    mut pipe: R,
    name: &'static str,
    cap: usize,
) -> std::thread::JoinHandle<Vec<u8>> {
    std::thread::Builder::new()
        .name(name.to_owned())
        .spawn(move || {
            let mut out = Vec::with_capacity(256);
            let mut tmp = [0u8; 1024];
            loop {
                match pipe.read(&mut tmp) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let rem = cap.saturating_sub(out.len());
                        if rem > 0 {
                            out.extend_from_slice(&tmp[..n.min(rem)]);
                        }
                    }
                }
            }
            out
        })
        .unwrap_or_else(|_| std::thread::spawn(Vec::new))
}

/// Runs a bounded dry-run self-test against the real `notchi-hook` binary with `CREATE_NO_WINDOW`
/// and concurrent stdout/stderr drain threads (S4).
pub fn run_test_hook(
    hook_exe: &Path,
    ipc_file: Option<&Path>,
    is_stop: bool,
) -> Result<serde_json::Value, String> {
    if !hook_exe.is_absolute() || !hook_exe.is_file() {
        return Err(format!(
            "refusing non-absolute or missing hook executable '{}'",
            hook_exe.display()
        ));
    }
    let payload = if is_stop {
        r#"{"hookEventName":"Stop","conversationId":"notchi-test-hook","fullyIdle":true}"#
    } else {
        r#"{"hookEventName":"SessionStart","conversationId":"notchi-test-hook"}"#
    };
    let expected = if is_stop {
        r#"{"decision":"stop"}"#
    } else {
        "{}"
    };

    let start = Instant::now();
    let mut cmd = Command::new(hook_exe);
    cmd.arg("antigravity")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    if let Some(ipc) = ipc_file {
        cmd.arg("--ipc-file").arg(ipc);
    }
    let mut child = cmd
        .spawn()
        .map_err(|e| format!("failed to spawn '{}': {e}", hook_exe.display()))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(payload.as_bytes());
    }

    const MAX_TEST_PIPE_BYTES: usize = 64 * 1024;
    let stdout_reader = child
        .stdout
        .take()
        .map(|p| spawn_bounded_pipe_reader(p, "notchi-test-out", MAX_TEST_PIPE_BYTES));
    let stderr_reader = child
        .stderr
        .take()
        .map(|p| spawn_bounded_pipe_reader(p, "notchi-test-err", MAX_TEST_PIPE_BYTES));

    let timeout = Duration::from_secs(5);
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if start.elapsed() < timeout => {
                std::thread::sleep(Duration::from_millis(15));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "hook self-test timed out after {} ms",
                    timeout.as_millis()
                ));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("failed waiting on '{}': {e}", hook_exe.display()));
            }
        }
    };
    let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
    let join_bounded = |h: Option<std::thread::JoinHandle<Vec<u8>>>| -> Vec<u8> {
        let Some(handle) = h else {
            return Vec::new();
        };
        let deadline = Instant::now() + Duration::from_millis(250);
        while !handle.is_finished() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        if handle.is_finished() {
            handle.join().unwrap_or_default()
        } else {
            Vec::new()
        }
    };
    let stdout_bytes = join_bounded(stdout_reader);
    let _stderr_bytes = join_bounded(stderr_reader);
    let stdout = String::from_utf8_lossy(&stdout_bytes).trim().to_owned();
    let ok = status.success() && stdout == expected;
    Ok(serde_json::json!({
        "ok": ok,
        "exit_code": status.code(),
        "stdout": stdout,
        "expected": expected,
        "elapsed_ms": elapsed_ms,
    }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use notchi_protocol::{AgentProvider, Confidence, EventKind, UsageHint};

    #[test]
    fn loopback_http_validator_accepts_only_loopback() {
        assert!(is_loopback_http("http://127.0.0.1:8080/api"));
        assert!(is_loopback_http("http://127.0.0.1"));
        assert!(is_loopback_http("http://[::1]:9000"));
        assert!(!is_loopback_http("http://localhost:8080"));
        assert!(!is_loopback_http("http://169.254.169.254/latest"));
        assert!(!is_loopback_http("http://example.com"));
        assert!(!is_loopback_http("https://127.0.0.1:8080"));
    }

    #[test]
    fn routing_transport_rewrites_sponsorblock_loopback_and_rejects_external_http() {
        assert!(RoutingTransport::new(Some("http://evil.example".to_owned()), true).is_err());
        assert!(RoutingTransport::new(Some("http://127.0.0.1:9999".to_owned()), false).is_err());

        let rt = RoutingTransport::new(Some("http://127.0.0.1:9999/".to_owned()), true).unwrap();
        assert_eq!(
            rt.rewrite_url(
                "https://sponsor.ajay.app/api/skipSegments/abcd?category=music_offtopic"
            ),
            "http://127.0.0.1:9999/api/skipSegments/abcd?category=music_offtopic"
        );

        let rt2 = RoutingTransport::new(
            Some("http://127.0.0.1:9999/api/skipSegments".to_owned()),
            true,
        )
        .unwrap();
        assert_eq!(
            rt2.rewrite_url(
                "https://sponsor.ajay.app/api/skipSegments/abcd?category=music_offtopic"
            ),
            "http://127.0.0.1:9999/api/skipSegments/abcd?category=music_offtopic"
        );
    }

    #[test]
    fn runtime_enforces_consent_and_honest_usage_attribution() {
        let dir = std::env::temp_dir().join(format!(
            "notchi-win-rt-test-{}-{}",
            std::process::id(),
            current_epoch_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut rt = DaemonRuntime::new(
            dir.clone(),
            AppConfig::default(),
            None,
            None,
            false,
            1920.0,
            1.0,
            false,
            None,
        )
        .unwrap();

        // Attempting to toggle EmotionRemote ON without confirmed consent stays disabled.
        let _ = rt.apply_ui_action(UiAction::ToggleSetting(SettingToggle::EmotionRemote));
        assert!(!rt.app_state.settings.emotion_config.remote_enabled);
        assert!(!rt.app_state.settings.emotion_config.consent_granted);

        let now_ms = current_epoch_ms();
        rt.handle_envelope(HookEnvelope {
            v: 1,
            provider: AgentProvider::Antigravity,
            session_id: "ag-1".to_owned(),
            event: EventKind::PreToolUse,
            ts_ms: now_ms,
            cwd: None,
            model: Some("gemini-neon".to_owned()),
            prompt_snippet: None,
            tool_name: Some("view_file".to_owned()),
            tool_category: Some(notchi_protocol::ToolCategory::Read),
            tool_call_id: Some("tc-1".to_owned()),
            tool_input_summary: None,
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: Confidence::Exact,
            usage_hint: None,
        });
        rt.handle_envelope(HookEnvelope {
            v: 1,
            provider: AgentProvider::OpenCode,
            session_id: "oc-1".to_owned(),
            event: EventKind::PostToolUse,
            ts_ms: now_ms,
            cwd: None,
            model: Some("claude-sonnet".to_owned()),
            prompt_snippet: None,
            tool_name: Some("bash".to_owned()),
            tool_category: Some(notchi_protocol::ToolCategory::Exec),
            tool_call_id: Some("tc-2".to_owned()),
            tool_input_summary: None,
            error: None,
            subagent: None,
            hook_pid: None,
            daemon_started_ms: None,
            confidence: Confidence::Exact,
            usage_hint: Some(UsageHint {
                input_tokens: 1000,
                output_tokens: 500,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                cost_usd: Some(0.42),
            }),
        });

        let snap = rt.debug_snapshot();
        assert_eq!(snap.active_sessions.len(), 2);
        assert!(snap.usage_rollup.antigravity.activity_only);
        assert_eq!(
            snap.usage_rollup.antigravity.display_note.as_deref(),
            Some(notchi_protocol::ACTIVITY_ONLY_LABEL)
        );
        assert!(!snap.usage_rollup.open_code.activity_only);
        assert_eq!(snap.usage_rollup.open_code.total_tokens(), 1500);
        assert!((snap.usage_rollup.open_code.total_cost_usd.unwrap_or(0.0) - 0.42).abs() < 1e-6);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn usage_records_prune_by_age_and_cap_with_bounded_dedup() {
        let dir = std::env::temp_dir().join(format!(
            "notchi-win-rt-prune-{}-{}",
            std::process::id(),
            current_epoch_ms()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mut rt = DaemonRuntime::new(
            dir.clone(),
            AppConfig::default(),
            None,
            None,
            false,
            1920.0,
            1.0,
            false,
            None,
        )
        .unwrap();

        let now_ms = current_epoch_ms();
        let old_ms = now_ms.saturating_sub(USAGE_MAX_AGE_MS + 60_000);
        rt.push_usage_record(
            UsageRecord {
                provider: AgentProvider::OpenCode,
                session_id: "s-old".to_owned(),
                message_id: Some("old-1".to_owned()),
                model: Some("test".to_owned()),
                ts_ms: old_ms,
                input_tokens: 10,
                output_tokens: 5,
                cache_read_tokens: 0,
                cache_write_tokens: 0,
                reported_cost_usd: None,
                tool_calls: 0,
                tokens_available: true,
            },
            now_ms,
        );
        assert!(rt.app_state.usage_records.is_empty());

        for i in 0..(USAGE_MAX_RECORDS + 25) {
            rt.push_usage_record(
                UsageRecord {
                    provider: AgentProvider::OpenCode,
                    session_id: "s-cap".to_owned(),
                    message_id: Some(format!("m-{i}")),
                    model: Some("test".to_owned()),
                    ts_ms: now_ms,
                    input_tokens: 1,
                    output_tokens: 0,
                    cache_read_tokens: 0,
                    cache_write_tokens: 0,
                    reported_cost_usd: None,
                    tool_calls: 0,
                    tokens_available: true,
                },
                now_ms,
            );
        }
        assert_eq!(rt.app_state.usage_records.len(), USAGE_MAX_RECORDS);
        assert!(rt.seen_usage_ids.len() <= USAGE_MAX_RECORDS);
        assert_eq!(rt.seen_usage_order.len(), rt.seen_usage_ids.len());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_hook_rejects_bare_relative_executable() {
        let res = run_test_hook(Path::new("notchi-hook.exe"), None, false);
        assert!(res.is_err());
    }
}
