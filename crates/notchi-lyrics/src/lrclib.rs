//! LRCLIB HTTP API client (`GET /api/get`, `GET /api/get/{id}`, `GET /api/search`,
//! and opt-in beta `GET /api/v2/search` with automatic v1 fallback).
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/lrclib.rs`, MIT, commit `3a256b68`).
//! Honors `Retry-After` headers, retries `502..=504` once, and handles non-JSON edge-throttle
//! bodies safely without failing the lookup worker.

use std::time::Duration;

use percent_encoding::{utf8_percent_encode, AsciiSet, CONTROLS};
use serde::{Deserialize, Serialize};

use crate::error::LyricsError;
use crate::http::{HttpRequestOptions, HttpTransport, MAX_RESPONSE_BYTES};
use crate::normalize::{
    score_candidate, score_candidate_mv_relaxed, CandidateScoreInput, SpeedVariant, MIN_LINES,
};

/// Official LRCLIB HTTPS base URL.
pub const LRCLIB_BASE: &str = "https://lrclib.net";

/// Per-request timeout for LRCLIB lookups (8s per ADR-005).
pub const LRCLIB_TIMEOUT: Duration = Duration::from_secs(8);

/// RFC-3986 query-component percent-encoding set.
const QUERY_ENCODE_SET: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'#')
    .add(b'$')
    .add(b'%')
    .add(b'&')
    .add(b'+')
    .add(b',')
    .add(b'/')
    .add(b':')
    .add(b';')
    .add(b'<')
    .add(b'=')
    .add(b'>')
    .add(b'?')
    .add(b'@')
    .add(b'[')
    .add(b'\\')
    .add(b']')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

/// Encodes a single query-string value safely using `percent-encoding = "=2.3.2"`.
#[must_use]
pub fn encode_query_value(val: &str) -> String {
    utf8_percent_encode(val, QUERY_ENCODE_SET).to_string()
}

/// Full record returned by `/api/get`, `/api/get/{id}`, and `/api/search`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibRecord {
    /// Numeric LRCLIB record ID.
    #[serde(default)]
    pub id: u64,
    /// Track name.
    #[serde(default)]
    pub track_name: String,
    /// Artist name.
    #[serde(default)]
    pub artist_name: String,
    /// Album name.
    #[serde(default)]
    pub album_name: String,
    /// Duration in seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// `true` if LRCLIB marks this track instrumental.
    #[serde(default)]
    pub instrumental: bool,
    /// Unsynced plain lyrics.
    #[serde(default)]
    pub plain_lyrics: Option<String>,
    /// Line-synced (or enhanced) LRC text.
    #[serde(default)]
    pub synced_lyrics: Option<String>,
    /// Optional LRCLIB YAML `lyricsfile` word-synced payload.
    #[serde(default)]
    pub lyricsfile: Option<String>,
    /// Flag indicating word-level timing exists (`lyricsfile` v1.0).
    #[serde(default)]
    pub has_word_sync: bool,
}

impl LrclibRecord {
    /// Returns `true` if synced LRC or `lyricsfile` payload is present and non-stub.
    #[must_use]
    pub fn has_usable_synced(&self) -> bool {
        self.lyricsfile
            .as_deref()
            .is_some_and(|s| s.lines().filter(|l| !l.trim().is_empty()).count() >= MIN_LINES)
            || self
                .synced_lyrics
                .as_deref()
                .is_some_and(|s| non_empty_line_count(s) >= MIN_LINES)
    }

    /// Returns `true` if plain lyrics are present and non-stub.
    #[must_use]
    pub fn has_usable_plain(&self) -> bool {
        self.plain_lyrics
            .as_deref()
            .is_some_and(|s| non_empty_line_count(s) >= MIN_LINES)
    }

    /// Returns `true` if the record contains instrumental flag or usable lyrics.
    #[must_use]
    pub fn is_usable(&self) -> bool {
        self.instrumental || self.has_usable_synced() || self.has_usable_plain()
    }
}

/// Summary record returned by beta `GET /api/v2/search` (~91% smaller payloads).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LrclibV2Summary {
    /// Numeric record ID used with `GET /api/get/{id}`.
    #[serde(default)]
    pub id: u64,
    /// Track name.
    #[serde(default)]
    pub track_name: String,
    /// Artist name.
    #[serde(default)]
    pub artist_name: String,
    /// Album name.
    #[serde(default)]
    pub album_name: String,
    /// Duration in seconds.
    #[serde(default)]
    pub duration: Option<f64>,
    /// Instrumental flag.
    #[serde(default)]
    pub instrumental: bool,
    /// Whether word-synced lyrics exist.
    #[serde(default)]
    pub has_word_sync: bool,
    /// Whether synced lyrics exist.
    #[serde(default)]
    pub has_synced_lyrics: bool,
    /// Whether plain lyrics exist.
    #[serde(default)]
    pub has_plain_lyrics: bool,
}

/// Rate-limit or transient server failure metadata propagated to `CircuitBreaker`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LrclibHttpFailure {
    /// HTTP status code (e.g. `429`, `502`, `503`, `504`).
    pub status: u16,
    /// Parsed `Retry-After` seconds if supplied.
    pub retry_after_s: Option<u64>,
}

/// Result of an LRCLIB endpoint call.
#[derive(Clone, Debug, PartialEq)]
pub enum LrclibFetch<T> {
    /// Matching payload(s) decoded cleanly.
    Found(T),
    /// Clean miss (HTTP 404 or empty search result).
    NotFound,
    /// HTTP 429 or transient 5xx after optional single retry.
    RateLimitedOrServer(LrclibHttpFailure),
    /// Transport/network failure.
    Error(LyricsError),
}

/// Stateless LRCLIB client parameterized by base URL and optional `Lrclib-App-Id`.
#[derive(Clone, Debug)]
pub struct LrclibClient {
    base_url: String,
    timeout: Duration,
    app_id: Option<String>,
}

impl LrclibClient {
    /// Creates a client targeting the official `https://lrclib.net` endpoint.
    #[must_use]
    pub fn new(app_id: Option<String>) -> Self {
        Self {
            base_url: LRCLIB_BASE.to_owned(),
            timeout: LRCLIB_TIMEOUT,
            app_id: app_id.filter(|s| !s.trim().is_empty()),
        }
    }

    /// Creates a client targeting a custom base URL (for local loopback integration tests).
    #[must_use]
    pub fn with_base_url(base_url: String, timeout: Duration, app_id: Option<String>) -> Self {
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            timeout,
            app_id: app_id.filter(|s| !s.trim().is_empty()),
        }
    }

    /// Builds the `GET /api/get` URL (optionally including `album_name` and `duration`).
    #[must_use]
    pub fn build_get_url(
        &self,
        artist: &str,
        title: &str,
        album: Option<&str>,
        duration_s: Option<f64>,
    ) -> String {
        let mut url = format!(
            "{}/api/get?artist_name={}&track_name={}",
            self.base_url,
            encode_query_value(artist),
            encode_query_value(title)
        );
        if let Some(al) = album.filter(|s| !s.trim().is_empty()) {
            url.push_str("&album_name=");
            url.push_str(&encode_query_value(al));
        }
        if let Some(d) = duration_s.filter(|d| d.is_finite() && *d > 0.0) {
            url.push_str(&format!("&duration={}", d.round() as u64));
        }
        url
    }

    /// Builds the `GET /api/get/{id}` URL.
    #[must_use]
    pub fn build_get_by_id_url(&self, id: u64) -> String {
        format!("{}/api/get/{id}", self.base_url)
    }

    /// Builds the `GET /api/search` URL (v1).
    #[must_use]
    pub fn build_search_url(&self, artist: Option<&str>, title: &str) -> String {
        let mut url = format!(
            "{}/api/search?track_name={}",
            self.base_url,
            encode_query_value(title)
        );
        if let Some(a) = artist.filter(|s| !s.trim().is_empty()) {
            url.push_str("&artist_name=");
            url.push_str(&encode_query_value(a));
        }
        url
    }

    /// Builds the beta `GET /api/v2/search` URL.
    #[must_use]
    pub fn build_v2_search_url(&self, artist: Option<&str>, title: &str) -> String {
        let mut url = format!(
            "{}/api/v2/search?track_name={}",
            self.base_url,
            encode_query_value(title)
        );
        if let Some(a) = artist.filter(|s| !s.trim().is_empty()) {
            url.push_str("&artist_name=");
            url.push_str(&encode_query_value(a));
        }
        url
    }

    /// Executes `GET /api/get`.
    pub fn get(
        &self,
        transport: &dyn HttpTransport,
        artist: &str,
        title: &str,
        album: Option<&str>,
        duration_s: Option<f64>,
    ) -> LrclibFetch<LrclibRecord> {
        let url = self.build_get_url(artist, title, album, duration_s);
        match self.call_json::<LrclibRecord>(transport, &url) {
            LrclibFetch::Found(rec) if rec.is_usable() => LrclibFetch::Found(rec),
            LrclibFetch::Found(_) => LrclibFetch::NotFound,
            other => other,
        }
    }

    /// Executes `GET /api/get/{id}`.
    pub fn get_by_id(&self, transport: &dyn HttpTransport, id: u64) -> LrclibFetch<LrclibRecord> {
        let url = self.build_get_by_id_url(id);
        match self.call_json::<LrclibRecord>(transport, &url) {
            LrclibFetch::Found(rec) if rec.is_usable() => LrclibFetch::Found(rec),
            LrclibFetch::Found(_) => LrclibFetch::NotFound,
            other => other,
        }
    }

    /// Executes `GET /api/search` (v1) returning up to 20 candidate records.
    pub fn search(
        &self,
        transport: &dyn HttpTransport,
        artist: Option<&str>,
        title: &str,
    ) -> LrclibFetch<Vec<LrclibRecord>> {
        let url = self.build_search_url(artist, title);
        match self.call_json::<Vec<LrclibRecord>>(transport, &url) {
            LrclibFetch::Found(list) if list.is_empty() => LrclibFetch::NotFound,
            other => other,
        }
    }

    /// Executes beta `GET /api/v2/search`, selects the best scored summary, then fetches
    /// `GET /api/get/{id}`. Automatically falls back to v1 `/api/search` on HTTP `404`/`501`.
    pub fn search_v2_with_fallback(
        &self,
        transport: &dyn HttpTransport,
        artist: Option<&str>,
        title: &str,
        playing_s: Option<f64>,
        speed_variant: SpeedVariant,
        allow_synced_only_if_duration_fits: bool,
    ) -> LrclibFetch<LrclibRecord> {
        let v2_url = self.build_v2_search_url(artist, title);
        let opts = self.request_options();
        let headers = self.build_headers();
        let header_refs: Vec<(&str, &str)> =
            headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        let resp = match transport.get_text(&v2_url, &header_refs, &opts) {
            Ok(r) => r,
            Err(e) => return LrclibFetch::Error(e.into()),
        };
        if resp.status == 404 || resp.status == 501 {
            return match self.search(transport, artist, title) {
                LrclibFetch::Found(records) => {
                    match pick_best_record(
                        &records,
                        artist.unwrap_or(""),
                        title,
                        playing_s,
                        speed_variant,
                        allow_synced_only_if_duration_fits,
                    ) {
                        Some(rec) => LrclibFetch::Found(rec.clone()),
                        None => LrclibFetch::NotFound,
                    }
                }
                LrclibFetch::NotFound => LrclibFetch::NotFound,
                LrclibFetch::RateLimitedOrServer(f) => LrclibFetch::RateLimitedOrServer(f),
                LrclibFetch::Error(e) => LrclibFetch::Error(e),
            };
        }
        if resp.status == 429 || (500..600).contains(&resp.status) {
            return LrclibFetch::RateLimitedOrServer(LrclibHttpFailure {
                status: resp.status,
                retry_after_s: resp.retry_after_s,
            });
        }
        if !(200..300).contains(&resp.status) {
            return LrclibFetch::Error(LyricsError::UnexpectedStatus(resp.status));
        }
        let Ok(summaries) = serde_json::from_str::<Vec<LrclibV2Summary>>(&resp.body) else {
            return LrclibFetch::NotFound;
        };
        let Some(best_id) = pick_best_v2_summary(
            &summaries,
            artist.unwrap_or(""),
            title,
            playing_s,
            speed_variant,
            allow_synced_only_if_duration_fits,
        )
        .map(|s| s.id) else {
            return LrclibFetch::NotFound;
        };
        self.get_by_id(transport, best_id)
    }

    fn request_options(&self) -> HttpRequestOptions {
        HttpRequestOptions {
            timeout: self.timeout,
            max_bytes: MAX_RESPONSE_BYTES,
            ..HttpRequestOptions::default()
        }
    }

    fn build_headers(&self) -> Vec<(&'static str, String)> {
        let mut h = vec![("Accept", "application/json".to_owned())];
        if let Some(id) = &self.app_id {
            h.push(("Lrclib-App-Id", id.clone()));
        }
        h
    }

    /// Calls `url`, retrying `502..=504` once, handling non-JSON edge responses safely.
    fn call_json<T: for<'de> Deserialize<'de>>(
        &self,
        transport: &dyn HttpTransport,
        url: &str,
    ) -> LrclibFetch<T> {
        let opts = self.request_options();
        let headers = self.build_headers();
        let header_refs: Vec<(&str, &str)> =
            headers.iter().map(|(k, v)| (*k, v.as_str())).collect();

        for attempt in 0..2 {
            let resp = match transport.get_text(url, &header_refs, &opts) {
                Ok(r) => r,
                Err(e) => return LrclibFetch::Error(e.into()),
            };
            if resp.status == 404 {
                return LrclibFetch::NotFound;
            }
            if matches!(resp.status, 502..=504) && attempt == 0 {
                continue;
            }
            if resp.status == 429 || (500..600).contains(&resp.status) {
                return LrclibFetch::RateLimitedOrServer(LrclibHttpFailure {
                    status: resp.status,
                    retry_after_s: resp.retry_after_s,
                });
            }
            if !(200..300).contains(&resp.status) {
                return LrclibFetch::Error(LyricsError::UnexpectedStatus(resp.status));
            }
            // Edge throttlers may occasionally return non-JSON bodies with 2xx/error wrappers.
            return match serde_json::from_str::<T>(&resp.body) {
                Ok(parsed) => LrclibFetch::Found(parsed),
                Err(_) => LrclibFetch::NotFound,
            };
        }
        LrclibFetch::NotFound
    }
}

