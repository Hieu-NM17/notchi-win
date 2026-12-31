//! Experimental opt-in YouTube TimedText (`fmt=json3`) caption parser (DEFAULT `false`).
//!
//! Strict anti-bypass rules (ADR-005):
//! - Requires an explicit, valid 11-character `video_id`.
//! - Single `GET` to `https://www.youtube.com/api/timedtext?v={video_id}&lang={lang}&fmt=json3`.
//! - **Zero redirects** (`RedirectPolicy::Forbid`), zero cookies, zero `tlang=`,
//!   zero HTML scraping, and zero PO-token / CAPTCHA bypass attempts.

use std::time::Duration;

use notchi_protocol::lyrics::{LyricLine, LyricWord};
use serde::Deserialize;

use crate::error::HttpError;
use crate::http::{HttpRequestOptions, HttpTransport, RedirectPolicy, MAX_RESPONSE_BYTES};
use crate::lrc::ParsedLyrics;
use crate::lrclib::encode_query_value;
use crate::normalize::MIN_LINES;
use crate::sponsorblock::is_valid_video_id;

/// YouTube TimedText endpoint base URL.
pub const TIMEDTEXT_BASE: &str = "https://www.youtube.com/api/timedtext";

/// Request timeout for experimental TimedText lookup (3s per ADR-005).
pub const TIMEDTEXT_TIMEOUT: Duration = Duration::from_secs(3);

/// Circuit-breaker trip duration when YouTube returns 403/429/empty/HTML/redirect (15 min).
pub const TIMEDTEXT_GATE_BACKOFF_S: u64 = 900;

/// Outcome of a single-shot TimedText request.
#[derive(Clone, Debug, PartialEq)]
pub enum TimedTextFetch {
    /// Usable caption lines parsed cleanly.
    Found(ParsedLyrics),
    /// No captions available or non-usable stub.
    NotFound,
    /// Endpoint gated/throttled (403, 429, empty 200 body, HTML/CAPTCHA, or redirect).
    /// Callers MUST open the TimedText circuit breaker without retrying.
    Gated {
        /// Optional `Retry-After` seconds.
        retry_after_s: Option<u64>,
    },
}

#[derive(Deserialize)]
struct Json3Doc {
    #[serde(default)]
    events: Vec<Json3Event>,
}

#[derive(Deserialize)]
struct Json3Event {
    #[serde(default, rename = "tStartMs")]
    t_start_ms: Option<f64>,
    #[serde(default, rename = "dDurationMs")]
    d_duration_ms: Option<f64>,
    #[serde(default)]
    segs: Vec<Json3Seg>,
}

#[derive(Deserialize)]
struct Json3Seg {
    #[serde(default)]
    utf8: String,
    #[serde(default, rename = "tOffsetMs")]
    t_offset_ms: Option<f64>,
}

/// Builds the single-shot TimedText URL (never sets `tlang=`).
#[must_use]
pub fn build_timedtext_url(video_id: &str, lang: &str) -> Option<String> {
    build_timedtext_url_with_kind(video_id, lang, None)
}

/// Builds a TimedText URL with an optional `kind` (e.g. `Some("asr")` for auto captions).
#[must_use]
pub fn build_timedtext_url_with_kind(
    video_id: &str,
    lang: &str,
    kind: Option<&str>,
) -> Option<String> {
    if !is_valid_video_id(video_id) {
        return None;
    }
    let clean_lang = lang.trim();
    if clean_lang.is_empty()
        || clean_lang.len() > 16
        || !clean_lang
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return None;
    }
    let mut url = format!(
        "{TIMEDTEXT_BASE}?v={}&lang={}&fmt=json3",
        encode_query_value(video_id),
        encode_query_value(clean_lang)
    );
    if let Some(k) = kind.map(str::trim).filter(|k| !k.is_empty()) {
        if k.len() <= 16 && k.bytes().all(|b| b.is_ascii_alphanumeric()) {
            url.push_str("&kind=");
            url.push_str(&encode_query_value(k));
        }
    }
    Some(url)
}

