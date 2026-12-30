//! Browser/PWA classification, SMTC track filtering, aspect-ratio detection,
//! buffering playback-rate normalization, and window/tab selection helpers.
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/nowplaying.rs` and
//! `core/src/media/lyrics_lookup.rs`, MIT, commit `3a256b68`).

pub use notchi_protocol::text::{
    is_browser_app_id, is_browser_or_pwa_app_id, strip_invisible_format_chars, BROWSER_STEMS,
};

use notchi_protocol::lyrics::MediaKind;

/// Minimum track duration (seconds) worth looking up lyrics for (rejects notification blips).
pub const MIN_SONG_S: f64 = 45.0;

/// Aspect-ratio threshold distinguishing `4:3`/`16:9` MV thumbnails from `1:1` album art.
pub const VIDEO_ART_RATIO: f64 = 1.25;

/// Grace period (seconds) before clearing UI when SMTC reports no active session.
pub const NOTHING_GRACE_S: f64 = 1.5;

/// Grace period (seconds) before clearing UI when a track transiently reports empty title.
pub const UNTITLED_GRACE_S: f64 = 1.5;

/// Delay (seconds) after which missing artwork is treated as absent.
pub const NO_ART_AFTER_S: f64 = 1.5;

/// Maximum sane media length (7 days) filtering livestream `i64::MAX` durations.
pub const MAX_LENGTH_S: f64 = 7.0 * 86_400.0;

/// End-of-track / position comparison tolerance (seconds).
pub const POSITION_TOLERANCE_S: f64 = 0.35;

/// Maximum raw inline SMTC thumbnail byte size accepted (4 MiB per ADR-005).
pub const ART_MAX_BYTES: usize = 4 * 1024 * 1024;

/// Returns `true` when `app_id` identifies a Chromium `_crx_` Progressive Web App.
#[must_use]
pub fn is_pwa_app_id(app_id: &str) -> bool {
    strip_invisible_format_chars(app_id)
        .to_ascii_lowercase()
        .contains("_crx_")
}

/// Returns `true` if `app_id` is a desktop browser (excluding `_crx_` PWAs).
#[must_use]
pub fn is_browser(app_id: &str) -> bool {
    is_browser_app_id(app_id)
}

/// Returns `true` if a track's metadata is worth querying lyrics providers for.
///
/// Rejects empty titles, short notification blips (`0 < duration_s < 45.0`),
/// absurd livestream durations (`> 7 days`), and artist-less titles without a
/// recognized `Artist - Title` / `Artist | Title` separator (e.g. `"(29) WhatsApp"`).
#[must_use]
pub fn worth_lookup(title: &str, artist: &str, duration_s: Option<f64>) -> bool {
    let clean_title = strip_invisible_format_chars(title);
    let clean_title = clean_title.trim();
    if clean_title.is_empty() {
        return false;
    }
    if let Some(d) = duration_s {
        if !d.is_finite() || d < 0.0 || d > MAX_LENGTH_S {
            return false;
        }
        if d > 0.0 && d < MIN_SONG_S {
            return false;
        }
    }
    let clean_artist = strip_invisible_format_chars(artist);
    if !clean_artist.trim().is_empty() {
        return true;
    }
    has_track_separator(clean_title)
}

/// Checks whether a title contains a non-empty `left <sep> right` artist/title split.
#[must_use]
pub fn has_track_separator(title: &str) -> bool {
    for sep in ["|", " - ", " \u{2013} ", " \u{2014} "] {
        if let Some((left, right)) = title.split_once(sep) {
            if !left.trim().is_empty() && !right.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

/// Returns `true` when thumbnail dimensions exceed [`VIDEO_ART_RATIO`] (`width / height >= 1.25`).
#[must_use]
pub fn is_wide_art(width: u32, height: u32) -> bool {
    width > 0 && height > 0 && (f64::from(width) / f64::from(height)) >= VIDEO_ART_RATIO
}

/// Classifies media as `Video` or `Audio` using SMTC's flag and thumbnail aspect ratio.
///
/// Chromium always reports `Music` even for YouTube videos, so inspecting thumbnail
/// aspect ratio (`>= 1.25`) is mandatory.
#[must_use]
pub fn media_kind(reported_video: bool, art_dims: Option<(u32, u32)>) -> MediaKind {
    if reported_video {
        return MediaKind::Video;
    }
    match art_dims {
        Some((w, h)) if is_wide_art(w, h) => MediaKind::Video,
        Some((w, h)) if w > 0 && h > 0 => MediaKind::Audio,
        _ => MediaKind::Unknown,
    }
}

/// Normalizes SMTC's reported playback rate.
///
/// Chromium browsers and `_crx_` PWAs report `0.0` during genuine buffering stalls,
/// so `0.0` is preserved for them (freezing karaoke/timeline). Native desktop players
/// sometimes report `0.0` to mean "unspecified", which is normalized to `1.0`.
#[must_use]
pub fn playback_rate(reported: f64, app_id: &str) -> f64 {
    if !reported.is_finite() || reported < 0.0 {
        return 1.0;
    }
    if reported == 0.0 {
        if is_browser_or_pwa_app_id(app_id) {
            0.0
        } else {
            1.0
        }
    } else {
        reported
    }
}

/// Builds the canonical track identity key excluding `album` (ADR-005).
///
/// YouTube Music often emits `AlbumTitle` slightly after `Title` and `Artist`;
/// omitting `album` avoids duplicate lyrics lookups and thumbnail re-decodes.
#[must_use]
pub fn make_track_key(title: &str, artist: &str) -> String {
    let t = strip_invisible_format_chars(title);
    let a = strip_invisible_format_chars(artist);
    format!("{}\u{01}{}", t.trim(), a.trim())
}

/// Recognized streaming site inferred from a browser window title.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MediaSite {
    /// YouTube Music (`music.youtube.com` / `"YouTube Music"`).
    YouTubeMusic,
    /// YouTube (`youtube.com` / `"- YouTube"`).
    YouTube,
    /// Spotify Web Player.
    Spotify,
    /// SoundCloud.
    SoundCloud,
    /// Unrecognized site.
    Unknown,
}

/// Infers the media site from a browser window title after stripping invisible format chars
/// (handles Edge's `"Microsoft\u{200b} Edge"`).
#[must_use]
pub fn site_from_window_title(window_title: &str) -> MediaSite {
    let clean = strip_invisible_format_chars(window_title).to_ascii_lowercase();
    if clean.contains("youtube music") {
        MediaSite::YouTubeMusic
    } else if clean.contains("youtube") {
        MediaSite::YouTube
    } else if clean.contains("spotify") {
        MediaSite::Spotify
    } else if clean.contains("soundcloud") {
        MediaSite::SoundCloud
    } else {
        MediaSite::Unknown
    }
}

/// Descriptor for an open top-level window enumerated by the Win32 shell adapter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowCandidate {
    /// Opaque native handle (e.g. `HWND as u64`).
    pub hwnd: u64,
    /// Owning process ID.
    pub pid: u32,
    /// Process executable name or AppUserModelID if known.
    pub app_id: String,
    /// Window title text.
    pub title: String,
    /// `true` if `DWMWA_CLOAKED != 0` (virtual desktop / hidden UWP).
    pub is_cloaked: bool,
    /// `true` if `WS_EX_TOPMOST` picture-in-picture overlay (deprioritized).
    pub is_topmost_pip: bool,
}

/// Selects the best window to focus for the active media session (e.g. YouTube tab).
///
/// Prefers:
/// 1. Exact `app_id` / `_crx_` match (never conflates a PWA with its parent browser).
/// 2. Uncloaked, non-PiP windows over cloaked/topmost PiP windows.
/// 3. Direct media title substring match over site-name match over any matching app window.
#[must_use]
pub fn pick_window<'a>(
    windows: &'a [WindowCandidate],
    app_id: &str,
    media_title: &str,
) -> Option<&'a WindowCandidate> {
    if windows.is_empty() {
        return None;
    }
    let target_app = strip_invisible_format_chars(app_id)
        .trim()
        .to_ascii_lowercase();
    let target_app_stem = target_app
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(target_app.as_str());
    let target_app_stem = target_app_stem
        .strip_suffix(".exe")
        .unwrap_or(target_app_stem);
    let target_is_pwa = target_app_stem.contains("_crx_");
    let target_title = strip_invisible_format_chars(media_title)
        .trim()
        .to_lowercase();

    let mut best: Option<(i32, &'a WindowCandidate)> = None;
    for win in windows {
        let win_app = strip_invisible_format_chars(&win.app_id)
            .trim()
            .to_ascii_lowercase();
        let win_app_stem = win_app
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(win_app.as_str());
        let win_app_stem = win_app_stem.strip_suffix(".exe").unwrap_or(win_app_stem);
        let win_is_pwa = win_app_stem.contains("_crx_");
        let win_title_clean = strip_invisible_format_chars(&win.title);
        let win_title_lower = win_title_clean.to_lowercase();

        let exact_app = !target_app_stem.is_empty() && win_app_stem == target_app_stem;
        let same_browser_family = !target_is_pwa
            && !win_is_pwa
            && is_browser_app_id(target_app_stem)
            && is_browser_app_id(win_app_stem)
            && browser_family_matches(target_app_stem, win_app_stem);
        if !exact_app && !same_browser_family {
            continue;
        }
        // Prevent a PWA session from matching the parent browser window and vice versa.
        if target_is_pwa != win_is_pwa {
            continue;
        }

        let mut score: i32 = 0;
        if exact_app {
            score += 100;
        } else {
            score += 40;
        }
        if !target_title.is_empty() && win_title_lower.contains(&target_title) {
            score += 80;
        } else if !target_title.is_empty() {
            let folded_target = notchi_protocol::text::fold_vietnamese_ascii(&target_title);
            let folded_win = notchi_protocol::text::fold_vietnamese_ascii(&win_title_lower);
            if !folded_target.is_empty() && folded_win.contains(&folded_target) {
                score += 65;
            }
        }
        match site_from_window_title(&win_title_clean) {
            MediaSite::YouTubeMusic | MediaSite::YouTube => score += 25,
            MediaSite::Spotify | MediaSite::SoundCloud => score += 15,
            MediaSite::Unknown => {}
        }
        if win.is_cloaked {
            score -= 20;
        }
        if win.is_topmost_pip {
            score -= 15;
        }

        match best {
            Some((best_score, _)) if score <= best_score => {}
            _ => best = Some((score, win)),
        }
    }
    best.map(|(_, w)| w)
}

fn browser_family_matches(a: &str, b: &str) -> bool {
    BROWSER_STEMS
        .iter()
        .any(|stem| a.contains(stem) && b.contains(stem))
        || (a.contains("msedge") && b.contains("microsoftedge"))
        || (a.contains("microsoftedge") && b.contains("msedge"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worth_lookup_filters_blips_and_allows_split_titles() {
        assert!(!worth_lookup("", "Artist", Some(180.0)));
        assert!(!worth_lookup("(29) WhatsApp", "", Some(10.0)));
        assert!(!worth_lookup("(29) WhatsApp", "", None));
        assert!(!worth_lookup("Short chime", "App", Some(44.9)));
        assert!(!worth_lookup("Bad", "App", Some(f64::NAN)));
        assert!(!worth_lookup("Livestream", "Ch", Some(MAX_LENGTH_S + 1.0)));

        assert!(worth_lookup("Queen - Bohemian Rhapsody", "", None));
        assert!(worth_lookup("Song | Artist", "", Some(200.0)));
        assert!(worth_lookup("Blinding Lights", "The Weeknd", Some(200.0)));
        assert!(worth_lookup("Unknown Dur", "Artist", Some(0.0)));
        assert!(worth_lookup("Exact 45", "Artist", Some(45.0)));
    }

    #[test]
    fn wide_art_and_media_kind_classification() {
        assert!(is_wide_art(150, 83));
        assert!(is_wide_art(110, 62));
        assert!(is_wide_art(160, 90));
        assert!(is_wide_art(400, 300)); // 4:3
        assert!(!is_wide_art(300, 300)); // 1:1
        assert!(!is_wide_art(200, 250));
        assert!(!is_wide_art(0, 100));

        assert_eq!(media_kind(false, Some((160, 90))), MediaKind::Video);
        assert_eq!(media_kind(false, Some((300, 300))), MediaKind::Audio);
        assert_eq!(media_kind(true, Some((300, 300))), MediaKind::Video);
        assert_eq!(media_kind(false, None), MediaKind::Unknown);
    }

    #[test]
    fn playback_rate_preserves_zero_only_for_browsers_and_pwas() {
        assert_eq!(playback_rate(0.0, "Chrome"), 0.0);
        assert_eq!(playback_rate(0.0, "msedge.exe"), 0.0);
        assert_eq!(
            playback_rate(0.0, "Chrome._crx_cinhimbnkkaeohfgghhklpknlkffjgod"),
            0.0
        );
        assert_eq!(playback_rate(0.0, "Spotify.exe"), 1.0);
        assert_eq!(playback_rate(1.25, "Spotify.exe"), 1.25);
        assert_eq!(playback_rate(-1.0, "Chrome"), 1.0);
        assert_eq!(playback_rate(f64::NAN, "Chrome"), 1.0);
    }

    #[test]
    fn track_key_excludes_album_and_strips_zwsp() {
        let a = make_track_key("Lạc\u{200b} Trôi", "Sơn Tùng M-TP");
        let b = make_track_key(" Lạc Trôi ", " Sơn Tùng M-TP ");
        assert_eq!(a, b);
    }

    #[test]
    fn pick_window_handles_edge_zwsp_pip_cloaked_and_pwa_isolation() {
        let windows = vec![
            WindowCandidate {
                hwnd: 1,
                pid: 100,
                app_id: "msedge.exe".to_owned(),
                title: "Docs - Microsoft\u{200b} Edge".to_owned(),
                is_cloaked: false,
                is_topmost_pip: false,
            },
            WindowCandidate {
                hwnd: 2,
                pid: 100,
                app_id: "msedge.exe".to_owned(),
                title: "HÃY TRAO CHO ANH - YouTube - Microsoft\u{200b} Edge".to_owned(),
                is_cloaked: false,
                is_topmost_pip: true,
            },
            WindowCandidate {
                hwnd: 3,
                pid: 100,
                app_id: "msedge.exe".to_owned(),
                title: "HÃY TRAO CHO ANH - YouTube - Microsoft\u{200b} Edge".to_owned(),
                is_cloaked: false,
                is_topmost_pip: false,
            },
            WindowCandidate {
                hwnd: 4,
                pid: 200,
                app_id: "Chrome._crx_ytmusic".to_owned(),
                title: "YouTube Music".to_owned(),
                is_cloaked: false,
                is_topmost_pip: false,
            },
        ];
        let picked = pick_window(&windows, "MSEdge", "HÃY TRAO CHO ANH");
        assert_eq!(picked.map(|w| w.hwnd), Some(3));

        let pwa = pick_window(&windows, "Chrome._crx_ytmusic", "Song");
        assert_eq!(pwa.map(|w| w.hwnd), Some(4));

        // PWA must not fall back to regular browser window.
        let missing_pwa = pick_window(&windows, "Chrome._crx_other", "HÃY TRAO CHO ANH");
        assert_eq!(missing_pwa, None);
    }
}