/// Scores and picks the best usable record from `/api/search` results.
///
/// Tie-break prefers smaller duration difference (`|dur - playing_s|`), then album match.
#[must_use]
pub fn pick_best_record<'a>(
    records: &'a [LrclibRecord],
    query_artist: &str,
    query_title: &str,
    playing_s: Option<f64>,
    speed_variant: SpeedVariant,
    allow_synced_only_if_duration_fits: bool,
) -> Option<&'a LrclibRecord> {
    let mut best: Option<((i32, i64), &'a LrclibRecord)> = None;
    for rec in records {
        if !rec.is_usable() {
            continue;
        }
        let cand = CandidateScoreInput {
            title: &rec.track_name,
            artist: &rec.artist_name,
            duration_s: rec.duration,
            has_synced: rec.has_usable_synced(),
            has_word_sync: rec.has_word_sync || rec.lyricsfile.is_some(),
            instrumental: rec.instrumental,
        };
        let Some(score) = score_candidate(
            query_artist,
            query_title,
            playing_s,
            speed_variant,
            allow_synced_only_if_duration_fits,
            &cand,
        ) else {
            continue;
        };
        let neg_diff_ms = match (playing_s, rec.duration) {
            (Some(p), Some(d)) if p.is_finite() && d.is_finite() => {
                -(((d - p).abs() * 1000.0) as i64)
            }
            _ => i64::MIN / 2,
        };
        let key = (score, neg_diff_ms);
        match best {
            Some((best_key, _)) if key <= best_key => {}
            _ => best = Some((key, rec)),
        }
    }
    best.map(|(_, rec)| rec)
}

