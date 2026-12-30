//! High-precision 60fps playback timeline extrapolation, ZOH exponential drift filter,
//! buffering stall freeze, `PendingSeek` guard, unified `i32` decisecond offset math,
//! and `ActiveLyricFrame` evaluation with UTF-8 + UTF-16 (`DWRITE_TEXT_RANGE`) word spans.
//!
//! Adapted from `toolbykien/NotchNeik` (`core/src/media/timeline.rs` and
//! `app/src/pages/lyrics.rs`, MIT, commit `3a256b68`).

use notchi_protocol::lyrics::{
    ActiveLyricFrame, LyricLine, LyricsMetadata, GLOBAL_OFFSET_MAX_DS, GLOBAL_OFFSET_MIN_DS,
    TRACK_OFFSET_MAX_DS, TRACK_OFFSET_MIN_DS,
};
use notchi_protocol::text::utf8_range_to_utf16_span;

use crate::nowplaying::{
    is_browser_or_pwa_app_id, playback_rate, MAX_LENGTH_S, POSITION_TOLERANCE_S,
};

/// Default ZOH exponential drift-correction time constant (seconds, ADR-005 / RFC-03 §5.1).
pub const DRIFT_TAU_S: f64 = 0.6;

/// Default seek/jump snap threshold (seconds, RFC-03 §5.1).
///
/// Using `1.0 s` prevents alternating `±0.3 s` player jitter (e.g. Apple Music Windows)
/// from snapping backward while snapping immediately on real seeks and track changes.
/// End-of-track tolerance uses [`POSITION_TOLERANCE_S`] (`0.35 s`).
pub const DRIFT_SNAP_S: f64 = 1.0;

/// Maximum forward frame `dt` before treating the update as a discontinuity snap (seconds).
pub const MAX_FILTER_DT_S: f64 = 0.5;

/// Duration (seconds) a pending seek suppresses stale pre-seek SMTC position reports.
pub const PENDING_SEEK_CONFIRM_S: f64 = 3.0;

/// Tolerance (seconds) within which an SMTC report confirms a pending seek landed.
pub const PENDING_SEEK_TOLERANCE_S: f64 = 1.5;

/// Small epsilon (1 ns) absorbing IEEE-754 round-trip undershoot on click-to-seek identity.
pub const SEEK_EPS_S: f64 = 1e-9;

/// Raw playback timeline snapshot from SMTC.
#[derive(Clone, Debug, PartialEq)]
pub struct Timeline {
    /// Reported position in seconds at `sampled_at_s`.
    pub position_s: f64,
    /// Total duration in seconds (`0.0` if unknown).
    pub duration_s: f64,
    /// Monotonic timestamp (seconds) when `position_s` was sampled.
    pub sampled_at_s: f64,
    /// `true` while OS media session reports playing.
    pub playing: bool,
    /// Raw playback rate reported by SMTC.
    pub reported_rate: f64,
    /// Source AppUserModelID or executable identifier.
    pub app_id: String,
}

impl Timeline {
    /// Normalized effective playback rate (preserving `0.0` strictly for browsers/PWAs).
    #[must_use]
    pub fn effective_rate(&self) -> f64 {
        playback_rate(self.reported_rate, &self.app_id)
    }

    /// Returns `true` when playing on a browser/PWA and `playback_rate == 0.0` (buffering stall).
    #[must_use]
    pub fn is_buffering(&self) -> bool {
        self.playing && is_browser_or_pwa_app_id(&self.app_id) && self.effective_rate() == 0.0
    }

    /// Preserves a previously known valid duration when browsers like Zen/Firefox briefly
    /// report `0.0` duration mid-track.
    #[must_use]
    pub fn or_length_of(&self, previous_duration_s: f64) -> Self {
        let mut next = self.clone();
        if (!next.duration_s.is_finite() || next.duration_s <= 0.0)
            && previous_duration_s.is_finite()
            && previous_duration_s > 0.0
        {
            next.duration_s = previous_duration_s;
        }
        next
    }

