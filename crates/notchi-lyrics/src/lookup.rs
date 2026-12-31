//! Multi-source lyrics lookup pipeline orchestrator:
//! `Cache -> Debounce -> SponsorBlock (if video_id) -> LRCLIB (get w/ album -> get -> search -> hypotheses)
//! -> NetEase (opt-in default OFF) -> TimedText (opt-in default OFF + video_id) -> Plain fallback`.
//!
//! Adapted from `toolbykien/NotchNeik` (`app/src/services/lyrics.rs`, MIT, commit `3a256b68`).

use std::collections::HashMap;
use std::time::Duration;

use notchi_protocol::lyrics::{LyricLine, LyricSource, LyricsMetadata, MediaCommand};

use crate::cache::{
    compute_cache_key, CacheConfig, CacheEntry, LyricsCacheStore, CACHE_LOOKUP_REVISION,
    CACHE_SCHEMA_VERSION,
};
use crate::http::{CircuitBreaker, HttpRequestOptions, HttpTransport, RateLimiter, RedirectPolicy};
use crate::lrc::{
    insert_instrumental_breaks, parse_lrc, parse_lyricsfile_yaml, parse_plain_lyrics, parse_yrc,
    scale_timing, ParsedLyrics, INSTRUMENTAL_GAP_S,
};
use crate::lrclib::{
    encode_query_value, pick_best_record, pick_best_record_mv_relaxed, LrclibClient, LrclibFetch,
    LrclibRecord,
};
use crate::netease::fetch_netease_lyrics;
use crate::normalize::{
    fold_ascii, normalize_query, speed_scale_ratio, token_overlap, SpeedVariant, MIN_LINES,
};
use crate::nowplaying::{make_track_key, worth_lookup};
use crate::ports::{LyricsClock, MediaBackend, VideoIdResolver};
use crate::sponsorblock::{
    fetch_offtopic_segments, is_valid_video_id, shift_timestamp, should_apply_offtopic_to_lyrics,
    total_offtopic_s, SPONSORBLOCK_TIMEOUT,
};
use crate::timedtext::{fetch_timedtext_json3_with_kind, TimedTextFetch, TIMEDTEXT_GATE_BACKOFF_S};
use crate::timeline::PlaybackTimeline;
use notchi_protocol::is_browser_or_pwa_app_id;

/// Runtime configuration for the synchronized lyrics engine (ADR-005).
#[derive(Clone, Debug, PartialEq)]
pub struct LyricsConfig {
    /// Enable online lyrics lookups (default `true`).
    pub online_enabled: bool,
    /// Enable k-anonymous 4-hex SHA-256 SponsorBlock lookup when `video_id` is known (default `true`).
    pub sponsorblock_enabled: bool,
    /// Enable NetEase Cloud Music fallback (privacy opt-in, default **`false`**).
    pub netease_enabled: bool,
    /// Enable single-shot YouTube TimedText JSON3 captions (experimental opt-in, default **`false`**).
    pub experimental_yt_captions: bool,
    /// Enable beta LRCLIB `/api/v2/search` + `/api/get/{id}` with v1 fallback (default `false`).
    pub lrclib_v2_search: bool,
    /// Opt-in UIA browser address bar read (default **`false`**; EDR/background-tab caveat).
    pub uia_browser_url_enabled: bool,
    /// Global user sync offset in deciseconds (`[-50, +50]`, `+1` = `+0.1 s` delays lyrics).
    pub global_offset_ds: i32,
    /// Optional registered `Lrclib-App-Id` header.
    pub lrclib_app_id: Option<String>,
    /// Cache TTL/LRU/debounce settings.
    pub cache: CacheConfig,
    /// Optional custom LRCLIB base URL (for loopback integration tests).
    pub lrclib_base_url_override: Option<String>,
}

impl Default for LyricsConfig {
    fn default() -> Self {
        Self {
            online_enabled: true,
            sponsorblock_enabled: true,
            netease_enabled: false,
            experimental_yt_captions: false,
            lrclib_v2_search: false,
            uia_browser_url_enabled: false,
            global_offset_ds: 0,
            lrclib_app_id: None,
            cache: CacheConfig::default(),
            lrclib_base_url_override: None,
        }
    }
}

/// Request describing the currently playing SMTC track.
#[derive(Clone, Debug, PartialEq)]
pub struct LookupRequest {
    /// Source AppUserModelID or executable identifier.
    pub app_id: String,
    /// Raw track title.
    pub title: String,
    /// Raw artist string.
    pub artist: String,
    /// Optional album name.
    pub album: String,
    /// Track duration in seconds (if known).
    pub duration_s: Option<f64>,
    /// Explicit YouTube 11-char `video_id`, if already known.
    pub video_id: Option<String>,
    /// Whether art aspect ratio indicates video (`>= 1.25`).
    pub is_wide_art: bool,
    /// Optional dominant RGB accent color.
    pub art_color_rgb: Option<[u8; 3]>,
    /// When `true` (manual user Retry), bypass negative cache, debounce, and breaker waits.
    pub force_refresh: bool,
}

/// Complete resolved lyrics payload ready to load into [`PlaybackTimeline`].
#[derive(Clone, Debug, PartialEq)]
pub struct LookupResult {
    /// Parsed lyric lines (empty when instrumental or missing).
    pub lines: Vec<LyricLine>,
    /// Unsynced plain-text fallback, when available.
    pub plain_text: Option<String>,
    /// `true` when track is marked instrumental.
    pub instrumental: bool,
    /// Metadata including `LyricSource`, SponsorBlock shift status, and offsets.
    pub metadata: LyricsMetadata,
    /// `true` when served directly from cache.
    pub from_cache: bool,
    /// Canonical `track_key` excluding `album`.
    pub track_key: String,
    /// Cached SponsorBlock `music_offtopic` segments (unbaked).
    pub offtopic_segments: Vec<(f64, f64)>,
}

impl LookupResult {
    fn empty(
        track_key: String,
        req: &LookupRequest,
        track_offset_ds: i32,
        global_offset_ds: i32,
    ) -> Self {
        Self {
            lines: Vec::new(),
            plain_text: None,
            instrumental: false,
            metadata: LyricsMetadata {
                source: LyricSource::None,
                mv_shifted: false,
                offtopic_total_s: 0.0,
                is_wide_art: req.is_wide_art,
                art_color_rgb: req.art_color_rgb,
                track_offset_ds,
                global_offset_ds,
            },
            from_cache: false,
            track_key,
            offtopic_segments: Vec::new(),
        }
    }
}

