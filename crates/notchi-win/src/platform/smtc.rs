//! WinRT GlobalSystemMediaTransportControls (SMTC) background reader & command worker (ADR-005).
//!
//! - Runs on a dedicated `COINIT_MULTITHREADED` worker thread.
//! - Reads inline thumbnail bytes only (capped at `4 MiB`), decodes via `image` crate
//!   (`2048x2048`, `16 MiB` `max_alloc`), downsamples to `<= 320 px` long edge, and
//!   computes `is_wide_art` (`>= 1.25`) + dominant accent RGB.
//! - Never fetches remote URLs (`i.ytimg.com` / `lh3.googleusercontent.com`).

use std::io::Cursor;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use image::imageops::FilterType;
use notchi_lyrics::{is_wide_art, make_track_key, media_kind, MediaBackend};
use notchi_protocol::{is_browser_or_pwa_app_id, MediaCommand, MediaControls, MediaSnapshot};
use windows::Media::Control::{
    GlobalSystemMediaTransportControlsSession, GlobalSystemMediaTransportControlsSessionManager,
    GlobalSystemMediaTransportControlsSessionPlaybackStatus,
};
use windows::Storage::Streams::{DataReader, IRandomAccessStreamReference};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

/// Maximum raw thumbnail bytes accepted from SMTC (`4 MiB`, ADR-005).
const MAX_THUMBNAIL_BYTES: usize = 4 * 1024 * 1024;
/// Maximum decoded thumbnail dimension (`2048x2048`, ADR-005).
const MAX_THUMBNAIL_DIM: u32 = 2048;
/// Maximum decoded image allocation (`16 MiB`, ADR-005).
const MAX_IMAGE_ALLOC: u64 = 16 * 1024 * 1024;
/// Long-edge downsample target in pixels (`<= 320 px`, ADR-005).
const MAX_THUMB_LONG_EDGE: u32 = 320;
/// Empty-session grace period before clearing active media (`1.5 s`, ADR-005).
const EMPTY_GRACE: Duration = Duration::from_millis(1500);
/// Minimum poll interval (`100 ms` active, `450 ms` idle).
const POLL_INTERVAL_ACTIVE: Duration = Duration::from_millis(100);
const POLL_INTERVAL_IDLE: Duration = Duration::from_millis(450);
/// Per-operation WinRT async timeout (`2 s`, ADR-005).
const ASYNC_OP_TIMEOUT: Duration = Duration::from_secs(2);
/// Poll step when waiting on WinRT `IAsyncOperation`.
const ASYNC_POLL_STEP: Duration = Duration::from_millis(10);
/// Maximum time `SmtcWorker::shutdown` waits for the worker thread before detaching.
const SHUTDOWN_JOIN_TIMEOUT: Duration = Duration::from_millis(2500);
/// WinRT `AsyncStatus` discriminant values from `windows_future::AsyncStatus`.
const ASYNC_STATUS_STARTED: i32 = 0;
const ASYNC_STATUS_COMPLETED: i32 = 1;

/// Bounds any WinRT `IAsyncOperation<T>` wait to `timeout` (ADR-005: `2 s` cap),
/// polling `Status()` and calling `Cancel()` on timeout or worker shutdown.
fn wait_async_poll<T>(
    stop: &AtomicBool,
    timeout: Duration,
    mut status_fn: impl FnMut() -> windows_core::Result<i32>,
    mut cancel_fn: impl FnMut(),
    mut results_fn: impl FnMut() -> windows_core::Result<T>,
) -> Option<T> {
    let deadline = Instant::now() + timeout;
    let mut step = Duration::from_millis(1);
    loop {
        if stop.load(Ordering::SeqCst) {
            cancel_fn();
            return None;
        }
        match status_fn() {
            Ok(ASYNC_STATUS_COMPLETED) => return results_fn().ok(),
            Ok(ASYNC_STATUS_STARTED) => {}
            _ => return None,
        }
        let now = Instant::now();
        if now >= deadline {
            cancel_fn();
            return None;
        }
        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(remaining.min(step));
        step = (step * 2).min(ASYNC_POLL_STEP);
    }
}