/// Scores and picks the best usable record with relaxed Official-MV duration slack (`-15..=+210 s`).
#[must_use]
pub fn pick_best_record_mv_relaxed<'a>(
    records: &'a [LrclibRecord],
    query_artist: &str,
    query_title: &str,
    mv_duration_s: f64,
) -> Option<&'a LrclibRecord> {
    let mut best: Option<((i32, i64), &'a LrclibRecord)> = None;
    for rec in records {
        if !rec.is_usable() {
            continue;
        }
        let cand = CandidateScoreInput {
            title: &rec.track_name,
            artist: &rec.artist_name,
            duration_s: rec.duration,
            has_synced: rec.has_usable_synced(),
            has_word_sync: rec.has_word_sync || rec.lyricsfile.is_some(),
            instrumental: rec.instrumental,
        };
        let Some(score) =
            score_candidate_mv_relaxed(query_artist, query_title, mv_duration_s, &cand)
        else {
            continue;
        };
        let neg_diff_ms = rec
            .duration
            .filter(|d| d.is_finite())
            .map_or(i64::MIN / 2, |d| {
                -(((mv_duration_s - d).abs() * 1000.0) as i64)
            });
        let key = (score, neg_diff_ms);
        match best {
            Some((best_key, _)) if key <= best_key => {}
            _ => best = Some((key, rec)),
        }
    }
    best.map(|(_, rec)| rec)
}

