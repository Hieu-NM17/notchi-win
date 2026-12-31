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

use notchi_agents::{
    collect_usage_from_db, resolve_opencode_storage_paths, scan_legacy_storage_dir,
    AntigravityUsageScanner,
};
use notchi_lyrics::{
    DiskCacheStore, LookupRequest, LookupResult, LyricsService, SystemClock, Timeline,
};
use notchi_protocol::{AgentProvider, HitOutcome, MediaCommand, NotchiState, UsageRecord};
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
/// cancel-stale (S3). Coalesces rapid skips for `350 ms` here so `svc.lookup` always runs
/// with `negative_debounce_s = 0.0` (never silently aborting single-shot lookups!).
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
                let mut init_cfg = initial_cfg;
                init_cfg.cache.negative_debounce_s = 0.0;
                let mut svc = LyricsService::new(
                    init_cfg,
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
                    let Some(mut job) = job else {
                        continue;
                    };
                    // Coalesce rapid track skips for 350 ms on automatic track changes.
                    if !job.req.force_refresh {
                        let deadline = Instant::now() + Duration::from_millis(350);
                        let mut superseded = false;
                        if let Ok(mut slot) = lock.lock() {
                            while !stop_bg.load(Ordering::Acquire) {
                                if slot.is_some() {
                                    superseded = true;
                                    break;
                                }
                                let rem = deadline.saturating_duration_since(Instant::now());
                                if rem.is_zero() {
                                    break;
                                }
                                match cvar.wait_timeout(slot, rem) {
                                    Ok((next, _)) => slot = next,
                                    Err(_) => return,
                                }
                            }
                        }
                        if stop_bg.load(Ordering::Acquire) {
                            break;
                        }
                        if superseded {
                            continue;
                        }
                    }
                    if job.generation != latest_bg.load(Ordering::Acquire) {
                        continue;
                    }
                    // Debouncing is performed by the worker coalesce loop above; disabling
                    // `negative_debounce_s` prevents `LyricsService::lookup` from aborting at t=0.
                    job.cfg.cache.negative_debounce_s = 0.0;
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
    toast_ok: bool,
    toast_message: Option<String>,
    uninstalled_providers: Vec<AgentProvider>,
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
                let mut ag_feedback: Option<(bool, String)> = None;
                let mut oc_feedback: Option<(bool, String)> = None;

                while let Ok(job) = rx.recv() {
                    if stop_bg.load(Ordering::Acquire) {
                        break;
                    }
                    let mut toast_ok = true;
                    let mut toast_message: Option<String> = None;
                    let mut uninstalled_providers: Vec<AgentProvider> = Vec::new();

                    match job {
                        HostJob::RefreshIntegrations { last_test_result } => {
                            if last_test_result.is_some() {
                                last_test = last_test_result;
                            }
                        }
                        HostJob::InstallAllHooks { mode } => {
                            last_test = None;
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                // GUI Install/Repair passes `force = true` for `notchi-win.js` so
                                // older/portable installs always repair cleanly.
                                match run_install_hooks_with_ipc(
                                    &hook_exe,
                                    None,
                                    Some(&data_dir),
                                    None,
                                    mode,
                                    notchi_agents::HookPlatform::Windows,
                                    false,
                                    false,
                                    true,
                                    custom_ipc.as_deref(),
                                ) {
                                    Ok(_) => {
                                        ag_feedback =
                                            Some((true, "Installed / repaired".to_owned()));
                                        oc_feedback =
                                            Some((true, "Installed / repaired".to_owned()));
                                        toast_message =
                                            Some("Hooks & plugin installed / repaired".to_owned());
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "InstallAllHooks failed");
                                        toast_ok = false;
                                        let msg = format!("Install error: {err}");
                                        ag_feedback = Some((false, msg.clone()));
                                        oc_feedback = Some((false, msg.clone()));
                                        toast_message = Some(msg);
                                    }
                                }
                            } else {
                                toast_ok = false;
                                let msg = "Hook executable missing".to_owned();
                                ag_feedback = Some((false, msg.clone()));
                                oc_feedback = Some((false, msg.clone()));
                                toast_message = Some(msg);
                            }
                        }
                        HostJob::InstallAntigravityHooks { mode } => {
                            last_test = None;
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                match run_install_hooks_with_ipc(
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
                                    Ok(_) => {
                                        ag_feedback =
                                            Some((true, "Antigravity hooks installed".to_owned()));
                                        toast_message = Some(
                                            "Antigravity hooks installed / repaired".to_owned(),
                                        );
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "InstallAntigravityHooks failed");
                                        toast_ok = false;
                                        let msg = format!("AG install error: {err}");
                                        ag_feedback = Some((false, msg.clone()));
                                        toast_message = Some(msg);
                                    }
                                }
                            } else {
                                toast_ok = false;
                                let msg = "Hook executable missing".to_owned();
                                ag_feedback = Some((false, msg.clone()));
                                toast_message = Some(msg);
                            }
                        }
                        HostJob::UninstallAntigravityHooks => {
                            last_test = None;
                            match run_uninstall_antigravity_hooks(None, Some(&data_dir)) {
                                Ok(_) => {
                                    uninstalled_providers.push(AgentProvider::Antigravity);
                                    ag_feedback = Some((true, "Uninstalled".to_owned()));
                                    toast_message =
                                        Some("Antigravity hooks uninstalled".to_owned());
                                }
                                Err(err) => {
                                    tracing::warn!(%err, "UninstallAntigravityHooks failed");
                                    toast_ok = false;
                                    let msg = format!("AG uninstall error: {err}");
                                    ag_feedback = Some((false, msg.clone()));
                                    toast_message = Some(msg);
                                }
                            }
                        }
                        HostJob::UninstallOpenCodePlugin => {
                            match run_uninstall_opencode_plugin(None, Some(&data_dir), None, true) {
                                Ok(_) => {
                                    uninstalled_providers.push(AgentProvider::OpenCode);
                                    oc_feedback = Some((true, "Uninstalled".to_owned()));
                                    toast_message = Some("OpenCode plugin uninstalled".to_owned());
                                }
                                Err(err) => {
                                    tracing::warn!(%err, "UninstallOpenCodePlugin failed");
                                    toast_ok = false;
                                    let msg = format!("OC uninstall error: {err}");
                                    oc_feedback = Some((false, msg.clone()));
                                    toast_message = Some(msg);
                                }
                            }
                        }
                        HostJob::UninstallAllHooks => {
                            last_test = None;
                            match run_uninstall_hooks(None, Some(&data_dir), None, true) {
                                Ok(_) => {
                                    uninstalled_providers.push(AgentProvider::Antigravity);
                                    uninstalled_providers.push(AgentProvider::OpenCode);
                                    ag_feedback = Some((true, "Uninstalled".to_owned()));
                                    oc_feedback = Some((true, "Uninstalled".to_owned()));
                                    toast_message = Some("Hooks & plugin uninstalled".to_owned());
                                }
                                Err(err) => {
                                    tracing::warn!(%err, "UninstallAllHooks failed");
                                    toast_ok = false;
                                    let msg = format!("Uninstall error: {err}");
                                    ag_feedback = Some((false, msg.clone()));
                                    oc_feedback = Some((false, msg.clone()));
                                    toast_message = Some(msg);
                                }
                            }
                        }
                        HostJob::InstallOpenCodePlugin { mode } => {
                            if let Some(hook_exe) = resolve_or_extract_hook_exe(&data_dir) {
                                match run_install_hooks_with_ipc(
                                    &hook_exe,
                                    None,
                                    Some(&data_dir),
                                    None,
                                    mode,
                                    notchi_agents::HookPlatform::Windows,
                                    true,
                                    false,
                                    true,
                                    custom_ipc.as_deref(),
                                ) {
                                    Ok(_) => {
                                        oc_feedback =
                                            Some((true, "OpenCode plugin installed".to_owned()));
                                        toast_message =
                                            Some("OpenCode plugin installed / repaired".to_owned());
                                    }
                                    Err(err) => {
                                        tracing::warn!(%err, "InstallOpenCodePlugin failed");
                                        toast_ok = false;
                                        let msg = format!("OC install error: {err}");
                                        oc_feedback = Some((false, msg.clone()));
                                        toast_message = Some(msg);
                                    }
                                }
                            } else {
                                toast_ok = false;
                                let msg = "Hook executable missing".to_owned();
                                oc_feedback = Some((false, msg.clone()));
                                toast_message = Some(msg);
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
                                        toast_ok = ok;
                                        last_test = Some(msg.clone());
                                        ag_feedback = Some((ok, msg.clone()));
                                        toast_message = Some(format!("Hook test: {msg}"));
                                    }
                                    Err(err) => {
                                        let msg = format!("Fail: {err}");
                                        toast_ok = false;
                                        last_test = Some(msg.clone());
                                        ag_feedback = Some((false, msg.clone()));
                                        toast_message = Some(format!("Hook test {msg}"));
                                    }
                                }
                            } else {
                                let msg = "Fail: hook executable missing".to_owned();
                                toast_ok = false;
                                last_test = Some(msg.clone());
                                ag_feedback = Some((false, msg.clone()));
                                toast_message = Some(format!("Hook test {msg}"));
                            }
                        }
                    }

                    let mut status = query_integration_status(
                        None,
                        Some(&data_dir),
                        None,
                        custom_ipc.as_deref(),
                        last_test.clone(),
                    );
                    status.antigravity_busy = None;
                    status.opencode_busy = None;
                    status.antigravity_feedback = ag_feedback.clone();
                    status.opencode_feedback = oc_feedback.clone();
                    if result_tx
                        .try_send(HostJobOutcome {
                            status,
                            toast_ok,
                            toast_message,
                            uninstalled_providers,
                        })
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