    /// Extrapolates raw playback position at monotonic time `now_mono_s`.
    #[must_use]
    pub fn position_at(&self, now_mono_s: f64) -> f64 {
        let base = if self.position_s.is_finite() && self.position_s > 0.0 {
            self.position_s
        } else {
            0.0
        };
        let max_dur = if self.duration_s.is_finite() && self.duration_s > 0.0 {
            self.duration_s.min(MAX_LENGTH_S)
        } else {
            MAX_LENGTH_S
        };
        if !self.playing || !now_mono_s.is_finite() || !self.sampled_at_s.is_finite() {
            return base.clamp(0.0, max_dur);
        }
        let elapsed = (now_mono_s - self.sampled_at_s).max(0.0);
        let rate = self.effective_rate();
        (base + elapsed * rate).clamp(0.0, max_dur)
    }

    /// Returns `true` if playback is effectively at the end of the track.
    #[must_use]
    pub fn is_near_end(&self, now_mono_s: f64) -> bool {
        if !self.duration_s.is_finite() || self.duration_s <= 0.0 {
            return false;
        }
        self.position_at(now_mono_s) >= self.duration_s - POSITION_TOLERANCE_S
    }
}

/// Suppresses stale pre-seek SMTC position reports for up to `3.0 s` after a user seek.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PendingSeek {
    /// Target media playback position in seconds.
    pub target_s: f64,
    /// Monotonic time when the seek command was issued.
    pub issued_at_s: f64,
}

impl PendingSeek {
    /// Creates a new pending seek guard.
    #[must_use]
    pub const fn new(target_s: f64, issued_at_s: f64) -> Self {
        Self {
            target_s,
            issued_at_s,
        }
    }

    /// Checks whether an incoming SMTC report should still be suppressed.
    ///
    /// Returns `true` while still awaiting confirmation; returns `false` once confirmed
    /// within [`PENDING_SEEK_TOLERANCE_S`] or after [`PENDING_SEEK_CONFIRM_S`] expires.
    #[must_use]
    pub fn suppresses(&self, reported_pos_s: f64, now_mono_s: f64) -> bool {
        if !now_mono_s.is_finite() || now_mono_s - self.issued_at_s >= PENDING_SEEK_CONFIRM_S {
            return false;
        }
        if !reported_pos_s.is_finite() {
            return true;
        }
        (reported_pos_s - self.target_s).abs() > PENDING_SEEK_TOLERANCE_S
    }
}

/// Frame-rate-invariant monotonic exponential drift-correction filter.
#[derive(Clone, Debug)]
pub struct LyricClock {
    tau_s: f64,
    snap_threshold_s: f64,
    last_mono_s: Option<f64>,
    filtered_s: f64,
}

impl LyricClock {
    /// Creates a clock with ADR-005 defaults (`tau = 0.6s`, `snap = 1.0s`).
    #[must_use]
    pub const fn new() -> Self {
        Self::with_params(DRIFT_TAU_S, DRIFT_SNAP_S)
    }

    /// Creates a clock with custom time constant and snap threshold.
    #[must_use]
    pub const fn with_params(tau_s: f64, snap_threshold_s: f64) -> Self {
        Self {
            tau_s,
            snap_threshold_s,
            last_mono_s: None,
            filtered_s: 0.0,
        }
    }

    /// Resets the clock to an explicit song/media position (e.g. after track change or click-seek).
    pub fn reset_to(&mut self, position_s: f64, now_mono_s: f64) {
        self.filtered_s = if position_s.is_finite() && position_s >= 0.0 {
            position_s
        } else {
            0.0
        };
        self.last_mono_s = if now_mono_s.is_finite() {
            Some(now_mono_s)
        } else {
            None
        };
    }

    /// Clears state completely.
    pub fn clear(&mut self) {
        self.last_mono_s = None;
        self.filtered_s = 0.0;
    }

