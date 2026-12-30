//! Shared synchronized lyrics and SMTC media snapshot/command types (ADR-005, ADR-007).

use serde::{Deserialize, Serialize};

use crate::text::Utf16Span;

/// Minimum allowed per-track lyric offset in deciseconds (`-30.0 s`).
pub const TRACK_OFFSET_MIN_DS: i32 = -300;

/// Maximum allowed per-track lyric offset in deciseconds (`+30.0 s`).
pub const TRACK_OFFSET_MAX_DS: i32 = 300;

/// Minimum allowed global lyric offset in deciseconds (`-5.0 s`).
pub const GLOBAL_OFFSET_MIN_DS: i32 = -50;

/// Maximum allowed global lyric offset in deciseconds (`+5.0 s`).
pub const GLOBAL_OFFSET_MAX_DS: i32 = 50;

/// Origin of the active lyrics payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LyricSource {
    /// Served from local disk cache.
    Cache,
    /// Served from `lrclib.net`.
    LrcLib,
    /// Served from opt-in NetEase Cloud Music fallback.
    NetEase,
    /// Served from opt-in YouTube TimedText/JSON3 captions.
    YouTubeCaptions,
    /// Unsynced plain-text lyrics fallback.
    Plain,
    /// No lyrics available.
    #[default]
    None,
}

impl LyricSource {
    /// Returns the short UI source badge label.
    #[must_use]
    pub const fn badge_label(&self) -> &'static str {
        match self {
            Self::Cache => "CACHE",
            Self::LrcLib => "LRCLIB",
            Self::NetEase => "NETEASE",
            Self::YouTubeCaptions => "YT CAPTIONS",
            Self::Plain => "PLAIN",
            Self::None => "NO LYRICS",
        }
    }
}

/// Word-level timing token inside an enhanced LRC/YRC line.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricWord {
    /// Start timestamp in song seconds.
    pub time_s: f64,
    /// Word text slice.
    pub text: String,
}

/// Single parsed lyric line with optional end time and word-sync tokens.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LyricLine {
    /// Line start timestamp in song seconds.
    pub time_s: f64,
    /// Optional explicit line end timestamp in song seconds.
    #[serde(default)]
    pub end_s: Option<f64>,
    /// Full display text for this line.
    pub text: String,
    /// Optional enhanced word-sync entries.
    #[serde(default)]
    pub words: Vec<LyricWord>,
}

/// Source, SponsorBlock, artwork, and offset metadata accompanying a lyrics frame.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LyricsMetadata {
    /// Lyrics origin.
    pub source: LyricSource,
    /// `true` when SponsorBlock shifted timing for an MV intro/skit.
    #[serde(default)]
    pub mv_shifted: bool,
    /// Total SponsorBlock `music_offtopic` duration applied in seconds.
    #[serde(default)]
    pub offtopic_total_s: f64,
    /// `true` when thumbnail aspect ratio matches wide video (`>= 1.25`).
    #[serde(default)]
    pub is_wide_art: bool,
    /// Optional dominant RGB accent extracted from album/MV art.
    #[serde(default)]
    pub art_color_rgb: Option<[u8; 3]>,
    /// Per-track user offset in deciseconds (`+1` = `+0.1 s`, delays lyrics).
    #[serde(default)]
    pub track_offset_ds: i32,
    /// Global user offset in deciseconds (`+1` = `+0.1 s`, delays lyrics).
    #[serde(default)]
    pub global_offset_ds: i32,
}

impl LyricsMetadata {
    /// Returns the combined user offset `(track_offset_ds + global_offset_ds) / 10.0`.
    #[must_use]
    pub fn total_offset_s(&self) -> f64 {
        let sum = self.track_offset_ds.saturating_add(self.global_offset_ds);
        f64::from(sum) / 10.0
    }

    /// Returns `true` when the `MV +Xs` SponsorBlock badge should be visible.
    #[must_use]
    pub fn show_mv_badge(&self) -> bool {
        self.mv_shifted && self.offtopic_total_s.is_finite() && self.offtopic_total_s > 0.0
    }
}

