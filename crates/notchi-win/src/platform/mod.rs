//! Windows 10/11 native shell wiring all Win32 platform subsystems together.

pub mod acl;
pub mod dll;
pub mod dpapi;
pub mod focus;
pub mod fullscreen;
pub mod render;
pub mod smtc;
pub mod tray;
pub mod window;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use notchi_agents::{collect_usage_from_db, resolve_opencode_storage_paths};
use notchi_lyrics::{
    DiskCacheStore, LookupRequest, LookupResult, LyricsService, SystemClock, Timeline,
};
use notchi_protocol::{HitOutcome, MediaCommand, NotchiState, UsageRecord};
use notchi_ui::{
    build_scene_with_actions, DesignStyle, HostEffect, IntegrationStatus, OpenCodeModeOverride,
    SettingToggle, UiAction,
};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, POINT};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetCursorPos, MessageBoxW, MsgWaitForMultipleObjectsEx, PeekMessageW,
    TranslateMessage, IDYES, MB_ICONQUESTION, MB_YESNO, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE,
    QS_ALLINPUT, WM_QUIT,
};

use crate::config::{current_epoch_ms, lyrics_cache_dir, resolve_effective_ipc_path, AppConfig};
use crate::runtime::{
    current_local_hour, query_integration_status, resolve_or_extract_hook_exe,
    run_install_hooks_with_ipc, run_test_hook, run_uninstall_antigravity_hooks,
    run_uninstall_hooks, run_uninstall_opencode_plugin, DaemonRuntime, HostVideoIdResolver,
    RoutingTransport,
};
use crate::server::{IpcServer, IpcServerConfig, CHANNEL_CAPACITY};
use crate::sqlite_loader::SystemSqliteDb;

use self::focus::{focus_agent_window, focus_browser_window};
use self::fullscreen::FullscreenMonitor;
use self::render::{OverlayRenderer, RenderOutcome};
use self::smtc::SmtcWorker;
use self::tray::{play_chime, set_autostart, TrayAndHotkey, TrayCommand};
use self::window::{OverlayWindows, WindowEvent, WM_APP_APPBAR, WM_APP_TRAY};

struct SingletonGuard(HANDLE);

impl Drop for SingletonGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: Handle came from `CreateMutexW` and is closed once on shutdown.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

type WakeCb = Arc<dyn Fn() + Send + Sync>;

struct LyricsJob {
    generation: u64,
    track_key: String,
    req: LookupRequest,
    cfg: notchi_lyrics::LyricsConfig,
}

struct LyricsOutcome {
    generation: u64,
    track_key: String,
    result: LookupResult,
}