    /// Advances the filter at `now_mono_s` toward raw extrapolated position `raw_pos_s`.
    ///
    /// Exact zero-order-hold gain `1 - e^{-dt / tau}` guarantees mathematical invariance
    /// across 30/60/120 Hz refresh rates and monotonic non-decreasing playback output.
    pub fn advance(&mut self, raw_pos_s: f64, now_mono_s: f64, playing: bool, rate: f64) -> f64 {
        if !raw_pos_s.is_finite() || !now_mono_s.is_finite() {
            return self.filtered_s;
        }
        let Some(prev_mono) = self.last_mono_s else {
            self.last_mono_s = Some(now_mono_s);
            self.filtered_s = raw_pos_s.max(0.0);
            return self.filtered_s;
        };
        let dt = now_mono_s - prev_mono;
        self.last_mono_s = Some(now_mono_s);

        if !playing || dt < 0.0 || dt > MAX_FILTER_DT_S {
            self.filtered_s = raw_pos_s.max(0.0);
            return self.filtered_s;
        }
        let eff_rate = if rate.is_finite() && rate >= 0.0 {
            rate
        } else {
            1.0
        };
        // Buffering freeze: hold exact timestamp while browser reports rate == 0.0.
        if eff_rate == 0.0 {
            return self.filtered_s;
        }

        let predicted = self.filtered_s + eff_rate * dt;
        let err = raw_pos_s - predicted;
        if err.abs() > self.snap_threshold_s {
            self.filtered_s = raw_pos_s.max(0.0);
        } else {
            let alpha = 1.0 - (-dt / self.tau_s.max(1e-4)).exp();
            self.filtered_s = (predicted + err * alpha).max(self.filtered_s);
        }
        self.filtered_s
    }

    /// Returns the last filtered playback position in seconds.
    #[must_use]
    pub const fn position_s(&self) -> f64 {
        self.filtered_s
    }
}

impl Default for LyricClock {
    fn default() -> Self {
        Self::new()
    }
}

/// Unified 60fps playback timeline + lyrics frame evaluator.
///
/// ## Sign Convention (ADR-005)
/// Positive offsets **delay** lyrics display:
///
/// `effective_song_s = media_pos_s - total_offset_s - unshifted_sb_offset_s`
///
/// where `total_offset_s = (global_offset_ds + track_offset_ds) as f64 * 0.1`.
/// When SponsorBlock shifts are already baked into `lines[i].time_s` (`mv_shifted == true`),
/// `unshifted_sb_offset_s` MUST be `0.0` (enforced automatically by [`Self::set_lyrics`])
/// so an MV intro is never subtracted twice.
///
/// Clicking lyric line `i` uses the exact algebraic inverse:
///
/// `seek_target_for_line(i) = (lines[i].time_s + total_offset_s + unshifted_sb_offset_s).clamp(0.0, duration_s)`
#[derive(Clone, Debug)]
pub struct PlaybackTimeline {
    timeline: Option<Timeline>,
    clock: LyricClock,
    pending_seek: Option<PendingSeek>,
    lines: Vec<LyricLine>,
    metadata: LyricsMetadata,
    unshifted_sb_offset_s: f64,
}