macro_rules! wait_async_timeout {
    ($op:expr, $stop:expr, $timeout:expr) => {{
        let op = &$op;
        wait_async_poll(
            $stop,
            $timeout,
            || op.Status().map(|s| s.0),
            || {
                let _ = op.Cancel();
            },
            || op.GetResults(),
        )
    }};
}

fn sleep_interruptible(stop: &AtomicBool, dur: Duration) {
    let deadline = Instant::now() + dur;
    while !stop.load(Ordering::SeqCst) {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = deadline.saturating_duration_since(now);
        thread::sleep(remaining.min(Duration::from_millis(50)));
    }
}

fn merge_cached_artwork(merged: &mut MediaSnapshot, art: &DecodedArtwork) {
    merged.art_width = art.width;
    merged.art_height = art.height;
    merged.art_image_key = Some(art.key.clone());
    let wide = is_wide_art(art.width, art.height);
    let art_dims = (art.width > 0 && art.height > 0).then_some((art.width, art.height));
    merged.kind = media_kind(wide, art_dims);
}

/// Decoded RGBA bitmap delivered alongside a [`MediaSnapshot`].
#[derive(Clone, Debug)]
pub struct DecodedArtwork {
    pub key: String,
    pub width: u32,
    pub height: u32,
    /// Straight-alpha RGBA8 pixels (`width * height * 4`).
    pub rgba: Vec<u8>,
    pub dominant_rgb: [u8; 3],
}

/// Update message pushed from the SMTC worker thread to the UI thread.
#[derive(Clone, Debug)]
pub struct SmtcUpdate {
    pub snapshot: Option<MediaSnapshot>,
    pub artwork: Option<DecodedArtwork>,
}

/// Thread-safe sender forwarding `MediaCommand`s to the SMTC worker thread.
#[derive(Clone)]
pub struct SmtcCommandSender {
    tx: mpsc::SyncSender<MediaCommand>,
}

impl MediaBackend for SmtcCommandSender {
    fn send(&self, cmd: MediaCommand) {
        let _ = self.tx.try_send(cmd);
    }
}

/// Running SMTC reader handle. Joins cleanly on Drop (with a bounded wait).
pub struct SmtcWorker {
    stop: Arc<AtomicBool>,
    cmd_tx: mpsc::SyncSender<MediaCommand>,
    handle: Option<JoinHandle<()>>,
}

impl SmtcWorker {
    /// Spawns the `COINIT_MULTITHREADED` SMTC reader/command thread.
    #[allow(dead_code)]
    pub fn spawn(
        update_tx: mpsc::SyncSender<SmtcUpdate>,
        origin: Instant,
    ) -> std::io::Result<Self> {
        Self::spawn_with_wake(update_tx, origin, None)
    }

    /// Spawns the SMTC worker thread with an optional wake callback fired when updates arrive.
    pub fn spawn_with_wake(
        update_tx: mpsc::SyncSender<SmtcUpdate>,
        origin: Instant,
        on_update: Option<Arc<dyn Fn() + Send + Sync>>,
    ) -> std::io::Result<Self> {
        let (cmd_tx, cmd_rx) = mpsc::sync_channel(64);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("notchi-smtc".to_owned())
            .spawn(move || smtc_thread_main(stop_bg, cmd_rx, update_tx, origin, on_update))?;

        Ok(Self {
            stop,
            cmd_tx,
            handle: Some(handle),
        })
    }

    /// Returns a cloneable [`MediaBackend`] sender for dispatching transport commands.
    #[must_use]
    pub fn command_sender(&self) -> SmtcCommandSender {
        SmtcCommandSender {
            tx: self.cmd_tx.clone(),
        }
    }