struct UsagePollBatch {
    pricing_cache_json: Option<String>,
    records: Vec<UsageRecord>,
}

/// Dedicated background historical + live usage poller scanning:
/// - `token-monitor`'s `pricing-cache.json` (if installed)
/// - Antigravity `transcript.jsonl` history (`~/.gemini/*/brain/**`)
/// - OpenCode SQLite `opencode.db` and legacy JSON `storage/` directories.
struct UsagePollWorker {
    active_sessions: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl UsagePollWorker {
    fn spawn(
        db_path: Option<PathBuf>,
        legacy_storage_dir: Option<PathBuf>,
        result_tx: mpsc::SyncSender<UsagePollBatch>,
        wake: WakeCb,
    ) -> std::io::Result<Self> {
        let active_sessions = Arc::new(AtomicBool::new(false));
        let active_bg = Arc::clone(&active_sessions);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);

        let handle = thread::Builder::new()
            .name("notchi-usage-poll".to_owned())
            .spawn(move || {
                const HISTORY_WINDOW_MS: u64 = 32 * 24 * 60 * 60 * 1_000;
                let db = db_path.map(SystemSqliteDb::open);
                let mut ag_scanner = AntigravityUsageScanner::new();
                let mut oc_last_seen_ms: u64 = 0;
                let mut legacy_scanned_mtime: Option<std::time::SystemTime> = None;
                let mut pricing_mtime: Option<std::time::SystemTime> = None;

                let home_dir = std::env::var_os("USERPROFILE")
                    .or_else(|| std::env::var_os("HOME"))
                    .filter(|v| !v.is_empty())
                    .map(PathBuf::from);
                let pricing_path = home_dir.as_ref().map(|h| {
                    h.join(".gemini")
                        .join("antigravity")
                        .join("sidecar_data")
                        .join("token-monitor")
                        .join("panel")
                        .join("pricing-cache.json")
                });

                while !stop_bg.load(Ordering::Acquire) {
                    let now_ms = current_epoch_ms();
                    let min_ts_ms = now_ms.saturating_sub(HISTORY_WINDOW_MS);
                    let mut batch_records: Vec<UsageRecord> = Vec::new();
                    let mut pricing_cache_json: Option<String> = None;

                    // 1. Optional token-monitor pricing-cache.json
                    if let Some(ref p_path) = pricing_path {
                        if let Ok(meta) = std::fs::metadata(p_path) {
                            let mod_t = meta.modified().ok();
                            if meta.is_file()
                                && meta.len() <= 2 * 1024 * 1024
                                && mod_t != pricing_mtime
                            {
                                if let Ok(raw) = std::fs::read_to_string(p_path) {
                                    pricing_cache_json = Some(raw);
                                    pricing_mtime = mod_t;
                                }
                            }
                        }
                    }

                    // 2. Antigravity historical + live transcript.jsonl usage (token-monitor format)
                    let ag_recs = ag_scanner.scan_default_dirs(min_ts_ms);
                    batch_records.extend(ag_recs);

                    // 3. OpenCode SQLite opencode.db
                    if let Some(ref sqlite) = db {
                        let query_since = oc_last_seen_ms.max(min_ts_ms);
                        if let Ok(oc_recs) = collect_usage_from_db(sqlite, query_since) {
                            for r in &oc_recs {
                                if r.ts_ms > oc_last_seen_ms {
                                    oc_last_seen_ms = r.ts_ms;
                                }
                            }
                            batch_records.extend(oc_recs);
                        }
                    }

                    // 4. OpenCode legacy JSON storage directory fallback (scanned on startup or mtime change)
                    if let Some(ref legacy_dir) = legacy_storage_dir {
                        if legacy_dir.is_dir() {
                            let dir_mtime = std::fs::metadata(legacy_dir)
                                .and_then(|m| m.modified())
                                .ok();
                            if legacy_scanned_mtime.is_none() || dir_mtime != legacy_scanned_mtime {
                                if let Ok(leg_recs) = scan_legacy_storage_dir(legacy_dir) {
                                    for r in leg_recs {
                                        if r.ts_ms == 0 || r.ts_ms >= min_ts_ms {
                                            batch_records.push(r);
                                        }
                                    }
                                    legacy_scanned_mtime = dir_mtime;
                                }
                            }
                        }
                    }

                    if (pricing_cache_json.is_some() || !batch_records.is_empty())
                        && result_tx
                            .try_send(UsagePollBatch {
                                pricing_cache_json,
                                records: batch_records,
                            })
                            .is_ok()
                    {
                        wake();
                    }

                    let interval = if active_bg.load(Ordering::Relaxed) {
                        Duration::from_secs(5)
                    } else {
                        Duration::from_secs(20)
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

impl Drop for UsagePollWorker {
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

    let (usage_tx, usage_rx) = mpsc::sync_channel::<UsagePollBatch>(8);
    let (oc_db_path, oc_legacy_dir) = resolve_opencode_storage_paths();
    let usage_worker =
        UsagePollWorker::spawn(oc_db_path, oc_legacy_dir, usage_tx, Arc::clone(&wake_cb)).ok();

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
    let mut last_lyrics_had_duration = false;
    let mut last_lyrics_was_wide = false;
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

        // 2. Drain background historical + live usage batches (Antigravity transcript + OpenCode DB/legacy + pricing).
        while let Ok(batch) = usage_rx.try_recv() {
            if let Some(raw_pricing) = batch.pricing_cache_json {
                let _ = runtime
                    .app_state
                    .pricing
                    .merge_token_monitor_cache_json(&raw_pricing);
            }
            let now_ms = current_epoch_ms();
            for rec in batch.records {
                runtime.push_usage_record(rec, now_ms);
            }
            dirty = true;
        }

        // 3. Drain background hook/integration status outcomes (S6).
        while let Ok(outcome) = host_rx.try_recv() {
            runtime.app_state.integrations = outcome.status;
            for provider in outcome.uninstalled_providers {
                runtime.app_state.purge_provider_sessions(provider);
            }
            if let Some(msg) = outcome.toast_message {
                runtime.app_state.set_status_toast(
                    outcome.toast_ok,
                    false,
                    msg,
                    runtime.now_mono_s(),
                    4.0,
                );
            }
            dirty = true;
        }

        // 4. Drain SMTC media updates & enqueue background lyrics lookups on track change
        // or when YouTube populates duration/16:9 thumbnail shortly after track transition (S3).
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
                    let wide_now = notchi_lyrics::is_wide_art(snap.art_width, snap.art_height);
                    let late_enrich = !track_changed
                        && runtime.app_state.lyrics_lines.is_empty()
                        && !runtime.app_state.lyrics_loading
                        && ((!last_lyrics_had_duration && snap.duration_s >= 30.0)
                            || (!last_lyrics_was_wide && wide_now));
                    if track_changed || late_enrich {
                        last_lyrics_track_key = Some(snap.track_key.clone());
                        last_lyrics_had_duration = snap.duration_s >= 30.0;
                        last_lyrics_was_wide = wide_now;
                        if track_changed {
                            runtime.app_state.lyrics_lines.clear();
                            runtime.timeline.clear();
                        }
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
                                        is_wide_art: wide_now,
                                        art_color_rgb: art_rgb,
                                        force_refresh: false,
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
                    last_lyrics_had_duration = false;
                    last_lyrics_was_wide = false;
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
                                    let now_mono = runtime.now_mono_s();
                                    runtime.app_state.integrations.antigravity_busy =
                                        Some("Installing / repairing hooks…".to_owned());
                                    runtime.app_state.integrations.opencode_busy =
                                        Some("Installing / repairing plugin…".to_owned());
                                    runtime.app_state.integrations.last_test_hook_result = None;
                                    runtime.app_state.set_status_toast(
                                        true,
                                        true,
                                        "Installing hooks & plugin…",
                                        now_mono,
                                        15.0,
                                    );
                                    dirty = true;
                                    worker.send(HostJob::InstallAllHooks {
                                        mode: runtime.app_state.settings.opencode_mode,
                                    });
                                }
                            }
                            TrayCommand::UninstallHooks => {
                                if let Some(ref worker) = host_worker {
                                    let now_mono = runtime.now_mono_s();
                                    runtime.app_state.integrations.antigravity_busy =
                                        Some("Uninstalling hooks…".to_owned());
                                    runtime.app_state.integrations.opencode_busy =
                                        Some("Uninstalling plugin…".to_owned());
                                    runtime.app_state.integrations.last_test_hook_result = None;
                                    runtime
                                        .app_state
                                        .purge_provider_sessions(AgentProvider::Antigravity);
                                    runtime
                                        .app_state
                                        .purge_provider_sessions(AgentProvider::OpenCode);
                                    runtime.app_state.set_status_toast(
                                        true,
                                        true,
                                        "Uninstalling hooks & plugin…",
                                        now_mono,
                                        15.0,
                                    );
                                    dirty = true;
                                    worker.send(HostJob::UninstallAllHooks);
                                }
                            }
                            TrayCommand::TestHook => {
                                if let Some(ref worker) = host_worker {
                                    let now_mono = runtime.now_mono_s();
                                    runtime.app_state.integrations.antigravity_busy =
                                        Some("Testing hook…".to_owned());
                                    runtime.app_state.set_status_toast(
                                        true,
                                        true,
                                        "Running hook self-test…",
                                        now_mono,
                                        15.0,
                                    );
                                    dirty = true;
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

        if let Some(ref uw) = usage_worker {
            uw.set_active(!runtime.app_state.sm.sessions.is_empty());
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
    let _ = (smtc, lyrics_worker, host_worker, usage_worker);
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
                            art_color_rgb: runtime.app_state.active_lyric.metadata.art_color_rgb,
                            force_refresh: true,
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