/// Evaluated lyric frame ready for closed-notch and Lyrics-tab rendering.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ActiveLyricFrame {
    /// Active line index in the lyrics list, if any.
    #[serde(default)]
    pub line_index: Option<usize>,
    /// Display text for the current line (or empty during break/none).
    #[serde(default)]
    pub line_text: String,
    /// Optional preview text for the upcoming line.
    #[serde(default)]
    pub next_line_text: Option<String>,
    /// Normalized line progress (`0.0..=1.0`).
    #[serde(default)]
    pub line_progress: f32,
    /// Active word byte range `(start, end)` within `line_text`.
    #[serde(default)]
    pub word_span_utf8: Option<(usize, usize)>,
    /// Active word span in UTF-16 code units for DirectWrite highlighting.
    #[serde(default)]
    pub word_span_utf16: Option<Utf16Span>,
    /// Normalized progress (`0.0..=1.0`) within the active word.
    #[serde(default)]
    pub word_progress: f32,
    /// `true` while browser media is buffering (`playback_rate == 0.0`).
    #[serde(default)]
    pub is_buffering: bool,
    /// `true` during an instrumental gap between lyric lines.
    #[serde(default)]
    pub is_instrumental_break: bool,
    /// Source, SponsorBlock, artwork, and offset metadata.
    #[serde(default)]
    pub metadata: LyricsMetadata,
    /// Next monotonic timestamp (seconds) when frame state changes for idle wakeup.
    #[serde(default)]
    pub next_wakeup_s: Option<f64>,
}

/// Classification of the active media session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    /// Audio track (music player or square artwork).
    Audio,
    /// Video/music-video stream (e.g., wide `16:9` thumbnail).
    Video,
    /// Unknown or unclassified media.
    #[default]
    Unknown,
}

/// Enabled transport controls advertised by SMTC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct MediaControls {
    /// Can resume playback.
    pub can_play: bool,
    /// Can pause playback.
    pub can_pause: bool,
    /// Can skip to next track.
    pub can_next: bool,
    /// Can skip to previous track.
    pub can_prev: bool,
    /// Supports random-access seeking.
    pub can_seek: bool,
}

/// Normalized snapshot of the active OS media session.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct MediaSnapshot {
    /// Stable cache/identity key (excludes album per ADR-005).
    pub track_key: String,
    /// Source AppUserModelID or executable identifier.
    pub app_id: String,
    /// Track title.
    pub title: String,
    /// Track artist.
    pub artist: String,
    /// Optional album name (for display/LRCLIB `album_name` query only).
    #[serde(default)]
    pub album: Option<String>,
    /// Total duration in seconds (`0.0` if unknown).
    #[serde(default)]
    pub duration_s: f64,
    /// Reported playback position in seconds.
    #[serde(default)]
    pub position_s: f64,
    /// Monotonic timestamp (seconds) when `position_s` was sampled.
    #[serde(default)]
    pub position_updated_mono_s: f64,
    /// `true` while SMTC reports active playing state.
    #[serde(default)]
    pub is_playing: bool,
    /// Reported playback rate (`0.0` during Chromium buffering).
    #[serde(default = "default_playback_rate")]
    pub playback_rate: f64,
    /// Media kind classification.
    #[serde(default)]
    pub kind: MediaKind,
    /// Transport capability flags.
    #[serde(default)]
    pub controls: MediaControls,
    /// Decoded thumbnail width in pixels (`0` if absent).
    #[serde(default)]
    pub art_width: u32,
    /// Decoded thumbnail height in pixels (`0` if absent).
    #[serde(default)]
    pub art_height: u32,
    /// Host cache key for decoded thumbnail bytes.
    #[serde(default)]
    pub art_image_key: Option<String>,
    /// Optional 11-char YouTube video ID (only from opt-in resolver/extension).
    #[serde(default)]
    pub video_id: Option<String>,
}

const fn default_playback_rate() -> f64 {
    1.0
}

