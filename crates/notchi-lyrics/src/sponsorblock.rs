//! SponsorBlock k-anonymous `music_offtopic` segment resolver and MV offset math.
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/sponsorblock.rs`, MIT, commit `3a256b68`),
//! using `sha2::Sha256` directly instead of hand-rolled hashing.

use std::time::Duration;

use serde::Deserialize;
use sha2::Digest;

use crate::error::LyricsError;
use crate::http::{HttpRequestOptions, HttpTransport, MAX_RESPONSE_BYTES};

/// SponsorBlock read-only skipSegments API base URL (never sends skip-count POSTs).
pub const SPONSORBLOCK_API_BASE: &str = "https://sponsor.ajay.app/api/skipSegments";

/// Minimum non-music segment duration kept (seconds).
pub const MIN_SEGMENT_S: f64 = 1.0;

/// Maximum gap between adjacent segments merged into one interval (seconds).
pub const MERGE_GAP_S: f64 = 0.05;

/// Boundary tolerance when mapping studio timestamps past a segment (seconds).
pub const BOUNDARY_EPS_S: f64 = 0.05;

/// Default request timeout for SponsorBlock lookups (seconds).
pub const SPONSORBLOCK_TIMEOUT: Duration = Duration::from_secs(3);

/// Validates a YouTube 11-character `video_id` (`[A-Za-z0-9_-]{11}`).
pub fn is_valid_video_id(video_id: &str) -> bool {
    video_id.len() == 11
        && video_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Computes the lowercase 4-hex-character SHA-256 prefix for k-anonymous SponsorBlock lookups.
pub fn sha256_prefix4(video_id: &str) -> String {
    let digest = sha2::Sha256::digest(video_id.as_bytes());
    format!("{:02x}{:02x}", digest[0], digest[1])
}

/// Builds the exact RFC-3986-clean SponsorBlock query URL (`?category=music_offtopic`).
pub fn build_skip_segments_url(video_id: &str) -> Option<String> {
    if !is_valid_video_id(video_id) {
        return None;
    }
    let prefix = sha256_prefix4(video_id);
    Some(format!(
        "{SPONSORBLOCK_API_BASE}/{prefix}?category=music_offtopic"
    ))
}

#[derive(Deserialize)]
struct SbVideoEntry {
    #[serde(rename = "videoID")]
    video_id: String,
    #[serde(default)]
    segments: Vec<SbSegment>,
}

#[derive(Deserialize)]
struct SbSegment {
    #[serde(default)]
    segment: Vec<f64>,
    #[serde(default)]
    category: String,
    #[serde(default)]
    votes: i64,
    #[serde(default, rename = "actionType")]
    action_type: String,
}

/// Parses a SponsorBlock JSON response, filtering strictly to `video_id`,
/// `category == "music_offtopic"`, `votes >= 0`, and `actionType` empty or `"skip"`.
pub fn parse_offtopic_segments(json: &str, video_id: &str) -> Vec<(f64, f64)> {
    let Ok(entries) = serde_json::from_str::<Vec<SbVideoEntry>>(json) else {
        return Vec::new();
    };
    let mut raw: Vec<(f64, f64)> = Vec::new();
    for entry in entries {
        if entry.video_id != video_id {
            continue;
        }
        for seg in entry.segments {
            if seg.category != "music_offtopic" || seg.votes < 0 {
                continue;
            }
            if !seg.action_type.is_empty() && seg.action_type != "skip" {
                continue;
            }
            if seg.segment.len() < 2 {
                continue;
            }
            let start = seg.segment[0];
            let end = seg.segment[1];
            if !start.is_finite() || !end.is_finite() || start < 0.0 || end <= start {
                continue;
            }
            raw.push((start, end));
        }
    }
    merge_segments(raw)
}

/// Sorts, coalesces overlapping/adjacent (`<= 0.05s`) segments, and drops segments `< 1.0s`.
pub fn merge_segments(mut segments: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    segments.retain(|&(s, e)| s.is_finite() && e.is_finite() && s >= 0.0 && e > s);
    segments.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.total_cmp(&b.1)));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (s, e) in segments {
        if let Some(last) = merged.last_mut() {
            if s <= last.1 + MERGE_GAP_S {
                if e > last.1 {
                    last.1 = e;
                }
                continue;
            }
        }
        merged.push((s, e));
    }
    merged.retain(|&(s, e)| e - s >= MIN_SEGMENT_S);
    merged
}

/// Total duration (seconds) of all non-music segments.
pub fn total_offtopic_s(segments: &[(f64, f64)]) -> f64 {
    segments.iter().map(|&(s, e)| (e - s).max(0.0)).sum()
}

/// Leading MV intro duration (seconds) if a segment begins near `t = 0.0`.
pub fn intro_offset_s(segments: &[(f64, f64)]) -> f64 {
    match segments.first() {
        Some(&(s, e)) if s <= 1.0 && e > s => e,
        _ => 0.0,
    }
}

/// Monotonic forward map from studio timestamp `studio_s` onto MV playback time.
///
/// Matches ADR-005 / RFC-03 §4.1: `t_{i+1} = t_i + (e_i - s_i)` whenever `t_i >= s_i - 0.05`.
pub fn shift_timestamp(studio_s: f64, segments: &[(f64, f64)]) -> f64 {
    if !studio_s.is_finite() || studio_s < 0.0 || segments.is_empty() {
        return studio_s;
    }
    let mut t = studio_s;
    for &(s, e) in segments {
        if e <= s || !s.is_finite() || !e.is_finite() {
            continue;
        }
        if t >= s - BOUNDARY_EPS_S {
            t += e - s;
        } else {
            break;
        }
    }
    t
}

/// Returns `true` if `line_times` already appear to be timed to the music video itself,
/// guarding against double-shifting MV-timed LRCLIB records.
///
/// Checks:
/// 1. Record duration matches MV duration within `±4.0s` (when both are known), AND
/// 2. If there is an intro segment starting near `0`, first lyric starts `>= intro_end - 1.5s`, AND
/// 3. No mid-song skit `>= 4.0s` contains `>= 2` lyric lines strictly inside `[s+1.5, e-1.5]`.
pub fn lyrics_look_mv_timed(
    record_duration_s: Option<f64>,
    mv_duration_s: Option<f64>,
    line_times_s: &[f64],
    segments: &[(f64, f64)],
) -> bool {
    if segments.is_empty() || line_times_s.is_empty() {
        return false;
    }
    if let (Some(rec_d), Some(mv_d)) = (record_duration_s, mv_duration_s) {
        if rec_d.is_finite() && mv_d.is_finite() && (rec_d - mv_d).abs() > 4.0 {
            return false;
        }
    } else {
        return false;
    }
    let first_t = line_times_s[0];
    let intro_end = intro_offset_s(segments);
    if intro_end > 0.0 && first_t < intro_end - 1.5 {
        return false;
    }
    for &(s, e) in segments {
        if s > 1.0 && e - s >= 4.0 {
            let inside = line_times_s
                .iter()
                .filter(|&&t| t >= s + 1.5 && t <= e - 1.5)
                .count();
            if inside >= 2 {
                return false;
            }
        }
    }
    true
}

/// Determines whether SponsorBlock `segments` should shift a lyric record.
pub fn should_apply_offtopic_to_lyrics(
    already_shifted: bool,
    record_duration_s: Option<f64>,
    mv_duration_s: Option<f64>,
    line_times_s: &[f64],
    segments: &[(f64, f64)],
) -> bool {
    if already_shifted || segments.is_empty() || line_times_s.is_empty() {
        return false;
    }
    !lyrics_look_mv_timed(record_duration_s, mv_duration_s, line_times_s, segments)
}

/// Fetches SponsorBlock `music_offtopic` segments using only the 4-hex SHA-256 prefix.
///
/// Dormant (returns `Ok(vec![])` with zero HTTP calls) when `video_id` is empty or invalid.
pub fn fetch_offtopic_segments(
    transport: &dyn HttpTransport,
    video_id: &str,
    timeout: Duration,
) -> Result<Vec<(f64, f64)>, LyricsError> {
    let Some(url) = build_skip_segments_url(video_id) else {
        return Ok(Vec::new());
    };
    let opts = HttpRequestOptions {
        timeout,
        max_bytes: MAX_RESPONSE_BYTES,
        ..HttpRequestOptions::default()
    };
    let resp = transport.get_text(&url, &[], &opts)?;
    if resp.status == 404 {
        return Ok(Vec::new());
    }
    if !(200..300).contains(&resp.status) {
        return Err(LyricsError::UnexpectedStatus(resp.status));
    }
    Ok(parse_offtopic_segments(&resp.body, video_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use crate::http::{HttpBytesResponse, HttpResponse};

    struct MockSb {
        expected_url: String,
        status: u16,
        body: String,
    }

    impl HttpTransport for MockSb {
        fn get_bytes(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            _options: &HttpRequestOptions,
        ) -> Result<HttpBytesResponse, HttpError> {
            assert_eq!(url, self.expected_url);
            Ok(HttpBytesResponse {
                status: self.status,
                bytes: self.body.as_bytes().to_vec(),
                retry_after_s: None,
            })
        }

        fn get_text(
            &self,
            url: &str,
            _headers: &[(&str, &str)],
            _options: &HttpRequestOptions,
        ) -> Result<HttpResponse, HttpError> {
            assert_eq!(url, self.expected_url);
            Ok(HttpResponse {
                status: self.status,
                body: self.body.clone(),
                retry_after_s: None,
            })
        }
    }

    #[test]
    fn url_uses_4_hex_sha256_prefix_and_exact_category_param() {
        let vid = "dQw4w9WgXcQ";
        assert!(is_valid_video_id(vid));
        assert!(!is_valid_video_id("too_short"));
        assert!(!is_valid_video_id("bad!char123"));
        let url = build_skip_segments_url(vid).unwrap_or_default();
        let prefix = sha256_prefix4(vid);
        assert_eq!(prefix.len(), 4);
        assert_eq!(
            url,
            format!("https://sponsor.ajay.app/api/skipSegments/{prefix}?category=music_offtopic")
        );
        assert!(!url.contains('['));
        assert!(!url.contains(vid));
    }

    #[test]
    fn parses_filters_and_merges_segments() {
        let json = r#"[
            {"videoID":"otherVideo1","segments":[{"segment":[0,50],"category":"music_offtopic","votes":5,"actionType":"skip"}]},
            {"videoID":"IcrbM1l_BoI","segments":[
                {"segment":[0.0,10.0],"category":"sponsor","votes":99,"actionType":"skip"},
                {"segment":[10.0,15.0],"category":"music_offtopic","votes":-1,"actionType":"skip"},
                {"segment":[20.0,20.5],"category":"music_offtopic","votes":2,"actionType":"skip"},
                {"segment":[197.363,205.0],"category":"music_offtopic","votes":3,"actionType":"skip"},
                {"segment":[205.04,209.247],"category":"music_offtopic","votes":1,"actionType":""},
                {"segment":[246.353,272.461],"category":"music_offtopic","votes":0,"actionType":"mute"}
            ]}
        ]"#;
        let segs = parse_offtopic_segments(json, "IcrbM1l_BoI");
        assert_eq!(segs, vec![(197.363, 209.247)]);
        assert!((total_offtopic_s(&segs) - 11.884).abs() < 1e-6);
    }

    #[test]
    fn shift_timestamp_handles_intro_and_mid_skit() {
        let segs = vec![(0.0, 26.44), (100.0, 115.0)];
        assert!((shift_timestamp(0.0, &segs) - 26.44).abs() < 1e-6);
        assert!((shift_timestamp(10.0, &segs) - 36.44).abs() < 1e-6);
        // 73.56 + 26.44 = 100.0 -> crosses second segment (+15.0) => 115.0
        assert!((shift_timestamp(73.56, &segs) - 115.0).abs() < 1e-6);
        // Strictly before mid-skit: 60.0 + 26.44 = 86.44 < 100.0
        assert!((shift_timestamp(60.0, &segs) - 86.44).abs() < 1e-6);
    }

    #[test]
    fn double_shift_guard_detects_mv_timed_and_studio_timed() {
        let blinding_lights = vec![(0.0, 23.09)];
        assert!(lyrics_look_mv_timed(
            Some(263.0),
            Some(263.0),
            &[35.99, 40.0],
            &blinding_lights
        ));
        assert!(!should_apply_offtopic_to_lyrics(
            false,
            Some(263.0),
            Some(263.0),
            &[35.99, 40.0],
            &blinding_lights
        ));

        // Sugar: LRCLIB mislabeled with MV duration 301s, yet first lyric is 7.74s < 26.44s!
        let sugar = vec![(0.0, 26.44)];
        assert!(!lyrics_look_mv_timed(
            Some(301.0),
            Some(301.0),
            &[7.74, 12.0],
            &sugar
        ));
        assert!(should_apply_offtopic_to_lyrics(
            false,
            Some(301.0),
            Some(301.0),
            &[7.74, 12.0],
            &sugar
        ));
        // Idempotent guard: already_shifted blocks second shift.
        assert!(!should_apply_offtopic_to_lyrics(
            true,
            Some(301.0),
            Some(301.0),
            &[7.74, 12.0],
            &sugar
        ));

        // Mid-song skit with lyrics falling inside => studio-timed, shift needed.
        let mid = vec![(50.0, 70.0)];
        assert!(!lyrics_look_mv_timed(
            Some(220.0),
            Some(220.0),
            &[10.0, 55.0, 62.0],
            &mid
        ));
    }

    #[test]
    fn fetch_is_dormant_without_valid_video_id_and_handles_404() {
        struct PanicTransport;
        impl HttpTransport for PanicTransport {
            fn get_bytes(
                &self,
                _url: &str,
                _headers: &[(&str, &str)],
                _options: &HttpRequestOptions,
            ) -> Result<HttpBytesResponse, HttpError> {
                Err(HttpError::Other("should not be called".to_owned()))
            }
        }
        assert_eq!(
            fetch_offtopic_segments(&PanicTransport, "", SPONSORBLOCK_TIMEOUT),
            Ok(vec![])
        );
        assert_eq!(
            fetch_offtopic_segments(&PanicTransport, "bad", SPONSORBLOCK_TIMEOUT),
            Ok(vec![])
        );

        let vid = "IcrbM1l_BoI";
        let mock = MockSb {
            expected_url: build_skip_segments_url(vid).unwrap_or_default(),
            status: 404,
            body: "Not Found".to_owned(),
        };
        assert_eq!(
            fetch_offtopic_segments(&mock, vid, SPONSORBLOCK_TIMEOUT),
            Ok(vec![])
        );
    }
}