impl PlaybackTimeline {
    /// Creates an empty playback timeline with ADR-005 defaults.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            timeline: None,
            clock: LyricClock::new(),
            pending_seek: None,
            lines: Vec::new(),
            metadata: LyricsMetadata {
                source: notchi_protocol::lyrics::LyricSource::None,
                mv_shifted: false,
                offtopic_total_s: 0.0,
                is_wide_art: false,
                art_color_rgb: None,
                track_offset_ds: 0,
                global_offset_ds: 0,
            },
            unshifted_sb_offset_s: 0.0,
        }
    }

    /// Creates a playback timeline with custom `LyricClock` smoothing parameters.
    #[must_use]
    pub const fn with_clock_params(tau_s: f64, snap_threshold_s: f64) -> Self {
        let mut s = Self::new();
        s.clock = LyricClock::with_params(tau_s, snap_threshold_s);
        s
    }

    /// Updates the OS timeline snapshot, honoring any active `PendingSeek` guard
    /// and preserving previous valid duration on transient empty values.
    pub fn update_timeline(&mut self, incoming: Timeline, now_mono_s: f64) {
        let prev_dur = self.timeline.as_ref().map_or(0.0, |t| t.duration_s);
        let merged = incoming.or_length_of(prev_dur);
        if let Some(pending) = self.pending_seek {
            if pending.suppresses(merged.position_s, now_mono_s) {
                // Keep target position until player catches up or 3s guard expires.
                if let Some(existing) = self.timeline.as_mut() {
                    existing.playing = merged.playing;
                    existing.reported_rate = merged.reported_rate;
                    existing.duration_s = merged.duration_s;
                    existing.app_id = merged.app_id;
                }
                return;
            }
            self.pending_seek = None;
        }
        self.timeline = Some(merged);
    }

    /// Replaces the active lyrics lines and metadata.
    ///
    /// Automatically zeros `unshifted_sb_offset_s` when `metadata.mv_shifted == true`
    /// to prevent double-shifting.
    pub fn set_lyrics(&mut self, lines: Vec<LyricLine>, metadata: LyricsMetadata) {
        self.lines = lines;
        self.unshifted_sb_offset_s = if metadata.mv_shifted {
            0.0
        } else {
            self.unshifted_sb_offset_s
        };
        self.metadata = metadata;
    }

    /// Sets an explicit unshifted SponsorBlock intro offset (only allowed when `!metadata.mv_shifted`).
    pub fn set_unshifted_sb_offset_s(&mut self, offset_s: f64) {
        if self.metadata.mv_shifted || !offset_s.is_finite() || offset_s <= 0.0 {
            self.unshifted_sb_offset_s = 0.0;
        } else {
            self.unshifted_sb_offset_s = offset_s;
        }
    }

    /// Clears the active timeline and lyrics.
    pub fn clear(&mut self) {
        self.timeline = None;
        self.clock.clear();
        self.pending_seek = None;
        self.lines.clear();
        self.unshifted_sb_offset_s = 0.0;
    }

    /// Updates per-track offset in deciseconds (clamped to `[-300, +300]`).
    pub fn set_track_offset_ds(&mut self, offset_ds: i32) {
        self.metadata.track_offset_ds = offset_ds.clamp(TRACK_OFFSET_MIN_DS, TRACK_OFFSET_MAX_DS);
    }

    /// Updates global offset in deciseconds (clamped to `[-50, +50]`).
    pub fn set_global_offset_ds(&mut self, offset_ds: i32) {
        self.metadata.global_offset_ds =
            offset_ds.clamp(GLOBAL_OFFSET_MIN_DS, GLOBAL_OFFSET_MAX_DS);
    }

    /// Total active offset in seconds (`global + track + unshifted_sb`).
    #[must_use]
    pub fn total_offset_s(&self) -> f64 {
        self.metadata.total_offset_s() + self.unshifted_sb_offset_s
    }

    /// Returns the loaded lyric lines.
    #[must_use]
    pub fn lines(&self) -> &[LyricLine] {
        &self.lines
    }

    /// Returns the current lyrics metadata.
    #[must_use]
    pub fn metadata(&self) -> &LyricsMetadata {
        &self.metadata
    }

    /// Returns the exact offset-compensated media seek timestamp for lyric line `idx`.
    ///
    /// Exact inverse of `effective_song_s`: seeking media to the returned position
    /// activates line `idx` on the next evaluated frame.
    #[must_use]
    pub fn seek_target_for_line(&self, idx: usize) -> Option<f64> {
        let line = self.lines.get(idx)?;
        let max_dur = self
            .timeline
            .as_ref()
            .map(|t| t.duration_s)
            .filter(|d| d.is_finite() && *d > 0.0)
            .unwrap_or(MAX_LENGTH_S);
        let raw_target = line.time_s + self.total_offset_s();
        Some(raw_target.clamp(0.0, max_dur))
    }

    /// Records a user click-to-seek for line `idx`, resets `LyricClock` to the exact target,
    /// arms `PendingSeek` for `3.0 s`, and returns the media position to pass to `MediaBackend`.
    pub fn initiate_seek_line(&mut self, idx: usize, now_mono_s: f64) -> Option<f64> {
        let target_s = self.seek_target_for_line(idx)?;
        self.clock.reset_to(target_s, now_mono_s);
        self.pending_seek = Some(PendingSeek::new(target_s, now_mono_s));
        if let Some(tl) = self.timeline.as_mut() {
            tl.position_s = target_s;
            tl.sampled_at_s = now_mono_s;
        }
        Some(target_s)
    }

    /// Evaluates the synchronized [`ActiveLyricFrame`] at monotonic time `now_mono_s`.
    pub fn evaluate(&mut self, now_mono_s: f64) -> ActiveLyricFrame {
        let Some(ref tl) = self.timeline else {
            return ActiveLyricFrame {
                metadata: self.metadata.clone(),
                ..ActiveLyricFrame::default()
            };
        };

        let is_buffering = tl.is_buffering();
        let eff_rate = tl.effective_rate();
        let raw_pos = tl.position_at(now_mono_s);
        let media_pos_s = self
            .clock
            .advance(raw_pos, now_mono_s, tl.playing, eff_rate);
        let total_off = self.total_offset_s();
        // Keep unclamped effective_song_s so +Xs intro offset keeps line_index = None until lyrics begin.
        let effective_song_s = media_pos_s - total_off;

        if self.lines.is_empty() {
            return ActiveLyricFrame {
                is_buffering,
                metadata: self.metadata.clone(),
                ..ActiveLyricFrame::default()
            };
        }

        // O(log L) lookup of active line whose start time <= effective_song_s (+1ns IEEE-754 guard).
        let after = self
            .lines
            .partition_point(|l| l.time_s <= effective_song_s + SEEK_EPS_S);
        let (
            line_index,
            line_text,
            next_line_text,
            line_progress,
            is_break,
            word_span_utf8,
            word_span_utf16,
            word_progress,
            next_change_song_s,
        ) = if after == 0 {
            let first = &self.lines[0];
            let preview = non_empty_preview(&self.lines, 0);
            (
                None,
                String::new(),
                preview,
                0.0_f32,
                first.time_s > effective_song_s && first.time_s > 0.0,
                None,
                None,
                0.0_f32,
                Some(first.time_s),
            )
        } else {
            let idx = after - 1;
            let line = &self.lines[idx];
            let end_s = line
                .end_s
                .or_else(|| self.lines.get(idx + 1).map(|n| n.time_s))
                .unwrap_or(line.time_s + 4.0);
            let dur = (end_s - line.time_s).max(0.0);
            let line_prog = if dur > 0.0 {
                ((effective_song_s - line.time_s) / dur).clamp(0.0, 1.0) as f32
            } else {
                1.0
            };
            let is_break = line.text.trim().is_empty();
            let next_text = non_empty_preview(&self.lines, idx + 1);
            let (wu8, wu16, wprog) = if is_break || line.words.is_empty() {
                (None, None, 0.0_f32)
            } else {
                eval_active_word(line, end_s, effective_song_s)
            };
            let next_t = self.lines.get(idx + 1).map(|n| n.time_s);
            (
                Some(idx),
                line.text.clone(),
                next_text,
                line_prog,
                is_break,
                wu8,
                wu16,
                wprog,
                next_t,
            )
        };

        let next_wakeup_s = if !tl.playing || is_buffering || eff_rate <= 0.0 {
            None
        } else {
            next_change_song_s.map(|target_song_s| {
                let delta_media_s = ((target_song_s + total_off) - media_pos_s).max(0.0);
                now_mono_s + delta_media_s / eff_rate
            })
        };

        ActiveLyricFrame {
            line_index,
            line_text,
            next_line_text,
            line_progress,
            word_span_utf8,
            word_span_utf16,
            word_progress,
            is_buffering,
            is_instrumental_break: is_break,
            metadata: self.metadata.clone(),
            next_wakeup_s,
        }
    }
}