/// Scores and picks the best summary from beta `/api/v2/search` results.
#[must_use]
pub fn pick_best_v2_summary<'a>(
    summaries: &'a [LrclibV2Summary],
    query_artist: &str,
    query_title: &str,
    playing_s: Option<f64>,
    speed_variant: SpeedVariant,
    allow_synced_only_if_duration_fits: bool,
) -> Option<&'a LrclibV2Summary> {
    let mut best: Option<((i32, i64), &'a LrclibV2Summary)> = None;
    for s in summaries {
        if !s.instrumental && !s.has_word_sync && !s.has_synced_lyrics && !s.has_plain_lyrics {
            continue;
        }
        let cand = CandidateScoreInput {
            title: &s.track_name,
            artist: &s.artist_name,
            duration_s: s.duration,
            has_synced: s.has_synced_lyrics || s.has_word_sync,
            has_word_sync: s.has_word_sync,
            instrumental: s.instrumental,
        };
        let Some(score) = score_candidate(
            query_artist,
            query_title,
            playing_s,
            speed_variant,
            allow_synced_only_if_duration_fits,
            &cand,
        ) else {
            continue;
        };
        let neg_diff_ms = match (playing_s, s.duration) {
            (Some(p), Some(d)) if p.is_finite() && d.is_finite() => {
                -(((d - p).abs() * 1000.0) as i64)
            }
            _ => i64::MIN / 2,
        };
        let key = (score, neg_diff_ms);
        match best {
            Some((best_key, _)) if key <= best_key => {}
            _ => best = Some((key, s)),
        }
    }
    best.map(|(_, s)| s)
}