/// Dedicated single-slot latest-wins background lyrics lookup worker with generation-ID
/// cancel-stale (S3). Rapid track skips always overwrite the pending slot so the latest track
/// is never dropped or left stuck on `lyrics_loading = true`.
struct LyricsWorker {
    mailbox: Arc<(Mutex<Option<LyricsJob>>, Condvar)>,
    latest_gen: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl LyricsWorker {
    fn spawn(
        data_dir: PathBuf,
        initial_cfg: notchi_lyrics::LyricsConfig,
        result_tx: mpsc::SyncSender<LyricsOutcome>,
        wake: WakeCb,
    ) -> std::io::Result<Self> {
        let mailbox: Arc<(Mutex<Option<LyricsJob>>, Condvar)> =
            Arc::new((Mutex::new(None), Condvar::new()));
        let mailbox_bg = Arc::clone(&mailbox);
        let latest_gen = Arc::new(AtomicU64::new(0));
        let latest_bg = Arc::clone(&latest_gen);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("notchi-lyrics".to_owned())
            .spawn(move || {
                let Ok(transport) = RoutingTransport::new(None, false) else {
                    return;
                };
                let cache_store = DiskCacheStore::new(
                    lyrics_cache_dir(&data_dir),
                    notchi_lyrics::CacheConfig::default(),
                );
                let mut svc = LyricsService::new(
                    initial_cfg,
                    cache_store,
                    transport,
                    SystemClock::new(),
                    HostVideoIdResolver,
                );
                let (lock, cvar) = &*mailbox_bg;
                loop {
                    let job = {
                        let Ok(mut slot) = lock.lock() else {
                            break;
                        };
                        while slot.is_none() && !stop_bg.load(Ordering::Acquire) {
                            let Ok(next) = cvar.wait(slot) else {
                                return;
                            };
                            slot = next;
                        }
                        if stop_bg.load(Ordering::Acquire) {
                            break;
                        }
                        slot.take()
                    };
                    let Some(job) = job else {
                        continue;
                    };
                    if job.generation != latest_bg.load(Ordering::Acquire) {
                        continue;
                    }
                    svc.set_config(job.cfg);
                    let result = svc.lookup(&job.req);
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    if job.generation != latest_bg.load(Ordering::Acquire) {
                        continue;
                    }
                    if result_tx
                        .try_send(LyricsOutcome {
                            generation: job.generation,
                            track_key: job.track_key,
                            result,
                        })
                        .is_ok()
                    {
                        wake();
                    }
                }
            })?;
        Ok(Self {
            mailbox,
            latest_gen,
            stop,
            handle: Some(handle),
        })
    }

    fn enqueue(&self, track_key: String, req: LookupRequest, cfg: notchi_lyrics::LyricsConfig) {
        let generation = self.latest_gen.fetch_add(1, Ordering::AcqRel) + 1;
        let (lock, cvar) = &*self.mailbox;
        if let Ok(mut slot) = lock.lock() {
            *slot = Some(LyricsJob {
                generation,
                track_key,
                req,
                cfg,
            });
            cvar.notify_one();
        }
    }

    fn current_gen(&self) -> u64 {
        self.latest_gen.load(Ordering::Acquire)
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.mailbox.1.notify_one();
        let _ = self.handle.take();
    }
}

impl Drop for LyricsWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum HostJob {
    RefreshIntegrations { last_test_result: Option<String> },
    InstallAllHooks { mode: OpenCodeModeOverride },
    InstallAntigravityHooks { mode: OpenCodeModeOverride },
    UninstallAntigravityHooks,
    UninstallOpenCodePlugin,
    UninstallAllHooks,
    InstallOpenCodePlugin { mode: OpenCodeModeOverride },
    TestHook,
}

struct HostJobOutcome {
    status: IntegrationStatus,
    #[allow(dead_code)]
    summary: Option<String>,
}

/// Dedicated background worker for hook install/uninstall/test subprocesses and health checks (S4, S6, S12).
struct HostActionWorker {
    tx: mpsc::SyncSender<HostJob>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl HostActionWorker {
    fn spawn(
        data_dir: PathBuf,
        ipc_path: PathBuf,
        custom_ipc: Option<PathBuf>,
        result_tx: mpsc::SyncSender<HostJobOutcome>,
        wake: WakeCb,
    ) -> std::io::Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<HostJob>(16);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("notchi-host-ops".to_owned())
            .spawn(move || {
                let mut last_test: Option<String> = None;
                while let Ok(job) = rx.recv() {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let mut summary: Option<String> = None;
                    match job {
                        HostJob::RefreshIntegrations { last_test_result } => {
                            if last_test_result.is_some() {
                                last_test = last_test_result;
                            }
                        }
                        HostJob::InstallAllHooks { mode } => {
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                if let Err(err) = run_install_hooks_with_ipc(
                                    &hook_exe,
                                    None,
                                    Some(&data_dir),
                                    None,
                                    mode,
                                    notchi_agents::HookPlatform::Windows,
                                    false,
                                    false,
                                    false,
                                    custom_ipc.as_deref(),
                                ) {
                                    tracing::warn!(%err, "InstallAllHooks failed");
                                    summary = Some(format!("Install error: {err}"));
                                }
                            } else {
                                summary = Some("Hook executable missing".to_owned());
                            }
                        }
                        HostJob::InstallAntigravityHooks { mode } => {
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                if let Err(err) = run_install_hooks_with_ipc(
                                    &hook_exe,
                                    None,
                                    Some(&data_dir),
                                    None,
                                    mode,
                                    notchi_agents::HookPlatform::Windows,
                                    false,
                                    true,
                                    false,
                                    custom_ipc.as_deref(),
                                ) {
                                    tracing::warn!(%err, "InstallAntigravityHooks failed");
                                    summary = Some(format!("AG install error: {err}"));
                                }
                            } else {
                                summary = Some("Hook executable missing".to_owned());
                            }
                        }
                        HostJob::UninstallAntigravityHooks => {
                            if let Err(err) = run_uninstall_antigravity_hooks(None, Some(&data_dir))
                            {
                                tracing::warn!(%err, "UninstallAntigravityHooks failed");
                                summary = Some(format!("AG uninstall error: {err}"));
                            }
                        }
                        HostJob::UninstallOpenCodePlugin => {
                            if let Err(err) =
                                run_uninstall_opencode_plugin(None, Some(&data_dir), None, false)
                            {
                                tracing::warn!(%err, "UninstallOpenCodePlugin failed");
                                summary = Some(format!("OC uninstall error: {err}"));
                            }
                        }
                        HostJob::UninstallAllHooks => {
                            if let Err(err) =
                                run_uninstall_hooks(None, Some(&data_dir), None, false)
                            {
                                tracing::warn!(%err, "UninstallAllHooks failed");
                                summary = Some(format!("Uninstall error: {err}"));
                            }
                        }
                        HostJob::InstallOpenCodePlugin { mode } => {
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                if let Err(err) = run_install_hooks_with_ipc(
                                    &hook_exe,
                                    None,
                                    Some(&data_dir),
                                    None,
                                    mode,
                                    notchi_agents::HookPlatform::Windows,
                                    true,
                                    false,
                                    false,
                                    custom_ipc.as_deref(),
                                ) {
                                    tracing::warn!(%err, "InstallOpenCodePlugin failed");
                                    summary = Some(format!("OC install error: {err}"));
                                }
                            } else {
                                summary = Some("Hook executable missing".to_owned());
                            }
                        }
                        HostJob::TestHook => {
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                match run_test_hook(&hook_exe, Some(&ipc_path), false) {
                                    Ok(report) => {
                                        let ok = report
                                            .get("ok")
                                            .and_then(serde_json::Value::as_bool)
                                            .unwrap_or(false);
                                        let ms = report
                                            .get("elapsed_ms")
                                            .and_then(serde_json::Value::as_f64)
                                            .unwrap_or(0.0);
                                        let msg = if ok {
                                            format!("Pass ({ms:.1} ms)")
                                        } else {
                                            format!("Fail ({ms:.1} ms)")
                                        };
                                        last_test = Some(msg.clone());
                                        summary = Some(msg);
                                    }
                                    Err(err) => {
                                        let msg = format!("Fail: {err}");
                                        last_test = Some(msg.clone());
                                        summary = Some(msg);
                                    }
                                }
                            } else {
                                let msg = "Fail: hook executable missing".to_owned();
                                last_test = Some(msg.clone());
                                summary = Some(msg);
                            }
                        }
                    }