/// Stateful, OS-agnostic lyrics orchestration service.
pub struct LyricsService<C: LyricsCacheStore, T: HttpTransport, K: LyricsClock, V: VideoIdResolver>
{
    config: LyricsConfig,
    cache: C,
    transport: T,
    clock: K,
    video_id_resolver: V,
    lrclib_limiter: RateLimiter,
    lrclib_breaker: CircuitBreaker,
    netease_breaker: CircuitBreaker,
    sb_breaker: CircuitBreaker,
    timedtext_breaker: CircuitBreaker,
    first_seen_mono: HashMap<String, f64>,
}

impl<C: LyricsCacheStore, T: HttpTransport, K: LyricsClock, V: VideoIdResolver>
    LyricsService<C, T, K, V>
{
    /// Constructs a new orchestration service with injected ports.
    pub fn new(
        config: LyricsConfig,
        cache: C,
        transport: T,
        clock: K,
        video_id_resolver: V,
    ) -> Self {
        Self {
            config,
            cache,
            transport,
            clock,
            video_id_resolver,
            lrclib_limiter: RateLimiter::for_lrclib(),
            lrclib_breaker: CircuitBreaker::new(0x1111_2222_3333_4444),
            netease_breaker: CircuitBreaker::new(0x5555_6666_7777_8888),
            sb_breaker: CircuitBreaker::new(0x9999_AAAA_BBBB_CCCC),
            timedtext_breaker: CircuitBreaker::new(0xDDDD_EEEE_FFFF_0001),
            first_seen_mono: HashMap::new(),
        }
    }

    /// Returns a reference to the current runtime config.
    #[must_use]
    pub fn config(&self) -> &LyricsConfig {
        &self.config
    }

    /// Updates runtime configuration (clamping `global_offset_ds` into `[-50, +50]`).
    pub fn set_config(&mut self, mut config: LyricsConfig) {
        config.global_offset_ds =
            crate::cache::UserOffsets::clamp_global_ds(config.global_offset_ds);
        self.cache.set_global_offset_ds(config.global_offset_ds);
        self.config = config;
    }

    /// Adjusts the persisted per-track offset by `delta_ds` (`±1` = `±0.1s`, `±5` = `±0.5s`).
    pub fn adjust_track_offset_ds(&self, track_key: &str, delta_ds: i32) -> i32 {
        let next = crate::cache::UserOffsets::clamp_track_ds(
            self.cache
                .get_track_offset_ds(track_key)
                .saturating_add(delta_ds),
        );
        self.cache.set_track_offset_ds(track_key, next);
        next
    }

    /// Adjusts the persisted global offset by `delta_ds` (`[-50, +50]`).
    pub fn adjust_global_offset_ds(&mut self, delta_ds: i32) -> i32 {
        let next = crate::cache::UserOffsets::clamp_global_ds(
            self.config.global_offset_ds.saturating_add(delta_ds),
        );
        self.config.global_offset_ds = next;
        self.cache.set_global_offset_ds(next);
        next
    }

    /// Executes offset-compensated `SeekLine(idx)` against `timeline` and forwards
    /// `MediaCommand::SeekSeconds(target)` to `backend`.
    pub fn seek_line(
        &self,
        timeline: &mut PlaybackTimeline,
        backend: &dyn MediaBackend,
        line_idx: usize,
    ) -> Option<f64> {
        let target = timeline.initiate_seek_line(line_idx, self.clock.mono_s())?;
        backend.send(MediaCommand::SeekSeconds(target));
        Some(target)
    }

    /// Resolves lyrics following the full ADR-005 cascade:
    /// `Cache -> Debounce -> SponsorBlock -> LRCLIB -> NetEase (opt-in) -> TimedText (opt-in) -> Plain`.
    pub fn lookup(&mut self, req: &LookupRequest) -> LookupResult {
        let track_key = make_track_key(&req.title, &req.artist);
        let track_offset_ds = self.cache.get_track_offset_ds(&track_key);
        let global_offset_ds = self.config.global_offset_ds;

        if !worth_lookup(&req.title, &req.artist, req.duration_s) {
            return LookupResult::empty(track_key, req, track_offset_ds, global_offset_ds);
        }

        let is_web_media = is_browser_or_pwa_app_id(&req.app_id)
            || req.is_wide_art
            || looks_like_youtube_media(&req.title, &req.artist);
        let norm = normalize_query(
            &req.title,
            &req.artist,
            &req.album,
            req.duration_s,
            is_web_media,
        );
        let explicit_vid = req
            .video_id
            .as_deref()
            .filter(|v| is_valid_video_id(v))
            .map(str::to_owned);
        let mut resolved_vid = explicit_vid.or_else(|| {
            if self.config.uia_browser_url_enabled {
                self.video_id_resolver
                    .resolve(&req.app_id, &req.title)
                    .video_id()
                    .map(str::to_owned)
            } else {
                None
            }
        });
        let cache_vid_ref = resolved_vid.as_deref().unwrap_or("");
        let kind_str = if req.is_wide_art { "video" } else { "audio" };
        let cache_key = compute_cache_key(
            kind_str,
            cache_vid_ref,
            norm.speed_variant,
            &norm.artist,
            &norm.title,
            norm.duration_s,
        );
        let now_unix = self.clock.unix_s();
        let now_mono = self.clock.mono_s();

        // Tier 0: Disk cache (skip negative entries on explicit user Retry).
        if let Some(entry) = self.cache.read(&cache_key) {
            if entry.is_fresh(now_unix, &self.config.cache)
                && !(req.force_refresh && entry.not_found)
            {
                self.cache.touch(&cache_key);
                tracing::debug!(
                    source = ?entry.source,
                    not_found = entry.not_found,
                    "lyrics cache hit"
                );
                if entry.not_found {
                    return LookupResult::empty(track_key, req, track_offset_ds, global_offset_ds);
                }
                return build_result_from_entry(
                    &entry,
                    true,
                    track_key,
                    req,
                    norm.speed_variant,
                    track_offset_ds,
                    global_offset_ds,
                );
            }
        }

        if !self.config.online_enabled {
            return LookupResult::empty(track_key, req, track_offset_ds, global_offset_ds);
        }

        if req.force_refresh {
            self.lrclib_breaker.reset();
            self.netease_breaker.reset();
            self.sb_breaker.reset();
            self.timedtext_breaker.reset();
        } else if self.config.cache.negative_debounce_s > 0.0 {
            // Negative-lookup / rapid-skip debounce before hitting the network.
            let first_seen = *self
                .first_seen_mono
                .entry(track_key.clone())
                .or_insert(now_mono);
            if now_mono - first_seen < self.config.cache.negative_debounce_s {
                return LookupResult::empty(track_key, req, track_offset_ds, global_offset_ds);
            }
        }

        // Only discover YouTube video_id on cache miss (zero HTTP traffic on cached hits).
        if resolved_vid.is_none()
            && is_web_media
            && (self.config.sponsorblock_enabled || self.config.experimental_yt_captions)
            && self.config.lrclib_base_url_override.is_none()
        {
            resolved_vid = self.discover_youtube_video_id(&req.title, &req.artist);
        }
        let video_id_ref = resolved_vid.as_deref().unwrap_or("");

        // SponsorBlock k-anonymous prefix lookup (dormant unless valid 11-char video_id is known).
        let offtopic_segments =
            if self.config.sponsorblock_enabled && is_valid_video_id(video_id_ref) {
                self.fetch_sb_segments(video_id_ref)
            } else {
                Vec::new()
            };

        let client = self.build_lrclib_client();
        let mut plain_fallback: Option<CacheEntry> = None;

        // Tier 1: LRCLIB cascade (MV full-duration probe first when SponsorBlock returned segments).
        if self
            .lrclib_breaker
            .remaining_wait_s(self.clock.mono_s())
            .is_none()
        {
            if let Some(entry) =
                self.try_lrclib(&client, &norm, &offtopic_segments, now_unix, is_web_media)
            {
                if !entry.plain_only {
                    self.cache.write(&cache_key, &entry);
                    return build_result_from_entry(
                        &entry,
                        false,
                        track_key,
                        req,
                        norm.speed_variant,
                        track_offset_ds,
                        global_offset_ds,
                    );
                }
                plain_fallback = Some(entry);
            }
        }

        // Tier 2: NetEase Cloud Music (strictly opt-in, default OFF!).
        if self.config.netease_enabled
            && self
                .netease_breaker
                .remaining_wait_s(self.clock.mono_s())
                .is_none()
        {
            match fetch_netease_lyrics(
                &self.transport,
                &norm.artist,
                &norm.title,
                norm.duration_s,
                norm.speed_variant,
            ) {
                Ok(Some(ne)) => {
                    self.netease_breaker.record_success();
                    let entry = CacheEntry {
                        v: CACHE_SCHEMA_VERSION,
                        lookup: CACHE_LOOKUP_REVISION,
                        fetched_at_s: self.clock.unix_s(),
                        not_found: false,
                        source: LyricSource::NetEase,
                        instrumental: false,
                        plain_only: false,
                        raw_synced: ne.raw_yrc.or(ne.raw_lrc),
                        raw_plain: None,
                        raw_lyricsfile: None,
                        track_name: ne.title,
                        artist_name: ne.artist,
                        album_name: String::new(),
                        duration_s: ne.duration_s,
                        offtopic_segments: offtopic_segments.clone(),
                    };
                    self.cache.write(&cache_key, &entry);
                    return build_result_from_parsed(
                        ne.parsed,
                        LyricSource::NetEase,
                        false,
                        false,
                        entry.duration_s,
                        &offtopic_segments,
                        norm.duration_s,
                        norm.speed_variant,
                        track_key,
                        req,
                        track_offset_ds,
                        global_offset_ds,
                    );
                }
                Ok(None) => {
                    self.netease_breaker.record_success();
                }
                Err(_) => {
                    let _ = self
                        .netease_breaker
                        .record_failure(self.clock.mono_s(), None);
                }
            }
        }

        // Tier 3: Experimental YouTube TimedText JSON3 (strictly opt-in OFF + valid video_id).
        if self.config.experimental_yt_captions
            && is_valid_video_id(video_id_ref)
            && plain_fallback.is_none()
            && self
                .timedtext_breaker
                .remaining_wait_s(self.clock.mono_s())
                .is_none()
        {
            for &(lang, kind) in &[
                ("vi", None),
                ("en", None),
                ("vi", Some("asr")),
                ("en", Some("asr")),
            ] {
                match fetch_timedtext_json3_with_kind(&self.transport, video_id_ref, lang, kind) {
                    TimedTextFetch::Found(parsed) => {
                        self.timedtext_breaker.record_success();
                        return build_result_from_parsed(
                            parsed,
                            LyricSource::YouTubeCaptions,
                            false,
                            false,
                            norm.duration_s,
                            &[], // Captions are already MV-timed.
                            norm.duration_s,
                            norm.speed_variant,
                            track_key,
                            req,
                            track_offset_ds,
                            global_offset_ds,
                        );
                    }
                    TimedTextFetch::NotFound => {
                        self.timedtext_breaker.record_success();
                    }
                    TimedTextFetch::Gated { retry_after_s } => {
                        let _ = self.timedtext_breaker.trip_for(
                            self.clock.mono_s(),
                            TIMEDTEXT_GATE_BACKOFF_S,
                            retry_after_s,
                        );
                        break;
                    }
                }
            }
        }

        // Plain fallback if LRCLIB found unsynced text and no synced upgrade succeeded.
        if let Some(entry) = plain_fallback {
            self.cache.write(&cache_key, &entry);
            return build_result_from_entry(
                &entry,
                false,
                track_key,
                req,
                norm.speed_variant,
                track_offset_ds,
                global_offset_ds,
            );
        }

        // Cache negative miss so skips don't repeatedly hammer upstream providers.
        let neg = CacheEntry {
            v: CACHE_SCHEMA_VERSION,
            lookup: CACHE_LOOKUP_REVISION,
            fetched_at_s: self.clock.unix_s(),
            not_found: true,
            source: LyricSource::None,
            instrumental: false,
            plain_only: false,
            raw_synced: None,
            raw_plain: None,
            raw_lyricsfile: None,
            track_name: norm.title,
            artist_name: norm.artist,
            album_name: norm.album,
            duration_s: norm.duration_s,
            offtopic_segments,
        };
        self.cache.write(&cache_key, &neg);
        LookupResult::empty(track_key, req, track_offset_ds, global_offset_ds)
    }

    fn build_lrclib_client(&self) -> LrclibClient {
        match &self.config.lrclib_base_url_override {
            Some(base) => LrclibClient::with_base_url(
                base.clone(),
                crate::lrclib::LRCLIB_TIMEOUT,
                self.config.lrclib_app_id.clone(),
            ),
            None => LrclibClient::new(self.config.lrclib_app_id.clone()),
        }
    }

    fn pace_lrclib(&mut self) {
        let now = self.clock.mono_s();
        let wait = self.lrclib_limiter.try_acquire(now);
        if wait > 0.0 {
            self.clock.sleep(Duration::from_secs_f64(wait));
            self.lrclib_limiter.commit_at(self.clock.mono_s());
        }
    }

    fn fetch_sb_segments(&mut self, video_id: &str) -> Vec<(f64, f64)> {
        if self
            .sb_breaker
            .remaining_wait_s(self.clock.mono_s())
            .is_some()
        {
            return Vec::new();
        }
        match fetch_offtopic_segments(&self.transport, video_id, SPONSORBLOCK_TIMEOUT) {
            Ok(segs) => {
                self.sb_breaker.record_success();
                segs
            }
            Err(_) => {
                let _ = self.sb_breaker.record_failure(self.clock.mono_s(), None);
                Vec::new()
            }
        }
    }

    fn discover_youtube_video_id(&self, title: &str, artist: &str) -> Option<String> {
        let query = format!("{} {}", title.trim(), artist.trim());
        let query = query.trim();
        if query.is_empty() {
            return None;
        }
        let url = format!(
            "https://www.youtube.com/results?search_query={}&sp=EgIQAQ%253D%253D",
            encode_query_value(query)
        );
        let opts = HttpRequestOptions {
            timeout: Duration::from_secs(3),
            max_bytes: 256 * 1024,
            redirects: RedirectPolicy::Allowlisted { max_redirects: 2 },
            truncate_on_max_bytes: true,
        };
        let resp = self
            .transport
            .get_text(&url, &[("Accept", "text/html")], &opts)
            .ok()?;
        if !(200..300).contains(&resp.status) {
            return None;
        }
        extract_first_matching_yt_id(&resp.body, title)
    }

    fn try_lrclib(
        &mut self,
        client: &LrclibClient,
        norm: &crate::normalize::NormalizedQuery,
        offtopic_segments: &[(f64, f64)],
        now_unix: i64,
        is_web_media: bool,
    ) -> Option<CacheEntry> {
        let mut best_plain: Option<LrclibRecord> = None;
        let mut fetched_lists: Vec<(String, String, Vec<LrclibRecord>)> = Vec::new();
        let has_offtopic = !offtopic_segments.is_empty();
        let sb_total = total_offtopic_s(offtopic_segments);

        // Step 1: exact GET with album (if non-empty)
        if !norm.artist.is_empty() && !norm.title.is_empty() && !norm.album.is_empty() {
            self.pace_lrclib();
            match client.get(
                &self.transport,
                &norm.artist,
                &norm.title,
                Some(&norm.album),
                norm.duration_s,
            ) {
                LrclibFetch::Found(rec) => {
                    self.lrclib_breaker.record_success();
                    if rec.instrumental || rec.has_usable_synced() {
                        return Some(entry_from_lrclib(&rec, now_unix, offtopic_segments));
                    }
                    best_plain = Some(rec);
                }
                LrclibFetch::NotFound => self.lrclib_breaker.record_success(),
                LrclibFetch::RateLimitedOrServer(f) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), f.retry_after_s);
                    return best_plain.map(|r| entry_from_lrclib(&r, now_unix, offtopic_segments));
                }
                LrclibFetch::Error(_) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), None);
                    if self
                        .lrclib_breaker
                        .remaining_wait_s(self.clock.mono_s())
                        .is_some()
                    {
                        return best_plain
                            .map(|r| entry_from_lrclib(&r, now_unix, offtopic_segments));
                    }
                }
            }
        }

        // Step 2: exact GET without album (also catches native MV-timed records when offtopic non-empty).
        if !norm.artist.is_empty() && !norm.title.is_empty() {
            self.pace_lrclib();
            match client.get(
                &self.transport,
                &norm.artist,
                &norm.title,
                None,
                norm.duration_s,
            ) {
                LrclibFetch::Found(rec) => {
                    self.lrclib_breaker.record_success();
                    if rec.instrumental || rec.has_usable_synced() {
                        return Some(entry_from_lrclib(&rec, now_unix, offtopic_segments));
                    }
                    if best_plain.is_none() {
                        best_plain = Some(rec);
                    }
                }
                LrclibFetch::NotFound => self.lrclib_breaker.record_success(),
                LrclibFetch::RateLimitedOrServer(f) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), f.retry_after_s);
                    return best_plain.map(|r| entry_from_lrclib(&r, now_unix, offtopic_segments));
                }
                LrclibFetch::Error(_) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), None);
                    if self
                        .lrclib_breaker
                        .remaining_wait_s(self.clock.mono_s())
                        .is_some()
                    {
                        return best_plain
                            .map(|r| entry_from_lrclib(&r, now_unix, offtopic_segments));
                    }
                }
            }
        }

        // When SponsorBlock returned segments, search using estimated studio duration.
        let search_duration_s = if has_offtopic {
            norm.duration_s.map(|d| (d - sb_total).max(30.0))
        } else {
            norm.duration_s
        };

        // Step 3: search across primary & browser title hypotheses (incl. VI-folded & live-stripped).
        for hyp in &norm.hypotheses {
            if self
                .lrclib_breaker
                .remaining_wait_s(self.clock.mono_s())
                .is_some()
            {
                break;
            }
            self.pace_lrclib();
            let artist_opt = if hyp.artist.is_empty() {
                None
            } else {
                Some(hyp.artist.as_str())
            };
            let fetch = if self.config.lrclib_v2_search {
                client.search_v2_with_fallback(
                    &self.transport,
                    artist_opt,
                    &hyp.title,
                    search_duration_s,
                    norm.speed_variant,
                    hyp.allow_synced_only_if_duration_fits,
                )
            } else {
                match client.search(&self.transport, artist_opt, &hyp.title) {
                    LrclibFetch::Found(list) => {
                        let picked = pick_best_record(
                            &list,
                            &hyp.artist,
                            &hyp.title,
                            search_duration_s,
                            norm.speed_variant,
                            hyp.allow_synced_only_if_duration_fits,
                        )
                        .cloned();
                        if picked.is_none() && is_web_media {
                            fetched_lists.push((hyp.artist.clone(), hyp.title.clone(), list));
                        }
                        match picked {
                            Some(best) => LrclibFetch::Found(best),
                            None => LrclibFetch::NotFound,
                        }
                    }
                    LrclibFetch::NotFound => LrclibFetch::NotFound,
                    LrclibFetch::RateLimitedOrServer(f) => LrclibFetch::RateLimitedOrServer(f),
                    LrclibFetch::Error(e) => LrclibFetch::Error(e),
                }
            };
            match fetch {
                LrclibFetch::Found(rec) => {
                    self.lrclib_breaker.record_success();
                    if rec.instrumental || rec.has_usable_synced() {
                        return Some(entry_from_lrclib(&rec, now_unix, offtopic_segments));
                    }
                    if best_plain.is_none() {
                        best_plain = Some(rec);
                    }
                }
                LrclibFetch::NotFound => self.lrclib_breaker.record_success(),
                LrclibFetch::RateLimitedOrServer(f) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), f.retry_after_s);
                    break;
                }
                LrclibFetch::Error(_) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), None);
                    if self
                        .lrclib_breaker
                        .remaining_wait_s(self.clock.mono_s())
                        .is_some()
                    {
                        break;
                    }
                }
            }
        }

        // Step 4: title-only search fallback (when artist was non-empty and might differ).
        if !norm.artist.is_empty()
            && self
                .lrclib_breaker
                .remaining_wait_s(self.clock.mono_s())
                .is_none()
        {
            self.pace_lrclib();
            match client.search(&self.transport, None, &norm.title) {
                LrclibFetch::Found(list) => {
                    self.lrclib_breaker.record_success();
                    let picked = pick_best_record(
                        &list,
                        &norm.artist,
                        &norm.title,
                        search_duration_s,
                        norm.speed_variant,
                        false,
                    )
                    .cloned();
                    if let Some(best) = picked {
                        if best.instrumental || best.has_usable_synced() {
                            return Some(entry_from_lrclib(&best, now_unix, offtopic_segments));
                        }
                        if best_plain.is_none() {
                            best_plain = Some(best);
                        }
                    } else if is_web_media {
                        fetched_lists.push((norm.artist.clone(), norm.title.clone(), list));
                    }
                }
                LrclibFetch::NotFound => self.lrclib_breaker.record_success(),
                LrclibFetch::RateLimitedOrServer(f) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), f.retry_after_s);
                }
                LrclibFetch::Error(_) => {
                    let _ = self
                        .lrclib_breaker
                        .record_failure(self.clock.mono_s(), None);
                }
            }
        }

        // Step 5: Official YouTube MV relaxed-duration fallback over already-fetched candidates
        // (handles drama intro/outro skits making MV 30-210s longer than studio track).
        if is_web_media {
            if let Some(mv_dur) = norm.duration_s.filter(|d| *d >= 60.0) {
                for (q_artist, q_title, list) in &fetched_lists {
                    if let Some(best) = pick_best_record_mv_relaxed(list, q_artist, q_title, mv_dur)
                    {
                        if best.instrumental || best.has_usable_synced() {
                            return Some(entry_from_lrclib(best, now_unix, offtopic_segments));
                        }
                        if best_plain.is_none() {
                            best_plain = Some(best.clone());
                        }
                    }
                }
            }
        }

        best_plain.map(|r| entry_from_lrclib(&r, now_unix, offtopic_segments))
    }
}