fn non_empty_line_count(text: &str) -> usize {
    text.lines().filter(|l| !l.trim().is_empty()).count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use crate::http::{HttpBytesResponse, HttpResponse};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct QueueMock {
        responses: Mutex<VecDeque<(String, HttpResponse)>>,
        seen_urls: Mutex<Vec<String>>,
    }

    impl QueueMock {
        fn new(items: Vec<(&str, u16, &str, Option<u64>)>) -> Self {
            let q = items
                .into_iter()
                .map(|(u, status, body, retry_after_s)| {
                    (
                        u.to_owned(),
                        HttpResponse {
                            status,
                            body: body.to_owned(),
                            retry_after_s,
                        },
                    )
                })
                .collect();
            Self {
                responses: Mutex::new(q),
                seen_urls: Mutex::new(Vec::new()),
            }
        }
    }

    impl HttpTransport for QueueMock {
        fn get_bytes(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            _options: &HttpRequestOptions,
        ) -> Result<HttpBytesResponse, HttpError> {
            let r = self.get_text(url, &[], _options)?;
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
            if let Ok(mut seen) = self.seen_urls.lock() {
                seen.push(url.to_owned());
            }
            let Ok(mut q) = self.responses.lock() else {
                return Err(HttpError::Other("poisoned".to_owned()));
            };
            if let Some((_pat, resp)) = q.pop_front() {
                Ok(resp)
            } else {
                Err(HttpError::Other(format!("unexpected call: {url}")))
            }
        }
    }

    #[test]
    fn retries_502_once_and_handles_429_retry_after() {
        let client = LrclibClient::new(Some("notchi-test".to_owned()));
        let ok_body = r#"{"id":1,"trackName":"Song","artistName":"Art","duration":200,"syncedLyrics":"[00:01.00]a\n[00:02.00]b\n[00:03.00]c\n[00:04.00]d"}"#;
        let mock = QueueMock::new(vec![
            ("", 502, "bad gateway", None),
            ("", 200, ok_body, None),
        ]);
        let res = client.get(&mock, "Art", "Song", Some("Alb"), Some(200.0));
        assert!(matches!(res, LrclibFetch::Found(r) if r.id == 1));

        let mock429 = QueueMock::new(vec![("", 429, "slow down", Some(17))]);
        let r429 = client.get(&mock429, "Art", "Song", None, Some(200.0));
        assert_eq!(
            r429,
            LrclibFetch::RateLimitedOrServer(LrclibHttpFailure {
                status: 429,
                retry_after_s: Some(17),
            })
        );
    }

    #[test]
    fn v2_search_falls_back_to_v1_on_404_and_fetches_winner_id() {
        let client = LrclibClient::new(None);
        let summaries = r#"[
            {"id":10,"trackName":"Song","artistName":"Art","duration":200,"hasPlainLyrics":true,"hasSyncedLyrics":false},
            {"id":20,"trackName":"Song","artistName":"Art","duration":201,"hasSyncedLyrics":true,"hasWordSync":true}
        ]"#;
        let winner = r#"{"id":20,"trackName":"Song","artistName":"Art","duration":201,"syncedLyrics":"[00:01.00]a\n[00:02.00]b\n[00:03.00]c\n[00:04.00]d"}"#;
        let mock_v2 = QueueMock::new(vec![("", 200, summaries, None), ("", 200, winner, None)]);
        let res = client.search_v2_with_fallback(
            &mock_v2,
            Some("Art"),
            "Song",
            Some(200.0),
            SpeedVariant::Normal,
            false,
        );
        assert!(matches!(res, LrclibFetch::Found(r) if r.id == 20));

        let v1_body = format!("[{winner}]");
        let mock_fb = QueueMock::new(vec![
            ("", 404, "not found", None),
            ("", 200, &v1_body, None),
        ]);
        let res_fb = client.search_v2_with_fallback(
            &mock_fb,
            Some("Art"),
            "Song",
            Some(200.0),
            SpeedVariant::Normal,
            false,
        );
        assert!(matches!(res_fb, LrclibFetch::Found(r) if r.id == 20));
    }

    #[test]
    fn non_json_body_and_stub_record_treated_as_not_found() {
        let client = LrclibClient::new(None);
        let mock_html = QueueMock::new(vec![("", 200, "<html>throttle</html>", None)]);
        assert_eq!(
            client.get(&mock_html, "A", "B", None, None),
            LrclibFetch::NotFound
        );

        let stub = r#"{"id":1,"trackName":"S","artistName":"A","duration":180,"syncedLyrics":"[00:01.00]one"}"#;
        let mock_stub = QueueMock::new(vec![("", 200, stub, None)]);
        assert_eq!(
            client.get(&mock_stub, "A", "S", None, Some(180.0)),
            LrclibFetch::NotFound
        );
    }
}