    /// Stops the worker thread cleanly without deadlocking on a hung WinRT RPC call.
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(h) = self.handle.take() {
            let deadline = Instant::now() + SHUTDOWN_JOIN_TIMEOUT;
            while !h.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            } else {
                tracing::warn!(
                    "notchi-smtc thread did not exit within shutdown timeout; detaching"
                );
                drop(h);
            }
        }
    }
}

impl Drop for SmtcWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

const FILETIME_UNIX_EPOCH_TICKS: i64 = 116_444_736_000_000_000;
const MAX_TIMELINE_AGE_S: f64 = 43_200.0;
const POSITION_DRIFT_TOLERANCE_S: f64 = 0.35;
const MAX_ART_RETRY_POLLS: u8 = 12;

fn current_filetime_ticks() -> Option<i64> {
    let dur = SystemTime::now().duration_since(UNIX_EPOCH).ok()?;
    let ticks_since_unix = i64::try_from(dur.as_nanos() / 100).ok()?;
    FILETIME_UNIX_EPOCH_TICKS.checked_add(ticks_since_unix)
}

fn session_is_playing(session: &GlobalSystemMediaTransportControlsSession) -> bool {
    session
        .GetPlaybackInfo()
        .and_then(|info| info.PlaybackStatus())
        .is_ok_and(|st| st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing)
}

/// Picks the best active SMTC session, preferring an actively playing browser/web session
/// over a stale paused `GetCurrentSession()` (e.g. paused Spotify vs playing YouTube).
fn choose_best_session(
    mgr: &GlobalSystemMediaTransportControlsSessionManager,
) -> Option<GlobalSystemMediaTransportControlsSession> {
    let current = mgr.GetCurrentSession().ok();
    if let Some(ref cur) = current {
        if session_is_playing(cur) {
            return current;
        }
    }
    let mut best_playing_any: Option<GlobalSystemMediaTransportControlsSession> = None;
    let mut first_session: Option<GlobalSystemMediaTransportControlsSession> = None;
    if let Ok(sessions) = mgr.GetSessions() {
        let count = sessions.Size().unwrap_or(0).min(16);
        for i in 0..count {
            let Ok(cand) = sessions.GetAt(i) else {
                continue;
            };
            if first_session.is_none() {
                first_session = Some(cand.clone());
            }
            if session_is_playing(&cand) {
                let app_id = cand
                    .SourceAppUserModelId()
                    .map(|s| s.to_string_lossy())
                    .unwrap_or_default();
                if is_browser_or_pwa_app_id(&app_id) {
                    return Some(cand);
                }
                if best_playing_any.is_none() {
                    best_playing_any = Some(cand);
                }
            }
        }
    }
    best_playing_any.or(current).or(first_session)
}

fn snapshots_equivalent(a: &MediaSnapshot, b: &MediaSnapshot) -> bool {
    let pos_same = if a.is_playing && b.is_playing {
        let rate = if a.playback_rate.is_finite() && a.playback_rate > 0.05 {
            a.playback_rate
        } else {
            1.0
        };
        let dt = (b.position_updated_mono_s - a.position_updated_mono_s).max(0.0);
        let projected = a.position_s + dt * rate;
        (projected - b.position_s).abs() < POSITION_DRIFT_TOLERANCE_S
    } else if a.is_playing || b.is_playing {
        false
    } else {
        (a.position_s - b.position_s).abs() < 0.05
    };
    a.track_key == b.track_key
        && a.app_id == b.app_id
        && a.title == b.title
        && a.artist == b.artist
        && a.album == b.album
        && (a.duration_s - b.duration_s).abs() < 0.01
        && pos_same
        && a.is_playing == b.is_playing
        && (a.playback_rate - b.playback_rate).abs() < 0.001
        && a.kind == b.kind
        && a.controls == b.controls
        && a.art_width == b.art_width
        && a.art_height == b.art_height
        && a.art_image_key == b.art_image_key
        && a.video_id == b.video_id
}