                    let status = query_integration_status(
                        None,
                        Some(&data_dir),
                        None,
                        custom_ipc.as_deref(),
                        last_test.clone(),
                    );
                    if result_tx
                        .try_send(HostJobOutcome { status, summary })
                        .is_ok()
                    {
                        wake();
                    }
                }
            })?;

        Ok(Self {
            tx,
            stop,
            handle: Some(handle),
        })
    }

    fn send(&self, job: HostJob) {
        let _ = self.tx.try_send(job);
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        let _ = self.handle.take();
    }
}

impl Drop for HostActionWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Dedicated background OpenCode SQLite usage poller keeping `busy_timeout` off the UI thread (S12).
struct DbPollWorker {
    active_sessions: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl DbPollWorker {
    fn spawn(
        db_path: PathBuf,
        result_tx: mpsc::SyncSender<Vec<UsageRecord>>,
        wake: WakeCb,
    ) -> std::io::Result<Self> {
        let active_sessions = Arc::new(AtomicBool::new(false));
        let active_bg = Arc::clone(&active_sessions);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("notchi-db-poll".to_owned())
            .spawn(move || {
                let db = SystemSqliteDb::open(db_path);
                let mut last_seen_ms: u64 = 0;
                while !stop_bg.load(Ordering::Acquire) {
                    if let Ok(records) = collect_usage_from_db(&db, last_seen_ms) {
                        if !records.is_empty() {
                            for r in &records {
                                if r.ts_ms > last_seen_ms {
                                    last_seen_ms = r.ts_ms;
                                }
                            }
                            if result_tx.try_send(records).is_ok() {
                                wake();
                            }
                        }
                    }
                    let interval = if active_bg.load(Ordering::Relaxed) {
                        Duration::from_secs(5)
                    } else {
                        Duration::from_secs(30)
                    };
                    let deadline = Instant::now() + interval;
                    while !stop_bg.load(Ordering::Acquire) && Instant::now() < deadline {
                        let rem = deadline.saturating_duration_since(Instant::now());
                        thread::sleep(rem.min(Duration::from_millis(200)));
                    }
                }
            })?;

        Ok(Self {
            active_sessions,
            stop,
            handle: Some(handle),
        })
    }

    fn set_active(&self, active: bool) {
        self.active_sessions.store(active, Ordering::Relaxed);
    }

    fn shutdown(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            let deadline = Instant::now() + Duration::from_millis(500);
            while !h.is_finished() && Instant::now() < deadline {
                thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            } else {
                drop(h);
            }
        }
    }
}

impl Drop for DbPollWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn effective_custom_ipc_path(portable: bool, ipc_path: &std::path::Path) -> Option<PathBuf> {
    let has_override = std::env::var_os("NOTCHI_WIN_DATA_DIR").is_some_and(|v| !v.is_empty())
        || std::env::var_os("NOTCHI_IPC_DISCOVERY").is_some_and(|v| !v.is_empty());
    (portable || has_override).then(|| ipc_path.to_path_buf())
}