/// Heuristic detector matching YouTube/MV titles and channel names (adapted from `NotchNeik`).
#[must_use]
pub fn looks_like_youtube_media(title: &str, artist: &str) -> bool {
    let t = title.to_ascii_lowercase();
    let a = artist.to_ascii_lowercase();
    a.contains("vevo")
        || a.ends_with(" - topic")
        || a.contains("youtube")
        || a.contains("official")
        || t.contains("official mv")
        || t.contains("official music video")
        || t.contains("official lyric")
        || t.contains("official audio")
        || t.contains("lyrics video")
        || t.contains("lyric video")
        || t.contains("vietsub")
        || t.contains(" | ")
}

/// Extracts the first valid 11-char YouTube `videoId` from a bounded search HTML prefix
/// whose nearby title shares significant token overlap with `target_title`.
fn extract_first_matching_yt_id(html: &str, target_title: &str) -> Option<String> {
    let q_folded = fold_ascii(target_title);
    if q_folded.is_empty() {
        return None;
    }
    let marker = r#""videoId":""#;
    let mut offset = 0usize;
    let mut attempts = 0usize;
    while let Some(rel) = html[offset..].find(marker) {
        if attempts >= 20 {
            break;
        }
        attempts += 1;
        let id_start = offset + rel + marker.len();
        let Some(rest) = html.get(id_start..) else {
            break;
        };
        if rest.len() < 12 {
            break;
        }
        let cand_id = &rest[..11];
        if rest.as_bytes()[11] == b'"' && is_valid_video_id(cand_id) {
            let window_end = (id_start + 600).min(html.len());
            let mut end = window_end;
            while end > id_start && !html.is_char_boundary(end) {
                end -= 1;
            }
            let snippet = &html[id_start..end];
            if let Some(cand_title) = extract_nearby_yt_title(snippet) {
                let c_folded = fold_ascii(&cand_title);
                if !c_folded.is_empty()
                    && (c_folded.contains(&q_folded)
                        || q_folded.contains(&c_folded)
                        || token_overlap(&q_folded, &c_folded) >= 0.35)
                {
                    return Some(cand_id.to_owned());
                }
            }
        }
        offset = id_start + 11;
    }
    None
}