fn send_smtc_update(
    update_tx: &mpsc::SyncSender<SmtcUpdate>,
    on_update: Option<&Arc<dyn Fn() + Send + Sync>>,
    update: SmtcUpdate,
) {
    if update_tx.try_send(update).is_ok() {
        if let Some(wake) = on_update {
            wake();
        }
    }
}

fn smtc_thread_main(
    stop: Arc<AtomicBool>,
    cmd_rx: mpsc::Receiver<MediaCommand>,
    update_tx: mpsc::SyncSender<SmtcUpdate>,
    origin: Instant,
    on_update: Option<Arc<dyn Fn() + Send + Sync>>,
) {
    // SAFETY: Initializes COM MTA once on this dedicated worker thread; paired with
    // `CoUninitialize` strictly AFTER all COM/WinRT objects drop inside the inner scope.
    let com_ok = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() };

    {
        let mut manager: Option<GlobalSystemMediaTransportControlsSessionManager> = None;
        let mut next_manager_retry = Instant::now();
        let mut manager_backoff = Duration::from_millis(500);

        let mut last_track_key: Option<String> = None;
        let mut last_art: Option<DecodedArtwork> = None;
        let mut art_retry_count: u8 = 0;
        let mut last_duration_s: f64 = 0.0;
        let mut last_sent_snap: Option<MediaSnapshot> = None;
        let mut last_non_empty: Option<Instant> = None;
        let mut sent_empty = true;

        while !stop.load(Ordering::SeqCst) {
            if manager.is_none() && Instant::now() >= next_manager_retry {
                manager = GlobalSystemMediaTransportControlsSessionManager::RequestAsync()
                    .ok()
                    .and_then(|op| wait_async_timeout!(op, &stop, ASYNC_OP_TIMEOUT));
                if manager.is_some() {
                    manager_backoff = Duration::from_millis(500);
                } else {
                    next_manager_retry = Instant::now() + manager_backoff;
                    manager_backoff = (manager_backoff * 2).min(Duration::from_secs(5));
                }
            }

            // Drain pending transport commands first so Play/Pause/Seek stay snappy.
            while let Ok(cmd) = cmd_rx.try_recv() {
                if stop.load(Ordering::SeqCst) {
                    break;
                }
                if let Some(ref mgr) = manager {
                    if let Some(session) = choose_best_session(mgr) {
                        dispatch_smtc_command(&session, cmd, &stop);
                    }
                }
            }
            if stop.load(Ordering::SeqCst) {
                break;
            }

            let Some(ref mgr) = manager else {
                sleep_interruptible(&stop, POLL_INTERVAL_IDLE);
                continue;
            };

            let Some(session) = choose_best_session(mgr) else {
                if !sent_empty && last_non_empty.is_some_and(|t| t.elapsed() >= EMPTY_GRACE) {
                    last_track_key = None;
                    last_art = None;
                    art_retry_count = 0;
                    last_duration_s = 0.0;
                    last_sent_snap = None;
                    sent_empty = true;
                    send_smtc_update(
                        &update_tx,
                        on_update.as_ref(),
                        SmtcUpdate {
                            snapshot: None,
                            artwork: None,
                        },
                    );
                }
                sleep_interruptible(&stop, POLL_INTERVAL_IDLE);
                continue;
            };

            let now_mono = origin.elapsed().as_secs_f64();
            let need_art = last_art.is_none() && art_retry_count < MAX_ART_RETRY_POLLS;
            let (snapshot, new_art) = read_session(
                &session,
                now_mono,
                last_track_key.as_deref(),
                need_art,
                &stop,
            );
            if let Some(mut snap) = snapshot {
                last_non_empty = Some(Instant::now());
                sent_empty = false;
                let same_track = last_track_key.as_deref() == Some(snap.track_key.as_str());
                if same_track {
                    if snap.duration_s <= 0.0 && last_duration_s > 0.0 {
                        snap.duration_s = last_duration_s;
                    } else if snap.duration_s > 0.0 {
                        last_duration_s = snap.duration_s;
                    }
                } else {
                    art_retry_count = 0;
                    last_duration_s = snap.duration_s.max(0.0);
                }

                if let Some(art) = new_art {
                    last_track_key = Some(snap.track_key.clone());
                    last_art = Some(art.clone());
                    art_retry_count = 0;
                    last_sent_snap = Some(snap.clone());
                    send_smtc_update(
                        &update_tx,
                        on_update.as_ref(),
                        SmtcUpdate {
                            snapshot: Some(snap),
                            artwork: Some(art),
                        },
                    );
                } else if !same_track {
                    last_track_key = Some(snap.track_key.clone());
                    last_art = None;
                    art_retry_count = 1;
                    last_sent_snap = Some(snap.clone());
                    send_smtc_update(
                        &update_tx,
                        on_update.as_ref(),
                        SmtcUpdate {
                            snapshot: Some(snap),
                            artwork: None,
                        },
                    );
                } else {
                    if last_art.is_none() {
                        art_retry_count = art_retry_count.saturating_add(1);
                    }
                    if let Some(ref art) = last_art {
                        merge_cached_artwork(&mut snap, art);
                    }
                    let unchanged = last_sent_snap
                        .as_ref()
                        .is_some_and(|prev| snapshots_equivalent(prev, &snap));
                    if !unchanged {
                        last_sent_snap = Some(snap.clone());
                        send_smtc_update(
                            &update_tx,
                            on_update.as_ref(),
                            SmtcUpdate {
                                snapshot: Some(snap),
                                artwork: None,
                            },
                        );
                    }
                }
                sleep_interruptible(&stop, POLL_INTERVAL_ACTIVE);
            } else {
                sleep_interruptible(&stop, POLL_INTERVAL_IDLE);
            }
        }
        // `manager` drops strictly here BEFORE `CoUninitialize()`.
    }

    if com_ok {
        // SAFETY: Pairs with `CoInitializeEx` on this same thread after COM refs dropped.
        unsafe { CoUninitialize() };
    }
}