impl Default for PlaybackTimeline {
    fn default() -> Self {
        Self::new()
    }
}

fn non_empty_preview(lines: &[LyricLine], start_idx: usize) -> Option<String> {
    lines
        .get(start_idx..)?
        .iter()
        .find(|l| !l.text.trim().is_empty())
        .map(|l| l.text.clone())
}

fn eval_active_word(
    line: &LyricLine,
    line_end_s: f64,
    effective_song_s: f64,
) -> (
    Option<(usize, usize)>,
    Option<notchi_protocol::text::Utf16Span>,
    f32,
) {
    let after = line
        .words
        .partition_point(|w| w.time_s <= effective_song_s + SEEK_EPS_S);
    if after == 0 {
        return (None, None, 0.0);
    }
    let w_idx = after - 1;
    let word = &line.words[w_idx];
    let w_end_s = line
        .words
        .get(w_idx + 1)
        .map(|n| n.time_s)
        .unwrap_or(line_end_s);
    let dur = (w_end_s - word.time_s).max(0.0);
    let prog = if dur > 0.0 {
        ((effective_song_s - word.time_s) / dur).clamp(0.0, 1.0) as f32
    } else {
        1.0
    };

    // Walk word substrings sequentially to locate the exact UTF-8 byte span in `line.text`.
    let mut byte_cursor = 0;
    let mut span = None;
    for (i, w) in line.words.iter().enumerate() {
        let needle = w.text.as_str();
        let found = line.text.get(byte_cursor..).and_then(|tail| {
            tail.find(needle)
                .map(|rel| (byte_cursor + rel, byte_cursor + rel + needle.len()))
        });
        if let Some((s, e)) = found {
            byte_cursor = e;
            if i == w_idx {
                span = Some((s, e));
                break;
            }
        }
    }
    let u16_span = span.map(|(s, e)| utf8_range_to_utf16_span(&line.text, s, e));
    (span, u16_span, prog)
}