fn extract_nearby_yt_title(snippet: &str) -> Option<String> {
    for needle in [
        r#""title":{"runs":[{"text":""#,
        r#""title":{"simpleText":""#,
    ] {
        if let Some(pos) = snippet.find(needle) {
            let start = pos + needle.len();
            let tail = snippet.get(start..)?;
            let mut out = String::new();
            let mut chars = tail.chars();
            while let Some(ch) = chars.next() {
                if ch == '"' {
                    break;
                }
                if ch == '\\' {
                    if let Some(esc) = chars.next() {
                        match esc {
                            '"' => out.push('"'),
                            '\\' => out.push('\\'),
                            '/' => out.push('/'),
                            'n' => out.push(' '),
                            'u' => {
                                let hex: String = chars.by_ref().take(4).collect();
                                if let Ok(code) = u32::from_str_radix(&hex, 16) {
                                    if let Some(decoded) = char::from_u32(code) {
                                        out.push(decoded);
                                    }
                                }
                            }
                            _ => out.push(esc),
                        }
                    }
                } else {
                    out.push(ch);
                }
            }
            if !out.trim().is_empty() {
                return Some(out);
            }
        }
    }
    None
}

fn entry_from_lrclib(
    rec: &LrclibRecord,
    fetched_at_s: i64,
    offtopic_segments: &[(f64, f64)],
) -> CacheEntry {
    let has_synced = rec.has_usable_synced();
    let source = if has_synced || rec.instrumental {
        LyricSource::LrcLib
    } else {
        LyricSource::Plain
    };
    CacheEntry {
        v: CACHE_SCHEMA_VERSION,
        lookup: CACHE_LOOKUP_REVISION,
        fetched_at_s,
        not_found: false,
        source,
        instrumental: rec.instrumental,
        plain_only: !rec.instrumental && !has_synced && rec.has_usable_plain(),
        raw_synced: rec.synced_lyrics.clone(),
        raw_plain: rec.plain_lyrics.clone(),
        raw_lyricsfile: rec.lyricsfile.clone(),
        track_name: rec.track_name.clone(),
        artist_name: rec.artist_name.clone(),
        album_name: rec.album_name.clone(),
        duration_s: rec.duration,
        offtopic_segments: offtopic_segments.to_vec(),
    }
}