fn dispatch_smtc_command(
    session: &GlobalSystemMediaTransportControlsSession,
    cmd: MediaCommand,
    stop: &AtomicBool,
) {
    match cmd {
        MediaCommand::PlayPause => {
            if let Ok(op) = session.TryTogglePlayPauseAsync() {
                let _ = wait_async_timeout!(op, stop, ASYNC_OP_TIMEOUT);
            }
        }
        MediaCommand::Next => {
            if let Ok(op) = session.TrySkipNextAsync() {
                let _ = wait_async_timeout!(op, stop, ASYNC_OP_TIMEOUT);
            }
        }
        MediaCommand::Prev => {
            if let Ok(op) = session.TrySkipPreviousAsync() {
                let _ = wait_async_timeout!(op, stop, ASYNC_OP_TIMEOUT);
            }
        }
        MediaCommand::SeekSeconds(sec) if sec.is_finite() && sec >= 0.0 => {
            // WinRT TimeSpan ticks are 100-nanosecond intervals.
            let ticks = (sec * 10_000_000.0).round() as i64;
            if let Ok(op) = session.TryChangePlaybackPositionAsync(ticks) {
                let _ = wait_async_timeout!(op, stop, ASYNC_OP_TIMEOUT);
            }
        }
        _ => {}
    }
}