#[cfg(test)]
mod tests {
    use super::*;
    use notchi_protocol::lyrics::{LyricSource, LyricWord};

    fn sample_lines() -> Vec<LyricLine> {
        vec![
            LyricLine {
                time_s: 0.0,
                end_s: Some(5.0),
                text: "Uh, áo da, kính".to_owned(),
                words: vec![
                    LyricWord {
                        time_s: 0.0,
                        text: "Uh, ".to_owned(),
                    },
                    LyricWord {
                        time_s: 1.0,
                        text: "áo ".to_owned(),
                    },
                    LyricWord {
                        time_s: 2.0,
                        text: "da, ".to_owned(),
                    },
                    LyricWord {
                        time_s: 3.0,
                        text: "kính".to_owned(),
                    },
                ],
            },
            LyricLine {
                time_s: 5.0,
                end_s: Some(10.0),
                text: String::new(), // instrumental break
                words: vec![],
            },
            LyricLine {
                time_s: 10.0,
                end_s: Some(15.0),
                text: "Em ơi đừng khóc".to_owned(),
                words: vec![],
            },
        ]
    }

    #[test]
    fn browser_buffering_freezes_timeline_and_native_zero_rate_advances() {
        let mut pt = PlaybackTimeline::new();
        pt.set_lyrics(sample_lines(), LyricsMetadata::default());
        pt.update_timeline(
            Timeline {
                position_s: 40.0,
                duration_s: 240.0,
                sampled_at_s: 0.0,
                playing: true,
                reported_rate: 0.0,
                app_id: "Chrome".to_owned(),
            },
            0.0,
        );
        let f0 = pt.evaluate(0.0);
        let f1 = pt.evaluate(30.0);
        assert!(f0.is_buffering);
        assert!(f1.is_buffering);
        assert_eq!(f1.next_wakeup_s, None);
        assert_eq!(pt.clock.position_s(), 40.0); // Frozen!

        // Native player reporting 0.0 advances normally at 1.0x.
        pt.update_timeline(
            Timeline {
                position_s: 2.0,
                duration_s: 240.0,
                sampled_at_s: 0.0,
                playing: true,
                reported_rate: 0.0,
                app_id: "Spotify.exe".to_owned(),
            },
            0.0,
        );
        let fn_ = pt.evaluate(1.0);
        assert!(!fn_.is_buffering);
        assert!((pt.clock.position_s() - 3.0).abs() < 1e-6);
    }

    #[test]
    fn lyric_clock_smooths_jitter_never_runs_back_and_is_framerate_invariant() {
        let mut c_jitter = LyricClock::new();
        c_jitter.reset_to(10.0, 0.0);
        let mut prev = 10.0;
        for step in 1..=60 {
            let t = (step as f64) * 0.05;
            let jitter = if step % 2 == 0 { 0.3 } else { -0.3 };
            let out = c_jitter.advance(10.0 + t + jitter, t, true, 1.0);
            assert!(out >= prev, "clock ran backward: {out} < {prev}");
            prev = out;
        }

        // Exact ZOH invariance between 60Hz (2 steps) and 30Hz (1 step) for a constant +0.5s offset.
        let mut c60 = LyricClock::new();
        let mut c30 = LyricClock::new();
        c60.reset_to(10.0, 0.0);
        c30.reset_to(10.0, 0.0);
        let dt60 = 1.0 / 60.0;
        let _ = c60.advance(10.5 + dt60, dt60, true, 1.0);
        let v60 = c60.advance(10.5 + 2.0 * dt60, 2.0 * dt60, true, 1.0);
        let v30 = c30.advance(10.5 + 2.0 * dt60, 2.0 * dt60, true, 1.0);
        assert!((v60 - v30).abs() < 1e-12);
    }