/// Runs the native Win32 desktop island message loop.
pub fn run_gui(data_dir: PathBuf, mut config: AppConfig, portable: bool) -> Result<(), String> {
    let _singleton = acquire_singleton()?;
    let _ = std::fs::create_dir_all(&data_dir);
    let ipc_path = resolve_effective_ipc_path(&data_dir, portable);
    let custom_ipc = effective_custom_ipc_path(portable, &ipc_path);

    let (win_tx, win_rx) = mpsc::channel::<WindowEvent>();
    let mut windows = OverlayWindows::create(&config.ui.monitor, win_tx)?;
    let wake_handle = windows.wake_handle();
    let wake_cb: WakeCb = Arc::new(move || wake_handle.post_wake());

    let mut renderer = OverlayRenderer::new(
        windows.visual,
        windows.canvas_w_px.max(1) as u32,
        windows.canvas_h_px.max(1) as u32,
        windows.monitor.dpi_scale(),
    );
    let mut tray = TrayAndHotkey::new(windows.helper, WM_APP_TRAY);
    let mut fullscreen = FullscreenMonitor::new(windows.helper, WM_APP_APPBAR);

    let origin = Instant::now();
    let (smtc_tx, smtc_rx) = mpsc::sync_channel(16);
    let smtc = SmtcWorker::spawn_with_wake(smtc_tx, origin, Some(Arc::clone(&wake_cb))).ok();
    let downstream_media: Option<Arc<dyn notchi_lyrics::MediaBackend>> = smtc
        .as_ref()
        .map(|s| Arc::new(s.command_sender()) as Arc<dyn notchi_lyrics::MediaBackend>);

    let consent_ok = config.ui.emotion_config.consent_granted;
    let mut runtime = DaemonRuntime::new(
        data_dir.clone(),
        config.clone(),
        None,
        None,
        false,
        windows.monitor.width_dp(),
        windows.monitor.dpi_scale(),
        consent_ok,
        downstream_media,
    )?;
    // Keep all HTTPS lookups and SQLite polling strictly off the Win32 UI thread (S3, S12).
    runtime.defer_lyrics_retry = true;
    runtime.defer_db_poll = true;

    let (lyrics_tx, lyrics_rx) = mpsc::sync_channel::<LyricsOutcome>(8);
    let lyrics_worker = LyricsWorker::spawn(
        data_dir.clone(),
        runtime.current_lyrics_config(),
        lyrics_tx,
        Arc::clone(&wake_cb),
    )
    .ok();

    let (host_tx, host_rx) = mpsc::sync_channel::<HostJobOutcome>(16);
    let host_worker = HostActionWorker::spawn(
        data_dir.clone(),
        ipc_path.clone(),
        custom_ipc,
        host_tx,
        Arc::clone(&wake_cb),
    )
    .ok();

    let (db_tx, db_rx) = mpsc::sync_channel::<Vec<UsageRecord>>(8);
    let db_worker = resolve_opencode_storage_paths()
        .0
        .and_then(|p| DbPollWorker::spawn(p, db_tx, Arc::clone(&wake_cb)).ok());

    // Strictly disable loopback HTTP IPC when both integrations are disabled (ADR-002).
    let (ipc_tx, ipc_rx) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let mut ipc_server = if config.ipc_needed() {
        match IpcServer::start(
            IpcServerConfig {
                ipc_file: ipc_path.clone(),
                antigravity_enabled: config.antigravity_enabled,
                opencode_enabled: config.opencode_enabled,
                allow_debug_routes: false, // Never expose debug routes in GUI mode!
                on_event: Some(Arc::clone(&wake_cb)),
            },
            ipc_tx,
        ) {
            Ok(srv) => {
                runtime.started_ms = srv.started_ms();
                if let Some(warn) = srv.acl_warning() {
                    tracing::warn!("{warn}");
                }
                Some(srv)
            }
            Err(err) => {
                tracing::warn!(%err, "failed to start loopback IPC server");
                None
            }
        }
    } else {
        None
    };

    // Populate Settings health LEDs immediately at startup off the UI thread (S6).
    if let Some(ref worker) = host_worker {
        let initial_note = ipc_server
            .as_ref()
            .and_then(IpcServer::acl_warning)
            .map(|_| "FAT32/exFAT: no NTFS ACLs (token auth active)".to_owned());
        worker.send(HostJob::RefreshIntegrations {
            last_test_result: initial_note,
        });
    }

    let mut user_visible = true;
    let mut hovering = false;
    let mut last_built_actions = std::collections::BTreeMap::new();
    let mut last_hit_frame: Option<notchi_protocol::HitTestFrame> = None;
    let mut last_was_software = false;
    let mut last_lyrics_track_key: Option<String> = None;
    let mut dirty = true;

    let mut msg = MSG::default();
    let mut running = true;
    while running {
        // SAFETY: Standard non-blocking Win32 message pump.
        while unsafe { PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() } {
            if msg.message == WM_QUIT {
                running = false;
                break;
            }
            // SAFETY: `msg` was just filled by `PeekMessageW` on this UI thread.
            unsafe {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        if !running {
            break;
        }

        // 1. Drain IPC messages.
        while let Ok(dmsg) = ipc_rx.try_recv() {
            runtime.handle_daemon_message(dmsg);
            dirty = true;
        }

        // 2. Drain background OpenCode SQLite usage records (S12).
        while let Ok(records) = db_rx.try_recv() {
            let now_ms = current_epoch_ms();
            for rec in records {
                runtime.push_usage_record(rec, now_ms);
            }
            dirty = true;
        }

        // 3. Drain background hook/integration status outcomes (S6).
        while let Ok(outcome) = host_rx.try_recv() {
            runtime.app_state.integrations = outcome.status;
            dirty = true;
        }

        // 4. Drain SMTC media updates & enqueue background lyrics lookups on track change (S3).
        while let Ok(update) = smtc_rx.try_recv() {
            let now_mono = runtime.now_mono_s();
            let art_rgb = update.artwork.as_ref().map(|a| a.dominant_rgb);
            if let Some(art) = update.artwork {
                renderer.insert_image(art);
            }
            match update.snapshot {
                Some(snap) => {
                    let track_changed =
                        last_lyrics_track_key.as_deref() != Some(snap.track_key.as_str());
                    if track_changed {
                        last_lyrics_track_key = Some(snap.track_key.clone());
                        runtime.app_state.lyrics_lines.clear();
                        runtime.timeline.clear();
                        if !snap.title.trim().is_empty() {
                            if let Some(ref lw) = lyrics_worker {
                                runtime.app_state.lyrics_loading = true;
                                lw.enqueue(
                                    snap.track_key.clone(),
                                    LookupRequest {
                                        app_id: snap.app_id.clone(),
                                        title: snap.title.clone(),
                                        artist: snap.artist.clone(),
                                        album: snap.album.clone().unwrap_or_default(),
                                        duration_s: (snap.duration_s > 0.0)
                                            .then_some(snap.duration_s),
                                        video_id: snap.video_id.clone(),
                                        is_wide_art: notchi_lyrics::is_wide_art(
                                            snap.art_width,
                                            snap.art_height,
                                        ),
                                        art_color_rgb: art_rgb,
                                    },
                                    runtime.current_lyrics_config(),
                                );
                            }
                        } else {
                            runtime.app_state.lyrics_loading = false;
                        }
                    }

                    let tl = Timeline {
                        position_s: snap.position_s,
                        duration_s: snap.duration_s,
                        sampled_at_s: now_mono,
                        playing: snap.is_playing,
                        reported_rate: snap.playback_rate,
                        app_id: snap.app_id.clone(),
                    };
                    runtime.timeline.update_timeline(tl, now_mono);
                    let mut frame = runtime.timeline.evaluate(now_mono);
                    if let Some(rgb) = art_rgb {
                        frame.metadata.art_color_rgb = Some(rgb);
                    }
                    runtime.app_state.update_media(Some(snap), frame, now_mono);
                }
                None => {
                    last_lyrics_track_key = None;
                    runtime.app_state.lyrics_lines.clear();
                    runtime.app_state.lyrics_loading = false;
                    runtime.timeline.clear();
                    runtime
                        .app_state
                        .update_media(None, Default::default(), now_mono);
                }
            }
            dirty = true;
        }

        // 5. Drain async lyrics results (drop stale generation IDs automatically, S3).
        while let Ok(outcome) = lyrics_rx.try_recv() {
            if let Some(ref lw) = lyrics_worker {
                if outcome.generation != lw.current_gen() {
                    continue;
                }
            }
            runtime.apply_lyrics_result(&outcome.track_key, outcome.result);
            dirty = true;
        }

        // 6. Drain Win32 window/tray/hotkey events.
        while let Ok(ev) = win_rx.try_recv() {
            match ev {
                WindowEvent::PointerMoveDip { x, y } => {
                    if !hovering {
                        hovering = true;
                        windows.set_leave_timer(true);
                    }
                    if !runtime.app_state.expanded {
                        let _ = runtime.apply_ui_action(UiAction::Expand);
                    }
                    if let Some(ref hit) = last_hit_frame {
                        runtime.app_state.hovered_zone = match hit.hit_test(x, y) {
                            HitOutcome::Inside(id) => Some(id.0),
                            HitOutcome::Outside => None,
                        };
                    }
                    dirty = true;
                }
                WindowEvent::PointerDownDip { x, y } => {
                    if let Some(ref hit) = last_hit_frame {
                        if let HitOutcome::Inside(id) = hit.hit_test(x, y) {
                            if let Some(action) = last_built_actions.get(&id).cloned() {
                                if matches!(
                                    action,
                                    UiAction::ToggleSetting(SettingToggle::EmotionRemote)
                                ) && !runtime.app_state.settings.emotion_config.remote_enabled
                                    && !runtime.emotion_consent_confirmed
                                {
                                    if confirm_remote_emotion_dialog() {
                                        runtime.emotion_consent_confirmed = true;
                                    } else {
                                        continue;
                                    }
                                }
                                let effects = runtime.apply_ui_action(action);
                                dispatch_win32_effects(
                                    &effects,
                                    &runtime,
                                    &mut config,
                                    portable,
                                    host_worker.as_ref(),
                                    lyrics_worker.as_ref(),
                                );
                                dirty = true;
                            }
                        }
                    }
                }
                WindowEvent::MouseWheelDip { delta_dp } => {
                    let _ = runtime.apply_ui_action(UiAction::ScrollVertical { delta_dp });
                    dirty = true;
                }
                WindowEvent::PointerLeave => {
                    hovering = false;
                    windows.set_leave_timer(false);
                    runtime.app_state.hovered_zone = None;
                    if runtime.app_state.expanded && !runtime.app_state.pinned {
                        let _ = runtime.apply_ui_action(UiAction::Collapse);
                        dirty = true;
                    }
                }
                WindowEvent::LeaveCheckTimer => {
                    if hovering && runtime.app_state.expanded && !runtime.app_state.pinned {
                        let mut pt = POINT::default();
                        let scale = windows.monitor.dpi_scale();
                        // SAFETY: `pt` is a valid stack `POINT` out-pointer.
                        if unsafe { GetCursorPos(&mut pt) }.is_ok() {
                            let lx = (pt.x - windows.origin_x_px) as f32 / scale;
                            let ly = (pt.y - windows.origin_y_px) as f32 / scale;
                            let still_inside = last_hit_frame
                                .as_ref()
                                .is_some_and(|hit| hit.contains_mask(lx, ly));
                            if !still_inside {
                                hovering = false;
                                windows.set_leave_timer(false);
                                let _ = runtime.apply_ui_action(UiAction::Collapse);
                                dirty = true;
                            }
                        }
                    }
                }
                WindowEvent::DisplayChanged | WindowEvent::DpiChanged => {
                    windows.reposition(&runtime.app_state.settings.monitor);
                    renderer.resize(
                        windows.canvas_w_px.max(1) as u32,
                        windows.canvas_h_px.max(1) as u32,
                        windows.monitor.dpi_scale(),
                    );
                    runtime.app_state.screen_w_dp = windows.monitor.width_dp();
                    runtime.app_state.dpi_scale = windows.monitor.dpi_scale();
                    dirty = true;
                }
                WindowEvent::Hotkey => {
                    user_visible = !user_visible;
                    let visible = user_visible && !fullscreen.is_hidden();
                    if !visible {
                        hovering = false;
                        windows.set_leave_timer(false);
                    }
                    windows.set_visible(visible);
                    dirty = true;
                }
                WindowEvent::TrayLeftClick => {
                    let _ = runtime.apply_ui_action(UiAction::ToggleExpand);
                    dirty = true;
                }
                WindowEvent::TrayRightClick => {
                    if let Some(cmd) = tray.show_context_menu(
                        user_visible,
                        runtime.app_state.settings.closed_lyrics_enabled,
                        runtime.app_state.settings.autostart_enabled,
                        runtime.app_state.settings.design_style,
                    ) {
                        match cmd {
                            TrayCommand::ToggleShow => {
                                user_visible = !user_visible;
                                let visible = user_visible && !fullscreen.is_hidden();
                                if !visible {
                                    hovering = false;
                                    windows.set_leave_timer(false);
                                }
                                windows.set_visible(visible);
                            }
                            TrayCommand::ToggleLyrics => {
                                let _ = runtime.apply_ui_action(UiAction::ToggleSetting(
                                    SettingToggle::ClosedLyrics,
                                ));
                                dirty = true;
                            }
                            TrayCommand::StyleGoogle => {
                                let _ = runtime
                                    .apply_ui_action(UiAction::SetDesignStyle(DesignStyle::Google));
                                dirty = true;
                            }
                            TrayCommand::StyleAnthropic => {
                                let _ = runtime.apply_ui_action(UiAction::SetDesignStyle(
                                    DesignStyle::Anthropic,
                                ));
                                dirty = true;
                            }
                            TrayCommand::InstallHooks => {
                                if let Some(ref worker) = host_worker {
                                    worker.send(HostJob::InstallAllHooks {
                                        mode: runtime.app_state.settings.opencode_mode,
                                    });
                                }
                            }
                            TrayCommand::UninstallHooks => {
                                if let Some(ref worker) = host_worker {
                                    worker.send(HostJob::UninstallAllHooks);
                                }
                            }
                            TrayCommand::TestHook => {
                                if let Some(ref worker) = host_worker {
                                    worker.send(HostJob::TestHook);
                                }
                            }
                            TrayCommand::ToggleAutostart => {
                                let _ = runtime.apply_ui_action(UiAction::ToggleSetting(
                                    SettingToggle::Autostart,
                                ));
                                let enabled = runtime.app_state.settings.autostart_enabled;
                                if portable && enabled {
                                    tracing::warn!(
                                        "skipping HKCU Run autostart registration in portable mode"
                                    );
                                } else if let Ok(exe) = std::env::current_exe() {
                                    let _ = set_autostart(enabled, &exe);
                                }
                            }
                            TrayCommand::Quit => {
                                running = false;
                            }
                        }
                    }
                }
                WindowEvent::AppBarNotify { wparam, lparam } => {
                    fullscreen.on_appbar_notification(
                        wparam,
                        windows::Win32::Foundation::LPARAM(lparam),
                        windows.monitor.handle,
                    );
                    let visible = user_visible && !fullscreen.is_hidden();
                    if !visible {
                        hovering = false;
                        windows.set_leave_timer(false);
                    }
                    windows.set_visible(visible);
                }
                WindowEvent::TaskbarCreated => {
                    tray.add_tray_icon();
                    fullscreen.register_appbar();
                }
                WindowEvent::Wake => {
                    dirty = true;
                }
            }
        }

        if let Some(ref dbw) = db_worker {
            dbw.set_active(!runtime.app_state.sm.sessions.is_empty());
        }

        // 7. Advance runtime clock/springs/timeline and render when needed.
        let demand = runtime.tick();
        if dirty || !matches!(demand, notchi_protocol::FrameDemand::Idle) {
            let now_mono = runtime.now_mono_s();
            let local_hour = current_local_hour(current_epoch_ms());
            let built =
                build_scene_with_actions(&runtime.app_state, &renderer, now_mono, local_hour);
            let shrink_now = runtime.app_state.take_shrink_immediate();

            windows.set_keyboard_focus(built.scene.wants_keyboard_focus);
            renderer.sync_glass_mode(config.glass_mode, runtime.app_state.expanded);

            match renderer.render(&built.scene) {
                RenderOutcome::GpuPresented => {
                    // Snap 1/255 alpha hit-mask immediately on shrink transitions or when
                    // recovering from Software DIB mode (ADR-001).
                    if shrink_now
                        || last_was_software
                        || last_hit_frame.as_ref() != Some(&built.scene.hit_test)
                    {
                        windows.upload_hit_mask(&built.scene.hit_test);
                    }
                    last_was_software = false;
                }
                RenderOutcome::SoftwareFrameReady => {
                    windows.upload_software_frame(renderer.software_pixels());
                    last_was_software = true;
                }
            }

            last_hit_frame = Some(built.scene.hit_test);
            last_built_actions = built.actions;
            dirty = false;
        } else if renderer.should_park_gpu() {
            // Two-phase GPU park handoff (ADR-001): render and upload the parked Software DIB
            // frame onto `island` BEFORE dropping the GPU swap chain/device.
            let now_mono = runtime.now_mono_s();
            let local_hour = current_local_hour(current_epoch_ms());
            let built =
                build_scene_with_actions(&runtime.app_state, &renderer, now_mono, local_hour);
            if renderer.prepare_park_software_frame(&built.scene) {
                windows.upload_software_frame(renderer.software_pixels());
                last_was_software = true;
                renderer.finish_park_gpu();
                last_hit_frame = Some(built.scene.hit_test);
                last_built_actions = built.actions;
            }
        }

        let wait_ms = compute_wait_timeout_ms(dirty, demand, runtime.now_mono_s());
        // SAFETY: Waits on the UI thread message queue with no handle array; `MWMO_INPUTAVAILABLE`
        // wakes immediately even for messages queued during the frame render.
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }

    windows.set_leave_timer(false);
    if let Some(ref mut srv) = ipc_server {
        srv.shutdown();
    }
    let _ = (smtc, lyrics_worker, host_worker, db_worker);
    let _ = NotchiState::Idle;
    Ok(())
}

/// Computes the `MsgWaitForMultipleObjects` timeout honoring `FrameDemand`.
/// Caps idle/future waits at `250 ms` so background IPC/SMTC queues stay responsive.
fn compute_wait_timeout_ms(
    dirty: bool,
    demand: notchi_protocol::FrameDemand,
    now_mono_s: f64,
) -> u32 {
    const MAX_IDLE_WAIT_MS: u32 = 250;
    if dirty {
        return 0;
    }
    match demand {
        notchi_protocol::FrameDemand::Animate { fps } => {
            (1000 / u32::from(fps.clamp(1, 120))).clamp(8, 1000)
        }
        notchi_protocol::FrameDemand::WakeAt { mono_s } => {
            let rem_s = (mono_s - now_mono_s).max(0.0);
            ((rem_s * 1000.0).ceil() as u32).clamp(1, MAX_IDLE_WAIT_MS)
        }
        notchi_protocol::FrameDemand::Idle => MAX_IDLE_WAIT_MS,
    }
}

fn acquire_singleton() -> Result<SingletonGuard, String> {
    // SAFETY: Creates a per-session named mutex ensuring single desktop instance.
    let handle = unsafe { CreateMutexW(None, false, w!("Local\\NotchiWinSingleton")) }
        .map_err(|e| format!("CreateMutexW failed: {e}"))?;
    let err = unsafe { GetLastError() };
    if err == ERROR_ALREADY_EXISTS {
        // SAFETY: `handle` was returned by `CreateMutexW` and is not wrapped by `SingletonGuard`.
        unsafe {
            let _ = CloseHandle(handle);
        }
        return Err("notchi-win is already running".to_owned());
    }
    Ok(SingletonGuard(handle))
}

fn confirm_remote_emotion_dialog() -> bool {
    // SAFETY: Standard synchronous Win32 consent prompt with static UTF-16 literals.
    let choice = unsafe {
        MessageBoxW(
            None,
            w!("Enable remote LLM emotion analysis?\n\nThis sends truncated prompt snippets to your configured HTTPS endpoint. You can disable this anytime in Settings."),
            w!("notchi-win Privacy Consent"),
            MB_YESNO | MB_ICONQUESTION,
        )
    };
    choice == IDYES
}

fn dispatch_win32_effects(
    effects: &[HostEffect],
    runtime: &DaemonRuntime,
    config: &mut AppConfig,
    portable: bool,
    host_worker: Option<&HostActionWorker>,
    lyrics_worker: Option<&LyricsWorker>,
) {
    for eff in effects {
        match eff {
            HostEffect::JumpToWindow(key) => {
                let rec = runtime.app_state.sm.sessions.get(key);
                let pid = rec.and_then(|r| r.hook_pid);
                let hint = rec.map(|r| r.workspace_label.as_str());
                let _ = focus_agent_window(pid, hint);
            }
            HostEffect::FocusBrowser => {
                if let Some(ref media) = runtime.app_state.media {
                    let _ = focus_browser_window(&media.app_id, &media.title);
                }
            }
            HostEffect::PlaySound(kind) => play_chime(kind),
            HostEffect::SetAutostart(enabled) => {
                if portable && *enabled {
                    tracing::warn!("skipping HKCU Run autostart registration in portable mode");
                } else if let Ok(exe) = std::env::current_exe() {
                    let _ = set_autostart(*enabled, &exe);
                }
            }
            HostEffect::RetryLyrics => {
                if let (Some(lw), Some(snap)) = (lyrics_worker, runtime.app_state.media.clone()) {
                    lw.enqueue(
                        snap.track_key,
                        LookupRequest {
                            app_id: snap.app_id,
                            title: snap.title,
                            artist: snap.artist,
                            album: snap.album.unwrap_or_default(),
                            duration_s: (snap.duration_s > 0.0).then_some(snap.duration_s),
                            video_id: snap.video_id,
                            is_wide_art: notchi_lyrics::is_wide_art(
                                snap.art_width,
                                snap.art_height,
                            ),
                            art_color_rgb: None,
                        },
                        runtime.current_lyrics_config(),
                    );
                }
            }
            HostEffect::InstallAntigravityHooks => {
                if let Some(worker) = host_worker {
                    worker.send(HostJob::InstallAntigravityHooks {
                        mode: runtime.app_state.settings.opencode_mode,
                    });
                }
            }
            HostEffect::UninstallAntigravityHooks => {
                if let Some(worker) = host_worker {
                    worker.send(HostJob::UninstallAntigravityHooks);
                }
            }
            HostEffect::UninstallOpenCodePlugin => {
                if let Some(worker) = host_worker {
                    worker.send(HostJob::UninstallOpenCodePlugin);
                }
            }
            HostEffect::InstallOpenCodePlugin(mode) => {
                if let Some(worker) = host_worker {
                    worker.send(HostJob::InstallOpenCodePlugin { mode: *mode });
                }
            }
            HostEffect::TestHook => {
                if let Some(worker) = host_worker {
                    worker.send(HostJob::TestHook);
                }
            }
            HostEffect::MediaCommand(cmd) => {
                if matches!(
                    cmd,
                    MediaCommand::SeekLine(_) | MediaCommand::SeekSeconds(_)
                ) {
                    // Handled in DaemonRuntime::handle_media_command already.
                }
            }
            HostEffect::PersistSettings => {
                config.ui = runtime.app_state.settings.clone();
                let _ = config.save_to_dir(&runtime.data_dir);
            }
            _ => {}
        }
    }
}