/// Parses a YouTube `fmt=json3` caption payload into [`ParsedLyrics`], dropping
/// non-lyric cues such as `[Music]`, `[Applause]`, and `[Cheering]`.
#[must_use]
pub fn parse_json3_captions(body: &str) -> Option<ParsedLyrics> {
    let doc: Json3Doc = serde_json::from_str(body).ok()?;
    let mut lines: Vec<LyricLine> = Vec::new();
    for ev in doc.events {
        let Some(start_ms) = ev.t_start_ms.filter(|v| v.is_finite() && *v >= 0.0) else {
            continue;
        };
        if ev.segs.is_empty() {
            continue;
        }
        let mut text = String::new();
        let mut words: Vec<LyricWord> = Vec::new();
        for seg in ev.segs {
            let chunk = seg.utf8.replace('\n', " ");
            if chunk.is_empty() {
                continue;
            }
            let offset_ms = seg
                .t_offset_ms
                .filter(|v| v.is_finite() && *v >= 0.0)
                .unwrap_or(0.0);
            text.push_str(&chunk);
            if !chunk.trim().is_empty() {
                words.push(LyricWord {
                    time_s: (start_ms + offset_ms) / 1000.0,
                    text: chunk,
                });
            }
        }
        let trimmed = text.trim();
        if trimmed.is_empty() || is_caption_sound_cue(trimmed) {
            continue;
        }
        let end_s = ev
            .d_duration_ms
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| (start_ms + d) / 1000.0);
        let has_multi_word_offsets = words.len() > 1
            && words
                .windows(2)
                .any(|w| (w[1].time_s - w[0].time_s).abs() > 0.01);
        lines.push(LyricLine {
            time_s: start_ms / 1000.0,
            end_s,
            text: trimmed.to_owned(),
            words: if has_multi_word_offsets {
                words
            } else {
                Vec::new()
            },
        });
    }
    if lines.len() < MIN_LINES {
        return None;
    }
    lines.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    let has_word_sync = lines.iter().any(|l| !l.words.is_empty());
    Some(ParsedLyrics {
        lines,
        has_word_sync,
        is_synced: true,
        ..ParsedLyrics::default()
    })
}

fn is_caption_sound_cue(text: &str) -> bool {
    let lower = text.trim().to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "[music]"
            | "[applause]"
            | "[cheering]"
            | "[laughter]"
            | "[singing]"
            | "[instrumental]"
            | "(music)"
            | "(applause)"
            | "♪"
            | "♫"
            | "♪♪"
    ) || (lower.starts_with('[')
        && lower.ends_with(']')
        && lower.len() <= 24
        && lower.contains("music"))
}

/// Performs a single-shot zero-redirect TimedText fetch for an explicit valid `video_id`.
pub fn fetch_timedtext_json3(
    transport: &dyn HttpTransport,
    video_id: &str,
    lang: &str,
) -> TimedTextFetch {
    fetch_timedtext_json3_with_kind(transport, video_id, lang, None)
}