fn read_session(
    session: &GlobalSystemMediaTransportControlsSession,
    now_mono: f64,
    prev_track_key: Option<&str>,
    need_art: bool,
    stop: &AtomicBool,
) -> (Option<MediaSnapshot>, Option<DecodedArtwork>) {
    let app_id = session
        .SourceAppUserModelId()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();

    let Ok(props_op) = session.TryGetMediaPropertiesAsync() else {
        return (None, None);
    };
    let Some(props) = wait_async_timeout!(props_op, stop, ASYNC_OP_TIMEOUT) else {
        return (None, None);
    };

    let title = props
        .Title()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let artist = props
        .Artist()
        .map(|s| s.to_string_lossy())
        .unwrap_or_default();
    let album = props
        .AlbumTitle()
        .ok()
        .map(|s| s.to_string_lossy())
        .filter(|s| !s.trim().is_empty());

    let track_key = make_track_key(&title, &artist);

    let (is_playing, playback_rate, controls) = match session.GetPlaybackInfo() {
        Ok(info) => {
            let playing = info.PlaybackStatus().is_ok_and(|st| {
                st == GlobalSystemMediaTransportControlsSessionPlaybackStatus::Playing
            });
            let rate = info
                .PlaybackRate()
                .ok()
                .and_then(|r| r.Value().ok())
                .unwrap_or(1.0);
            let ctrl = info
                .Controls()
                .map(|c| MediaControls {
                    can_play: c.IsPlayEnabled().unwrap_or(false),
                    can_pause: c.IsPauseEnabled().unwrap_or(false),
                    can_next: c.IsNextEnabled().unwrap_or(false),
                    can_prev: c.IsPreviousEnabled().unwrap_or(false),
                    can_seek: c.IsPlaybackPositionEnabled().unwrap_or(false),
                })
                .unwrap_or(MediaControls {
                    can_play: true,
                    can_pause: true,
                    can_next: true,
                    can_prev: true,
                    can_seek: true,
                });
            (playing, rate, ctrl)
        }
        Err(_) => (
            false,
            1.0,
            MediaControls {
                can_play: true,
                can_pause: true,
                can_next: true,
                can_prev: true,
                can_seek: true,
            },
        ),
    };

    let (position_s, duration_s) = match session.GetTimelineProperties() {
        Ok(tl) => {
            let start_ticks = tl.StartTime().map(|t| t.Duration).unwrap_or(0).max(0);
            let end_ticks = tl.EndTime().map(|t| t.Duration).unwrap_or(0).max(0);
            let raw_pos_ticks = tl.Position().map(|t| t.Duration).unwrap_or(0);
            let dur_s = if end_ticks > start_ticks {
                ((end_ticks - start_ticks) as f64 / 10_000_000.0).min(MAX_TIMELINE_AGE_S)
            } else {
                0.0
            };
            let base_pos_s =
                (raw_pos_ticks.saturating_sub(start_ticks).max(0) as f64) / 10_000_000.0;
            let mut pos_s = base_pos_s;
            if is_playing {
                if let (Some(now_ft), Ok(last_upd)) =
                    (current_filetime_ticks(), tl.LastUpdatedTime())
                {
                    let upd = last_upd.UniversalTime;
                    if upd > 0 && now_ft > upd {
                        let age_s =
                            (((now_ft - upd) as f64) / 10_000_000.0).clamp(0.0, MAX_TIMELINE_AGE_S);
                        let eff_rate = if playback_rate.is_finite() && playback_rate > 0.05 {
                            playback_rate
                        } else {
                            1.0
                        };
                        pos_s = base_pos_s + age_s * eff_rate;
                    }
                }
            }
            if dur_s > 0.0 {
                pos_s = pos_s.min(dur_s);
            }
            (pos_s.max(0.0), dur_s.max(0.0))
        }
        Err(_) => (0.0, 0.0),
    };

    // Decode thumbnail on track change, or retry up to MAX_ART_RETRY_POLLS while missing
    // (YouTube/Chrome often populates 16:9 thumbnails 200-800ms after Title/Artist).
    let should_decode_art = prev_track_key != Some(track_key.as_str()) || need_art;
    let decoded_art = if should_decode_art {
        props
            .Thumbnail()
            .ok()
            .and_then(|thumb_ref| decode_thumbnail_ref(&thumb_ref, &track_key, stop))
    } else {
        None
    };

    let (art_width, art_height, art_image_key) = match &decoded_art {
        Some(art) => (art.width, art.height, Some(art.key.clone())),
        None => (0, 0, None),
    };

    let wide = is_wide_art(art_width, art_height);
    let art_dims = (art_width > 0 && art_height > 0).then_some((art_width, art_height));
    let kind = media_kind(wide, art_dims);

    let snap = MediaSnapshot {
        track_key,
        app_id,
        title,
        artist,
        album,
        duration_s,
        position_s,
        position_updated_mono_s: now_mono,
        is_playing,
        playback_rate,
        kind,
        controls,
        art_width,
        art_height,
        art_image_key,
        video_id: None,
    };

    (Some(snap), decoded_art)
}