fn build_result_from_entry(
    entry: &CacheEntry,
    from_cache: bool,
    track_key: String,
    req: &LookupRequest,
    speed_variant: SpeedVariant,
    track_offset_ds: i32,
    global_offset_ds: i32,
) -> LookupResult {
    let source = if from_cache {
        LyricSource::Cache
    } else {
        entry.source
    };
    let parsed = parse_entry_lyrics(entry);
    build_result_from_parsed(
        parsed,
        source,
        entry.instrumental,
        from_cache,
        entry.duration_s,
        &entry.offtopic_segments,
        req.duration_s,
        speed_variant,
        track_key,
        req,
        track_offset_ds,
        global_offset_ds,
    )
}

fn parse_entry_lyrics(entry: &CacheEntry) -> ParsedLyrics {
    if let Some(ref yaml) = entry.raw_lyricsfile {
        if let Ok(p) = parse_lyricsfile_yaml(yaml) {
            if p.lines.len() >= MIN_LINES {
                return p;
            }
        }
    }
    if let Some(ref synced) = entry.raw_synced {
        let p = if synced.trim_start().starts_with('[') && synced.contains("](") {
            parse_yrc(synced).unwrap_or_default()
        } else {
            parse_lrc(synced).unwrap_or_default()
        };
        if p.lines.len() >= MIN_LINES {
            return p;
        }
    }
    if let Some(ref plain) = entry.raw_plain {
        return parse_plain_lyrics(plain).unwrap_or_default();
    }
    ParsedLyrics::default()
}