    #[test]
    fn offset_sign_and_click_to_seek_round_trip_identity() {
        let mut pt = PlaybackTimeline::new();
        let meta = LyricsMetadata {
            source: LyricSource::LrcLib,
            mv_shifted: false,
            offtopic_total_s: 26.4,
            track_offset_ds: 10, // +1.0s delays lyrics
            global_offset_ds: 5, // +0.5s delays lyrics
            ..LyricsMetadata::default()
        };
        pt.set_lyrics(sample_lines(), meta);
        pt.set_unshifted_sb_offset_s(26.4);
        // Total delay = 26.4 + 1.5 = +27.9s.
        assert!((pt.total_offset_s() - 27.9).abs() < 1e-9);

        pt.update_timeline(
            Timeline {
                position_s: 10.0,
                duration_s: 240.0,
                sampled_at_s: 0.0,
                playing: true,
                reported_rate: 1.0,
                app_id: "Chrome".to_owned(),
            },
            0.0,
        );
        // At 10.0s media time (< 27.9s), lyrics have NOT started yet!
        let before = pt.evaluate(0.0);
        assert_eq!(before.line_index, None);
        assert_eq!(before.next_line_text.as_deref(), Some("Uh, áo da, kính"));
        assert!((before.next_wakeup_s.unwrap_or(0.0) - 17.9).abs() < 1e-6);

        // Round-trip seek identity for every non-empty line!
        for idx in [0usize, 2usize] {
            let target = pt.initiate_seek_line(idx, 1.0).unwrap_or(-1.0);
            let frame = pt.evaluate(1.0);
            assert_eq!(frame.line_index, Some(idx));
            assert!((target - (sample_lines()[idx].time_s + 27.9)).abs() < 1e-6);
        }

        // Stale SMTC report (still at 10.0s) suppressed by PendingSeek for 3s!
        pt.update_timeline(
            Timeline {
                position_s: 10.0,
                duration_s: 240.0,
                sampled_at_s: 1.5,
                playing: true,
                reported_rate: 1.0,
                app_id: "Chrome".to_owned(),
            },
            1.5,
        );
        let held = pt.evaluate(1.5);
        assert_eq!(held.line_index, Some(2));
    }

    #[test]
    fn word_utf16_spans_match_vietnamese_diacritics_and_breaks() {
        let mut pt = PlaybackTimeline::new();
        pt.set_lyrics(sample_lines(), LyricsMetadata::default());
        pt.update_timeline(
            Timeline {
                position_s: 1.5,
                duration_s: 120.0,
                sampled_at_s: 0.0,
                playing: true,
                reported_rate: 1.0,
                app_id: "Spotify.exe".to_owned(),
            },
            0.0,
        );
        let f = pt.evaluate(0.0);
        assert_eq!(f.line_index, Some(0));
        assert_eq!(f.word_span_utf16.map(|s| (s.start, s.len)), Some((4, 3)));
        assert!((f.word_progress - 0.5).abs() < 1e-5);

        // Instrumental break at 6.0s.
        pt.update_timeline(
            Timeline {
                position_s: 6.0,
                duration_s: 120.0,
                sampled_at_s: 10.0,
                playing: true,
                reported_rate: 1.0,
                app_id: "Spotify.exe".to_owned(),
            },
            10.0,
        );
        let fb = pt.evaluate(10.0);
        assert!(fb.is_instrumental_break);
        assert_eq!(fb.next_line_text.as_deref(), Some("Em ơi đừng khóc"));
    }

    #[test]
    fn click_to_seek_handles_ieee754_undershoot() {
        let mut pt = PlaybackTimeline::new();
        pt.set_lyrics(
            vec![
                LyricLine {
                    time_s: 35.0,
                    end_s: Some(40.0),
                    text: "Prev".to_owned(),
                    words: vec![],
                },
                LyricLine {
                    time_s: 40.0,
                    end_s: Some(45.0),
                    text: "Target".to_owned(),
                    words: vec![],
                },
            ],
            LyricsMetadata {
                source: LyricSource::LrcLib,
                track_offset_ds: 241, // (40.0 + 24.1) - 24.1 == 39.99999999999999 < 40.0
                ..LyricsMetadata::default()
            },
        );
        pt.update_timeline(
            Timeline {
                position_s: 0.0,
                duration_s: 240.0,
                sampled_at_s: 0.0,
                playing: true,
                reported_rate: 1.0,
                app_id: "Chrome".to_owned(),
            },
            0.0,
        );
        let target = pt.initiate_seek_line(1, 2.0).unwrap_or(-1.0);
        assert!((target - 64.1).abs() < 1e-9);
        let frame = pt.evaluate(2.0);
        assert_eq!(frame.line_index, Some(1));
        assert_eq!(frame.line_text, "Target");
    }
}