fn decode_thumbnail_ref(
    thumb_ref: &IRandomAccessStreamReference,
    track_key: &str,
    stop: &AtomicBool,
) -> Option<DecodedArtwork> {
    let open_op = thumb_ref.OpenReadAsync().ok()?;
    let stream = wait_async_timeout!(open_op, stop, ASYNC_OP_TIMEOUT)?;
    let raw_size = stream.Size().ok()?;
    if raw_size == 0 || raw_size > MAX_THUMBNAIL_BYTES as u64 {
        return None;
    }
    let size_u32 = u32::try_from(raw_size).ok()?;
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    let load_op = reader.LoadAsync(size_u32).ok()?;
    let loaded = wait_async_timeout!(load_op, stop, ASYNC_OP_TIMEOUT)?;
    let mut bytes = vec![0u8; loaded as usize];
    if reader.ReadBytes(&mut bytes).is_err() {
        return None;
    }

    let mut decoder = image::ImageReader::new(Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_THUMBNAIL_DIM);
    limits.max_image_height = Some(MAX_THUMBNAIL_DIM);
    limits.max_alloc = Some(MAX_IMAGE_ALLOC);
    decoder.limits(limits);

    let img = decoder.decode().ok()?;
    let (w, h) = (img.width(), img.height());
    if w == 0 || h == 0 {
        return None;
    }
    let long_edge = w.max(h);
    let resized = if long_edge > MAX_THUMB_LONG_EDGE {
        let scale = (MAX_THUMB_LONG_EDGE as f32) / (long_edge as f32);
        let nw = ((w as f32) * scale).round().max(1.0) as u32;
        let nh = ((h as f32) * scale).round().max(1.0) as u32;
        img.resize_exact(nw, nh, FilterType::Triangle)
    } else {
        img
    };
    let rgba_img = resized.to_rgba8();
    let (rw, rh) = rgba_img.dimensions();
    let rgba = rgba_img.into_raw();
    let dominant_rgb = extract_dominant_rgb(&rgba);
    let wide = is_wide_art(rw, rh);
    let key = format!("smtc:{track_key}:{rw}x{rh}:wide={wide}");

    Some(DecodedArtwork {
        key,
        width: rw,
        height: rh,
        rgba,
        dominant_rgb,
    })
}

fn extract_dominant_rgb(rgba: &[u8]) -> [u8; 3] {
    let mut r_sum: u64 = 0;
    let mut g_sum: u64 = 0;
    let mut b_sum: u64 = 0;
    let mut count: u64 = 0;
    let step = 4 * 16; // Sample every 16th pixel for fast average.
    let mut idx = 0usize;
    while idx + 3 < rgba.len() {
        let a = rgba[idx + 3];
        if a >= 128 {
            r_sum += u64::from(rgba[idx]);
            g_sum += u64::from(rgba[idx + 1]);
            b_sum += u64::from(rgba[idx + 2]);
            count += 1;
        }
        idx += step;
    }
    if count == 0 {
        return [56, 189, 248];
    }
    [
        (r_sum / count) as u8,
        (g_sum / count) as u8,
        (b_sum / count) as u8,
    ]
}