#[allow(clippy::too_many_arguments)]
fn build_result_from_parsed(
    mut parsed: ParsedLyrics,
    source: LyricSource,
    instrumental: bool,
    from_cache: bool,
    record_duration_s: Option<f64>,
    offtopic_segments: &[(f64, f64)],
    mv_duration_s: Option<f64>,
    speed_variant: SpeedVariant,
    track_key: String,
    req: &LookupRequest,
    track_offset_ds: i32,
    global_offset_ds: i32,
) -> LookupResult {
    let mut mv_shifted = false;
    let line_times: Vec<f64> = parsed.lines.iter().map(|l| l.time_s).collect();
    if parsed.is_synced
        && should_apply_offtopic_to_lyrics(
            false,
            record_duration_s,
            mv_duration_s,
            &line_times,
            offtopic_segments,
        )
    {
        for line in &mut parsed.lines {
            line.time_s = shift_timestamp(line.time_s, offtopic_segments);
            if let Some(end) = line.end_s.as_mut() {
                *end = shift_timestamp(*end, offtopic_segments);
            }
            for w in &mut line.words {
                w.time_s = shift_timestamp(w.time_s, offtopic_segments);
            }
        }
        mv_shifted = true;
    }

    if let (Some(playing_s), Some(rec_s)) = (mv_duration_s, record_duration_s) {
        if let Some(ratio) = speed_scale_ratio(speed_variant, playing_s, rec_s) {
            // Convert studio record timestamp into slowed/sped-up playback timeline.
            scale_timing(&mut parsed.lines, 1.0 / ratio);
        }
    }

    if parsed.is_synced {
        insert_instrumental_breaks(&mut parsed.lines, INSTRUMENTAL_GAP_S);
    }

    let final_source = if !parsed.is_synced
        && !instrumental
        && parsed.plain_text.is_some()
        && source != LyricSource::Cache
    {
        LyricSource::Plain
    } else {
        source
    };

    let offtopic_total = if mv_shifted {
        total_offtopic_s(offtopic_segments)
    } else {
        0.0
    };

    LookupResult {
        lines: parsed.lines,
        plain_text: parsed.plain_text,
        instrumental,
        metadata: LyricsMetadata {
            source: final_source,
            mv_shifted,
            offtopic_total_s: offtopic_total,
            is_wide_art: req.is_wide_art,
            art_color_rgb: req.art_color_rgb,
            track_offset_ds,
            global_offset_ds,
        },
        from_cache,
        track_key,
        offtopic_segments: offtopic_segments.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cache::InMemoryCacheStore;
    use crate::error::HttpError;
    use crate::http::{HttpBytesResponse, HttpRequestOptions, HttpResponse};
    use crate::ports::NoopVideoIdResolver;
    use std::sync::{Arc, Mutex};

    #[derive(Clone)]
    struct FakeClock {
        mono_s: Arc<Mutex<f64>>,
        unix_s: Arc<Mutex<i64>>,
    }

    impl FakeClock {
        fn new(mono: f64, unix: i64) -> Self {
            Self {
                mono_s: Arc::new(Mutex::new(mono)),
                unix_s: Arc::new(Mutex::new(unix)),
            }
        }
    }

    impl LyricsClock for FakeClock {
        fn mono_s(&self) -> f64 {
            self.mono_s.lock().map(|g| *g).unwrap_or(0.0)
        }
        fn unix_s(&self) -> i64 {
            self.unix_s.lock().map(|g| *g).unwrap_or(0)
        }
        fn sleep(&self, dur: Duration) {
            if let Ok(mut m) = self.mono_s.lock() {
                *m += dur.as_secs_f64();
            }
        }
    }

    type MockHandler = Box<dyn Fn(&str) -> Result<HttpResponse, HttpError> + Send + Sync>;

    struct RouterMock {
        seen: Arc<Mutex<Vec<String>>>,
        handler: MockHandler,
    }

    impl HttpTransport for RouterMock {
        fn get_bytes(
            &self,
            url: &str,
            headers: &[(&str, &str)],
            options: &HttpRequestOptions,
        ) -> Result<HttpBytesResponse, HttpError> {
            let r = self.get_text(url, headers, options)?;
            Ok(HttpBytesResponse {
                status: r.status,
                bytes: r.body.into_bytes(),
                retry_after_s: r.retry_after_s,
            })
        }

        fn get_text(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            _options: &HttpRequestOptions,
        ) -> Result<HttpResponse, HttpError> {
            if let Ok(mut s) = self.seen.lock() {
                s.push(url.to_owned());
            }
            (self.handler)(url)
        }
    }

    #[test]
    fn default_config_keeps_netease_timedtext_and_uia_off() {
        let cfg = LyricsConfig::default();
        assert!(cfg.online_enabled);
        assert!(cfg.sponsorblock_enabled);
        assert!(!cfg.netease_enabled);
        assert!(!cfg.experimental_yt_captions);
        assert!(!cfg.uia_browser_url_enabled);
        assert_eq!(cfg.global_offset_ds, 0);
    }

    #[test]
    fn cascade_hits_cache_and_never_calls_netease_when_off() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mock = RouterMock {
            seen: Arc::clone(&seen),
            handler: Box::new(|url| {
                assert!(
                    !url.contains("music.163.com"),
                    "NetEase must stay OFF by default"
                );
                assert!(
                    !url.contains("youtube.com/api/timedtext"),
                    "TimedText must stay OFF by default"
                );
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                    retry_after_s: None,
                })
            }),
        };
        let mut cfg = LyricsConfig::default();
        cfg.cache.negative_debounce_s = 0.0;
        let mut svc = LyricsService::new(
            cfg,
            InMemoryCacheStore::new(),
            mock,
            FakeClock::new(10.0, 1_700_000_000),
            NoopVideoIdResolver,
        );
        let req = LookupRequest {
            app_id: "Chrome".to_owned(),
            title: "Unknown Song (Official MV)".to_owned(),
            artist: "Nobody".to_owned(),
            album: String::new(),
            duration_s: Some(200.0),
            video_id: None,
            is_wide_art: true,
            art_color_rgb: None,
            force_refresh: false,
        };
        let r1 = svc.lookup(&req);
        assert_eq!(r1.metadata.source, LyricSource::None);
        let calls_after_first = seen.lock().map(|g| g.len()).unwrap_or(0);
        assert!(calls_after_first > 0);
        // Second call hits negative disk cache => zero extra HTTP calls.
        let r2 = svc.lookup(&req);
        assert_eq!(r2.metadata.source, LyricSource::None);
        assert_eq!(seen.lock().map(|g| g.len()).unwrap_or(0), calls_after_first);
    }

    #[test]
    fn cascade_applies_sponsorblock_intro_to_studio_lrclib_hit_and_caches() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let mock = RouterMock {
            seen: Arc::clone(&seen),
            handler: Box::new(|url| {
                if url.contains("sponsor.ajay.app") {
                    assert!(url.contains("?category=music_offtopic"));
                    return Ok(HttpResponse {
                        status: 200,
                        body: r#"[{"videoID":"dQw4w9WgXcQ","segments":[{"segment":[0.0,26.4],"category":"music_offtopic","votes":5,"actionType":"skip"}]}]"#.to_owned(),
                        retry_after_s: None,
                    });
                }
                if url.contains("/api/get") {
                    return Ok(HttpResponse {
                        status: 200,
                        body: r#"{"id":9,"trackName":"Sugar","artistName":"Maroon 5","duration":301,"syncedLyrics":"[00:07.00]Line one\n[00:10.00]Line two\n[00:13.00]Line three\n[00:16.00]Line four"}"#.to_owned(),
                        retry_after_s: None,
                    });
                }
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                    retry_after_s: None,
                })
            }),
        };
        let mut cfg = LyricsConfig::default();
        cfg.cache.negative_debounce_s = 0.0;
        let mut svc = LyricsService::new(
            cfg,
            InMemoryCacheStore::new(),
            mock,
            FakeClock::new(10.0, 1_700_000_000),
            NoopVideoIdResolver,
        );
        let req = LookupRequest {
            app_id: "Chrome".to_owned(),
            title: "Maroon 5 - Sugar (Official Music Video)".to_owned(),
            artist: "Maroon 5VEVO".to_owned(),
            album: String::new(),
            duration_s: Some(301.0),
            video_id: Some("dQw4w9WgXcQ".to_owned()),
            is_wide_art: true,
            art_color_rgb: Some([120, 40, 200]),
            force_refresh: false,
        };
        let res = svc.lookup(&req);
        assert_eq!(res.metadata.source, LyricSource::LrcLib);
        assert!(res.metadata.mv_shifted);
        assert!((res.metadata.offtopic_total_s - 26.4).abs() < 1e-6);
        let first_lyric = res
            .lines
            .iter()
            .find(|l| !l.text.is_empty())
            .map(|l| l.time_s);
        assert!((first_lyric.unwrap_or(0.0) - 33.4).abs() < 1e-6);

        // Cached second lookup preserves shift without double-shifting!
        let cached = svc.lookup(&req);
        assert!(cached.from_cache);
        assert_eq!(cached.metadata.source, LyricSource::Cache);
        assert!(cached.metadata.mv_shifted);
        let cached_first = cached
            .lines
            .iter()
            .find(|l| !l.text.is_empty())
            .map(|l| l.time_s);
        assert!((cached_first.unwrap_or(0.0) - 33.4).abs() < 1e-6);
    }

    #[test]
    fn cascade_falls_back_to_vietnamese_folded_hypothesis_and_opt_in_sources() {
        let mock = RouterMock {
            seen: Arc::new(Mutex::new(Vec::new())),
            handler: Box::new(|url| {
                if url.contains("/api/search") {
                    return Ok(HttpResponse {
                        status: 200,
                        body: r#"[{"id":77,"trackName":"Hãy Trao Cho Anh","artistName":"Sơn Tùng M-TP","duration":245,"syncedLyrics":"[00:10.00]Một\n[00:13.00]Hai\n[00:16.00]Ba\n[00:19.00]Bốn"}]"#.to_owned(),
                        retry_after_s: None,
                    });
                }
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                    retry_after_s: None,
                })
            }),
        };
        let mut cfg = LyricsConfig::default();
        cfg.cache.negative_debounce_s = 0.0;
        let mut svc = LyricsService::new(
            cfg,
            InMemoryCacheStore::new(),
            mock,
            FakeClock::new(10.0, 1_700_000_000),
            NoopVideoIdResolver,
        );
        let req = LookupRequest {
            app_id: "msedge.exe".to_owned(),
            title: "SON TUNG M-TP | HAY TRAO CHO ANH | OFFICIAL MV".to_owned(),
            artist: "Son Tung Official".to_owned(),
            album: String::new(),
            duration_s: Some(245.0),
            video_id: None,
            is_wide_art: true,
            art_color_rgb: None,
            force_refresh: false,
        };
        let res = svc.lookup(&req);
        assert_eq!(res.metadata.source, LyricSource::LrcLib);
        assert!(res.lines.iter().any(|l| l.text == "Một"));
    }

    #[test]
    fn cascade_uses_timedtext_when_opt_in_and_video_id_present_and_debounce_blocks_skip() {
        let mock = RouterMock {
            seen: Arc::new(Mutex::new(Vec::new())),
            handler: Box::new(|url| {
                if url.contains("www.youtube.com/api/timedtext") {
                    return Ok(HttpResponse {
                        status: 200,
                        body: r#"{"events":[{"tStartMs":1000,"segs":[{"utf8":"Cap 1"}]},{"tStartMs":3000,"segs":[{"utf8":"Cap 2"}]},{"tStartMs":5000,"segs":[{"utf8":"Cap 3"}]},{"tStartMs":7000,"segs":[{"utf8":"Cap 4"}]}]}"#.to_owned(),
                        retry_after_s: None,
                    });
                }
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                    retry_after_s: None,
                })
            }),
        };
        let clock = FakeClock::new(0.0, 1_700_000_000);
        let cfg = LyricsConfig {
            experimental_yt_captions: true,
            sponsorblock_enabled: false,
            ..Default::default()
        };
        let mut svc = LyricsService::new(
            cfg,
            InMemoryCacheStore::new(),
            mock,
            clock.clone(),
            NoopVideoIdResolver,
        );
        let req = LookupRequest {
            app_id: "Chrome".to_owned(),
            title: "Artist - Rare Track".to_owned(),
            artist: "Artist".to_owned(),
            album: String::new(),
            duration_s: Some(180.0),
            video_id: Some("dQw4w9WgXcQ".to_owned()),
            is_wide_art: true,
            art_color_rgb: None,
            force_refresh: false,
        };
        // First call at t = 0.0 is suppressed by 1.5s rapid-skip debounce.
        let debounced = svc.lookup(&req);
        assert_eq!(debounced.metadata.source, LyricSource::None);
        // Advance past debounce window => hits TimedText fallback!
        clock.sleep(Duration::from_secs(2));
        let found = svc.lookup(&req);
        assert_eq!(found.metadata.source, LyricSource::YouTubeCaptions);
        assert_eq!(found.lines.len(), 4);
    }

    #[test]
    fn uia_resolver_not_invoked_when_opt_in_is_false() {
        use crate::ports::VideoIdHint;
        use std::sync::atomic::{AtomicUsize, Ordering};

        struct SpyResolver(Arc<AtomicUsize>);
        impl VideoIdResolver for SpyResolver {
            fn resolve(&self, _app_id: &str, _media_title: &str) -> VideoIdHint {
                self.0.fetch_add(1, Ordering::SeqCst);
                VideoIdHint::BrowserAddressBar {
                    video_id: "dQw4w9WgXcQ".to_owned(),
                }
            }
        }

        let calls = Arc::new(AtomicUsize::new(0));
        let mock = RouterMock {
            seen: Arc::new(Mutex::new(Vec::new())),
            handler: Box::new(|_| {
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                    retry_after_s: None,
                })
            }),
        };
        let mut cfg = LyricsConfig::default();
        cfg.cache.negative_debounce_s = 0.0;
        let mut svc = LyricsService::new(
            cfg,
            InMemoryCacheStore::new(),
            mock,
            FakeClock::new(10.0, 1_700_000_000),
            SpyResolver(Arc::clone(&calls)),
        );
        let req = LookupRequest {
            app_id: "Chrome".to_owned(),
            title: "Artist - Song".to_owned(),
            artist: "Artist".to_owned(),
            album: String::new(),
            duration_s: Some(200.0),
            video_id: None,
            is_wide_art: true,
            art_color_rgb: None,
            force_refresh: false,
        };
        let _ = svc.lookup(&req);
        assert_eq!(calls.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn extract_yt_id_matches_overlapping_title_and_ignores_unrelated() {
        let html = r#"{"videoId":"aaaaaaaaaaa","title":{"runs":[{"text":"Unrelated Podcast Episode"}]}}{"videoId":"dQw4w9WgXcQ","title":{"runs":[{"text":"Sơn Tùng M-TP | Hãy Trao Cho Anh | Official MV"}]}}"#;
        assert_eq!(
            extract_first_matching_yt_id(html, "Hay Trao Cho Anh").as_deref(),
            Some("dQw4w9WgXcQ")
        );
    }

    #[test]
    fn force_refresh_bypasses_negative_cache_and_debounce_and_mv_relaxed_matches() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let now_found = Arc::new(AtomicBool::new(false));
        let found_flag = Arc::clone(&now_found);
        let mock = RouterMock {
            seen: Arc::new(Mutex::new(Vec::new())),
            handler: Box::new(move |url| {
                if url.contains("/api/search") && found_flag.load(Ordering::SeqCst) {
                    return Ok(HttpResponse {
                        status: 200,
                        body: r#"[{"id":88,"trackName":"Nơi Này Có Anh","artistName":"Sơn Tùng M-TP","duration":240,"syncedLyrics":"[00:10.00]Dòng một\n[00:13.00]Dòng hai\n[00:16.00]Dòng ba\n[00:19.00]Dòng bốn"}]"#.to_owned(),
                        retry_after_s: None,
                    });
                }
                Ok(HttpResponse {
                    status: 404,
                    body: String::new(),
                    retry_after_s: None,
                })
            }),
        };
        let cfg = LyricsConfig {
            sponsorblock_enabled: false,
            ..Default::default()
        };
        let mut svc = LyricsService::new(
            cfg,
            InMemoryCacheStore::new(),
            mock,
            FakeClock::new(0.0, 1_700_000_000),
            NoopVideoIdResolver,
        );
        // Official MV is 315s (+75s intro/outro drama vs 240s studio audio).
        let req = LookupRequest {
            app_id: "coccoc.exe".to_owned(),
            title: "Sơn Tùng M-TP - Nơi Này Có Anh | Official MV".to_owned(),
            artist: "Sơn Tùng M-TP Official".to_owned(),
            album: String::new(),
            duration_s: Some(315.0),
            video_id: None,
            is_wide_art: true,
            art_color_rgb: None,
            force_refresh: true,
        };
        let miss = svc.lookup(&req);
        assert_eq!(miss.metadata.source, LyricSource::None);
        now_found.store(true, Ordering::SeqCst);
        let hit = svc.lookup(&req);
        assert_eq!(hit.metadata.source, LyricSource::LrcLib);
        assert!(hit.lines.iter().any(|l| l.text == "Dòng một"));
    }
}