/// Media transport and lyric-offset commands emitted by UI actions.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaCommand {
    /// Toggle play/pause.
    PlayPause,
    /// Skip to next item.
    Next,
    /// Skip to previous item.
    Prev,
    /// Seek to an explicit media timestamp in seconds.
    SeekSeconds(f64),
    /// Seek to the offset-compensated media position for lyric line `usize`.
    SeekLine(usize),
    /// Increment/decrement the per-track lyric offset in deciseconds (`±1` = `±0.1 s`).
    AdjustTrackOffsetDs(i32),
    /// Increment/decrement the global lyric offset in deciseconds (`±1` = `±0.1 s`).
    AdjustGlobalOffsetDs(i32),
    /// Bring the browser/player tab owning the active media session to foreground.
    FocusBrowser,
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn lyrics_metadata_offset_and_mv_badge_rules() {
        let mut meta = LyricsMetadata {
            source: LyricSource::LrcLib,
            mv_shifted: false,
            offtopic_total_s: 0.0,
            is_wide_art: true,
            art_color_rgb: Some([12, 34, 56]),
            track_offset_ds: 25,
            global_offset_ds: -5,
        };
        assert!((meta.total_offset_s() - 2.0).abs() < 1e-9);
        assert!(!meta.show_mv_badge());

        meta.mv_shifted = true;
        assert!(!meta.show_mv_badge());
        meta.offtopic_total_s = 26.4;
        assert!(meta.show_mv_badge());
        meta.offtopic_total_s = f64::NAN;
        assert!(!meta.show_mv_badge());
    }

    #[test]
    fn lyrics_offset_constants_match_adr_005() {
        assert_eq!(TRACK_OFFSET_MIN_DS, -300);
        assert_eq!(TRACK_OFFSET_MAX_DS, 300);
        assert_eq!(GLOBAL_OFFSET_MIN_DS, -50);
        assert_eq!(GLOBAL_OFFSET_MAX_DS, 50);
    }

    #[test]
    fn lyric_source_badges() {
        assert_eq!(LyricSource::Cache.badge_label(), "CACHE");
        assert_eq!(LyricSource::LrcLib.badge_label(), "LRCLIB");
        assert_eq!(LyricSource::NetEase.badge_label(), "NETEASE");
        assert_eq!(LyricSource::YouTubeCaptions.badge_label(), "YT CAPTIONS");
        assert_eq!(LyricSource::Plain.badge_label(), "PLAIN");
        assert_eq!(LyricSource::None.badge_label(), "NO LYRICS");
    }

    #[test]
    fn active_lyric_frame_and_media_command_roundtrip() {
        let frame = ActiveLyricFrame {
            line_index: Some(4),
            line_text: "Em ơi đừng khóc".to_owned(),
            next_line_text: Some("Bóng tối trước mắt sẽ bắt em đi".to_owned()),
            line_progress: 0.42,
            word_span_utf8: Some((0, 2)),
            word_span_utf16: Some(Utf16Span::new(0, 2)),
            word_progress: 0.75,
            is_buffering: false,
            is_instrumental_break: false,
            metadata: LyricsMetadata {
                source: LyricSource::LrcLib,
                mv_shifted: true,
                offtopic_total_s: 12.5,
                is_wide_art: true,
                art_color_rgb: Some([200, 100, 50]),
                track_offset_ds: 5,
                global_offset_ds: 0,
            },
            next_wakeup_s: Some(98.25),
        };
        let json = serde_json::to_string(&frame).unwrap();
        let back: ActiveLyricFrame = serde_json::from_str(&json).unwrap();
        assert_eq!(frame, back);

        for cmd in [
            MediaCommand::PlayPause,
            MediaCommand::Next,
            MediaCommand::Prev,
            MediaCommand::SeekSeconds(42.5),
            MediaCommand::SeekLine(7),
            MediaCommand::AdjustTrackOffsetDs(-5),
            MediaCommand::AdjustGlobalOffsetDs(1),
            MediaCommand::FocusBrowser,
        ] {
            let s = serde_json::to_string(&cmd).unwrap();
            let c: MediaCommand = serde_json::from_str(&s).unwrap();
            assert_eq!(cmd, c);
        }
    }

    #[test]
    fn media_snapshot_defaults() {
        let snap = MediaSnapshot::default();
        assert_eq!(snap.kind, MediaKind::Unknown);
        assert_eq!(snap.playback_rate, 0.0);
        let parsed: MediaSnapshot =
            serde_json::from_str(r#"{"track_key":"k","app_id":"chrome","title":"t","artist":"a"}"#)
                .unwrap();
        assert_eq!(parsed.playback_rate, 1.0);
        assert!(parsed.video_id.is_none());
    }
}