/// Performs a single-shot zero-redirect TimedText fetch supporting optional `kind=asr`.
pub fn fetch_timedtext_json3_with_kind(
    transport: &dyn HttpTransport,
    video_id: &str,
    lang: &str,
    kind: Option<&str>,
) -> TimedTextFetch {
    let Some(url) = build_timedtext_url_with_kind(video_id, lang, kind) else {
        return TimedTextFetch::NotFound;
    };
    let opts = HttpRequestOptions {
        timeout: TIMEDTEXT_TIMEOUT,
        max_bytes: MAX_RESPONSE_BYTES,
        redirects: RedirectPolicy::Forbid,
        truncate_on_max_bytes: false,
    };
    let resp = match transport.get_text(&url, &[("Accept", "application/json")], &opts) {
        Ok(r) => r,
        Err(HttpError::RedirectBlocked(_)) => {
            return TimedTextFetch::Gated {
                retry_after_s: None,
            };
        }
        Err(_) => return TimedTextFetch::NotFound,
    };
    if matches!(resp.status, 403 | 429) {
        return TimedTextFetch::Gated {
            retry_after_s: resp.retry_after_s,
        };
    }
    if resp.status == 404 {
        return TimedTextFetch::NotFound;
    }
    if !(200..300).contains(&resp.status) {
        return TimedTextFetch::Gated {
            retry_after_s: resp.retry_after_s,
        };
    }
    let trimmed = resp.body.trim();
    // Empty 200 body (PO-token gated) or HTML consent/CAPTCHA page => silently degrade & trip breaker.
    if trimmed.is_empty() || trimmed.starts_with('<') {
        return TimedTextFetch::Gated {
            retry_after_s: resp.retry_after_s,
        };
    }
    match parse_json3_captions(trimmed) {
        Some(parsed) => TimedTextFetch::Found(parsed),
        None => TimedTextFetch::NotFound,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::{HttpBytesResponse, HttpResponse};

    struct MockTt {
        expect_forbid: bool,
        result: Result<HttpResponse, HttpError>,
    }

    impl HttpTransport for MockTt {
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
            options: &HttpRequestOptions,
        ) -> Result<HttpResponse, HttpError> {
            if self.expect_forbid {
                assert_eq!(options.redirects, RedirectPolicy::Forbid);
            }
            assert!(!url.contains("tlang="));
            self.result.clone()
        }
    }

    #[test]
    fn parses_json3_and_filters_music_cues() {
        let json3 = r#"{"events":[
            {"tStartMs":1000,"dDurationMs":2000,"segs":[{"utf8":"[Music]"}]},
            {"tStartMs":3000,"dDurationMs":2000,"segs":[{"utf8":"Hello ","tOffsetMs":0},{"utf8":"world","tOffsetMs":450}]},
            {"tStartMs":6000,"dDurationMs":2000,"segs":[{"utf8":"Second line"}]},
            {"tStartMs":9000,"dDurationMs":2000,"segs":[{"utf8":"Third line"}]},
            {"tStartMs":12000,"dDurationMs":2000,"segs":[{"utf8":"Fourth line"}]},
            {"tStartMs":15000,"dDurationMs":2000,"segs":[{"utf8":"[Applause]"}]}
        ]}"#;
        let mock = MockTt {
            expect_forbid: true,
            result: Ok(HttpResponse {
                status: 200,
                body: json3.to_owned(),
                retry_after_s: None,
            }),
        };
        let res = fetch_timedtext_json3(&mock, "dQw4w9WgXcQ", "en");
        assert!(matches!(res, TimedTextFetch::Found(_)));
        if let TimedTextFetch::Found(p) = res {
            assert_eq!(p.lines.len(), 4);
            assert!(p.has_word_sync);
            assert_eq!(p.lines[0].text, "Hello world");
            assert_eq!(p.lines[0].words.len(), 2);
        }
    }

    #[test]
    fn degrades_gracefully_on_redirect_empty_html_429_and_bad_video_id() {
        let bad_vid = MockTt {
            expect_forbid: false,
            result: Err(HttpError::Other("must not be called".to_owned())),
        };
        assert_eq!(
            fetch_timedtext_json3(&bad_vid, "", "en"),
            TimedTextFetch::NotFound
        );

        let redir = MockTt {
            expect_forbid: true,
            result: Err(HttpError::RedirectBlocked("302".to_owned())),
        };
        assert_eq!(
            fetch_timedtext_json3(&redir, "dQw4w9WgXcQ", "en"),
            TimedTextFetch::Gated {
                retry_after_s: None
            }
        );

        let empty_200 = MockTt {
            expect_forbid: true,
            result: Ok(HttpResponse {
                status: 200,
                body: String::new(),
                retry_after_s: None,
            }),
        };
        assert!(matches!(
            fetch_timedtext_json3(&empty_200, "dQw4w9WgXcQ", "en"),
            TimedTextFetch::Gated { .. }
        ));

        let html = MockTt {
            expect_forbid: true,
            result: Ok(HttpResponse {
                status: 200,
                body: "<html>verify</html>".to_owned(),
                retry_after_s: None,
            }),
        };
        assert!(matches!(
            fetch_timedtext_json3(&html, "dQw4w9WgXcQ", "en"),
            TimedTextFetch::Gated { .. }
        ));

        let limited = MockTt {
            expect_forbid: true,
            result: Ok(HttpResponse {
                status: 429,
                body: String::new(),
                retry_after_s: Some(300),
            }),
        };
        assert_eq!(
            fetch_timedtext_json3(&limited, "dQw4w9WgXcQ", "en"),
            TimedTextFetch::Gated {
                retry_after_s: Some(300)
            }
        );
    }
}
