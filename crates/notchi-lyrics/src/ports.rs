//! OS-agnostic port traits isolating `notchi-lyrics` from Win32 GSMTC, UIA, and windowing.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use notchi_protocol::lyrics::MediaCommand;

/// Monotonic + wall-clock time source enabling deterministic unit tests (`Send + Sync`).
pub trait LyricsClock: Send + Sync + 'static {
    /// Current monotonic timestamp in seconds.
    fn mono_s(&self) -> f64;
    /// Current Unix epoch timestamp in seconds.
    fn unix_s(&self) -> i64;
    /// Sleeps for `dur` (used for sequential rate-limit pacing).
    fn sleep(&self, dur: Duration);
}

/// Production clock backed by `std::time::{Instant, SystemTime}` and `std::thread::sleep`.
pub struct SystemClock {
    origin: Instant,
}

impl SystemClock {
    /// Captures the monotonic origin at construction.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for SystemClock {
    fn default() -> Self {
        Self::new()
    }
}

impl LyricsClock for SystemClock {
    fn mono_s(&self) -> f64 {
        self.origin.elapsed().as_secs_f64()
    }

    fn unix_s(&self) -> i64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0)
    }

    fn sleep(&self, dur: Duration) {
        if !dur.is_zero() {
            std::thread::sleep(dur);
        }
    }
}

/// Media control sink implemented by the Win32 GSMTC worker (and fakes in tests).
pub trait MediaBackend: Send + Sync + 'static {
    /// Sends a normalized media transport command to the OS session.
    fn send(&self, cmd: MediaCommand);
}

/// Optional YouTube `video_id` hint supplied by an opt-in resolver or post-v1 extension.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VideoIdHint {
    /// Exact video ID from a verified companion extension (post-v1 Native Messaging).
    Extension {
        /// 11-character YouTube video ID.
        video_id: String,
        /// Optional playback position in whole seconds.
        current_time_s: Option<u32>,
    },
    /// Opt-in UIA address bar URL read (default OFF due to EDR/background-tab caveats).
    BrowserAddressBar {
        /// 11-character YouTube video ID.
        video_id: String,
    },
    /// Explicitly confirmed non-YouTube music site (e.g., `open.spotify.com`).
    NonYouTube,
    /// Unknown (default when no resolver is enabled).
    Unknown,
}

impl VideoIdHint {
    /// Extracts the 11-character `video_id` if present and valid.
    #[must_use]
    pub fn video_id(&self) -> Option<&str> {
        match self {
            Self::Extension { video_id, .. } | Self::BrowserAddressBar { video_id } => {
                if crate::sponsorblock::is_valid_video_id(video_id) {
                    Some(video_id.as_str())
                } else {
                    None
                }
            }
            Self::NonYouTube | Self::Unknown => None,
        }
    }
}

/// Optional resolver discovering a YouTube `video_id` without HTML scraping.
pub trait VideoIdResolver: Send + Sync + 'static {
    /// Attempts to resolve a video ID for `(app_id, media_title)`.
    fn resolve(&self, app_id: &str, media_title: &str) -> VideoIdHint;
}

/// Default no-op resolver keeping SponsorBlock and TimedText dormant without opt-in sources.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopVideoIdResolver;

impl VideoIdResolver for NoopVideoIdResolver {
    fn resolve(&self, _app_id: &str, _media_title: &str) -> VideoIdHint {
        VideoIdHint::Unknown
    }
}

/// Platform window-focusing port implemented by Win32 `EnumWindows` + bounded UIA tab activation.
pub trait WindowLocator: Send + Sync + 'static {
    /// Focuses the browser/player window matching `(app_id, media_title)`.
    fn focus_media_window(&self, app_id: &str, media_title: &str) -> bool;
}

/// No-op window locator used in headless tests.
#[derive(Clone, Copy, Debug, Default)]
pub struct NoopWindowLocator;

impl WindowLocator for NoopWindowLocator {
    fn focus_media_window(&self, _app_id: &str, _media_title: &str) -> bool {
        false
    }
}
