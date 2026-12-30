//! Opt-in NetEase Cloud Music fallback client (DEFAULT `false` per ADR-005).
//!
//! Uses `/api/search/get` (never `/api/search/get/web`, which returns encrypted hex when
//! `abroad: true`) and `/api/song/lyric?id={id}&lv=1&tv=1&yv=1` with `Referer: https://music.163.com/`.
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/netease.rs`, MIT, commit `3a256b68`).

use std::time::Duration;

use serde::Deserialize;

use crate::error::LyricsError;
use crate::http::{HttpRequestOptions, HttpTransport, MAX_RESPONSE_BYTES};
use crate::lrc::{merge_translation_lrc, parse_lrc, parse_yrc, ParsedLyrics};
use crate::lrclib::encode_query_value;
use crate::normalize::{score_candidate, CandidateScoreInput, SpeedVariant, MIN_LINES};

/// NetEase HTTPS base URL.
pub const NETEASE_BASE: &str = "https://music.163.com";

/// Per-request timeout for NetEase fallback (4s per ADR-005).
pub const NETEASE_TIMEOUT: Duration = Duration::from_secs(4);

const NETEASE_REFERER: &str = "https://music.163.com/";

/// Parsed lyrics payload returned by NetEase.
#[derive(Clone, Debug, PartialEq)]
pub struct NetEaseResult {
    /// Matched NetEase song ID.
    pub song_id: u64,
    /// Matched song title.
    pub title: String,
    /// Matched primary artist(s).
    pub artist: String,
    /// Duration in seconds.
    pub duration_s: Option<f64>,
    /// Raw YRC text if returned.
    pub raw_yrc: Option<String>,
    /// Raw LRC text if returned.
    pub raw_lrc: Option<String>,
    /// Parsed lyrics (YRC preferred over LRC; bilingual `tlyric` merged within `±0.25s`).
    pub parsed: ParsedLyrics,
}

#[derive(Deserialize)]
struct SearchResponse {
    #[serde(default)]
    result: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct SearchResultObj {
    #[serde(default)]
    songs: Vec<SearchSong>,
}

#[derive(Deserialize)]
struct SearchSong {
    id: u64,
    name: String,
    #[serde(default)]
    artists: Vec<SearchArtist>,
    #[serde(default)]
    duration: f64, // milliseconds
}

#[derive(Deserialize)]
struct SearchArtist {
    #[serde(default)]
    name: String,
}

#[derive(Deserialize)]
struct LyricResponse {
    #[serde(default)]
    lrc: Option<LyricBlob>,
    #[serde(default)]
    tlyric: Option<LyricBlob>,
    #[serde(default)]
    yrc: Option<LyricBlob>,
}

#[derive(Deserialize)]
struct LyricBlob {
    #[serde(default)]
    lyric: Option<String>,
}

/// Searches NetEase and fetches YRC/LRC + `tlyric` for the best scored candidate.
///
/// Callers MUST verify `config.netease_enabled == true` before invoking this function.
pub fn fetch_netease_lyrics(
    transport: &dyn HttpTransport,
    artist: &str,
    title: &str,
    playing_s: Option<f64>,
    speed_variant: SpeedVariant,
) -> Result<Option<NetEaseResult>, LyricsError> {
    let query = if artist.trim().is_empty() {
        title.trim().to_owned()
    } else {
        format!("{} {}", artist.trim(), title.trim())
    };
    if query.is_empty() {
        return Ok(None);
    }
    let search_url = format!(
        "{NETEASE_BASE}/api/search/get?type=1&limit=8&s={}",
        encode_query_value(&query)
    );
    let opts = HttpRequestOptions {
        timeout: NETEASE_TIMEOUT,
        max_bytes: MAX_RESPONSE_BYTES,
        ..HttpRequestOptions::default()
    };
    let headers = [("Referer", NETEASE_REFERER), ("Accept", "application/json")];

    let search_resp = transport.get_text(&search_url, &headers, &opts)?;
    if !(200..300).contains(&search_resp.status) {
        return Err(LyricsError::UnexpectedStatus(search_resp.status));
    }
    let Ok(wrapper) = serde_json::from_str::<SearchResponse>(&search_resp.body) else {
        return Ok(None);
    };
    let Some(result_val) = wrapper.result else {
        return Ok(None);
    };
    // Reject encrypted hex strings returned when regional endpoints obfuscate results.
    if result_val.is_string() {
        return Ok(None);
    }
    let Ok(result_obj) = serde_json::from_value::<SearchResultObj>(result_val) else {
        return Ok(None);
    };

    let mut best: Option<(i32, &SearchSong, String, Option<f64>)> = None;
    for song in &result_obj.songs {
        let artists_joined = song
            .artists
            .iter()
            .map(|a| a.name.trim())
            .filter(|n| !n.is_empty())
            .collect::<Vec<_>>()
            .join(", ");
        let dur_s = if song.duration.is_finite() && song.duration > 0.0 {
            Some(song.duration / 1000.0)
        } else {
            None
        };
        let cand = CandidateScoreInput {
            title: &song.name,
            artist: &artists_joined,
            duration_s: dur_s,
            has_synced: true,
            has_word_sync: false,
            instrumental: false,
        };
        if let Some(score) = score_candidate(artist, title, playing_s, speed_variant, false, &cand)
        {
            match best {
                Some((best_score, _, _, _)) if score <= best_score => {}
                _ => best = Some((score, song, artists_joined, dur_s)),
            }
        }
    }

    let Some((_, winner, winner_artist, winner_dur)) = best else {
        return Ok(None);
    };

    let lyric_url = format!(
        "{NETEASE_BASE}/api/song/lyric?id={}&lv=1&tv=1&yv=1",
        winner.id
    );
    let lyric_resp = transport.get_text(&lyric_url, &headers, &opts)?;
    if !(200..300).contains(&lyric_resp.status) {
        return Err(LyricsError::UnexpectedStatus(lyric_resp.status));
    }
    let Ok(lyric_json) = serde_json::from_str::<LyricResponse>(&lyric_resp.body) else {
        return Ok(None);
    };

    let raw_yrc = lyric_json
        .yrc
        .and_then(|b| b.lyric)
        .filter(|s| !s.trim().is_empty());
    let raw_lrc = lyric_json
        .lrc
        .and_then(|b| b.lyric)
        .filter(|s| !s.trim().is_empty());
    let raw_tlyric = lyric_json
        .tlyric
        .and_then(|b| b.lyric)
        .filter(|s| !s.trim().is_empty());

    let mut parsed = if let Some(ref yrc) = raw_yrc {
        parse_yrc(yrc).unwrap_or_default()
    } else {
        ParsedLyrics::default()
    };
    if parsed.lines.len() < MIN_LINES {
        if let Some(ref lrc) = raw_lrc {
            parsed = parse_lrc(lrc).unwrap_or_default();
        }
    }
    if parsed.lines.len() < MIN_LINES {
        return Ok(None);
    }
    if let Some(ref tl) = raw_tlyric {
        merge_translation_lrc(&mut parsed.lines, tl);
    }

    Ok(Some(NetEaseResult {
        song_id: winner.id,
        title: winner.name.clone(),
        artist: winner_artist,
        duration_s: winner_dur,
        raw_yrc,
        raw_lrc,
        parsed,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::HttpError;
    use crate::http::{HttpBytesResponse, HttpResponse};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    struct SeqMock(Mutex<VecDeque<HttpResponse>>);

    impl HttpTransport for SeqMock {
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
            headers: &[(&str, &str)],
            _options: &HttpRequestOptions,
        ) -> Result<HttpResponse, HttpError> {
            assert!(!url.contains("/web"));
            assert!(headers
                .iter()
                .any(|(k, v)| *k == "Referer" && *v == NETEASE_REFERER));
            self.0
                .lock()
                .ok()
                .and_then(|mut q| q.pop_front())
                .ok_or_else(|| HttpError::Other("empty queue".to_owned()))
        }
    }

    #[test]
    fn rejects_encrypted_hex_result_string() {
        let mock = SeqMock(Mutex::new(VecDeque::from([HttpResponse {
            status: 200,
            body: r#"{"result":"deadbeefcafebabe"}"#.to_owned(),
            retry_after_s: None,
        }])));
        assert_eq!(
            fetch_netease_lyrics(&mock, "Art", "Song", Some(200.0), SpeedVariant::Normal),
            Ok(None)
        );
    }

    #[test]
    fn parses_yrc_and_merges_tlyric() {
        let search_body = r#"{"result":{"songs":[{"id":42,"name":"Song","artists":[{"name":"Art"}],"duration":200000}]}}"#;
        let lyric_body = r#"{
            "yrc":{"lyric":"[1000,1500](1000,500,0)Hello (1500,500,0)world\n[3000,1500](3000,500,0)Line (3500,500,0)two\n[5000,1500](5000,500,0)Line (5500,500,0)three\n[7000,1500](7000,500,0)Line (7500,500,0)four"},
            "tlyric":{"lyric":"[00:01.05]Xin chào thế giới"}
        }"#;
        let mock = SeqMock(Mutex::new(VecDeque::from([
            HttpResponse {
                status: 200,
                body: search_body.to_owned(),
                retry_after_s: None,
            },
            HttpResponse {
                status: 200,
                body: lyric_body.to_owned(),
                retry_after_s: None,
            },
        ])));
        let res = fetch_netease_lyrics(&mock, "Art", "Song", Some(200.0), SpeedVariant::Normal)
            .ok()
            .flatten();
        assert!(res.is_some());
        if let Some(ne) = res {
            assert_eq!(ne.song_id, 42);
            assert!(ne.parsed.has_word_sync);
            assert!(ne.parsed.lines[0].text.contains("Xin chào thế giới"));
        }
    }
}
