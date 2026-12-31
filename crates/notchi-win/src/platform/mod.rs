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
use std::sync::{mpsc, Arc};
use std::time::Instant;

use notchi_lyrics::Timeline;
use notchi_protocol::{HitOutcome, MediaCommand, NotchiState};
use notchi_ui::{build_scene_with_actions, HostEffect, SettingToggle, UiAction};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE, POINT};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, GetCursorPos, MessageBoxW, MsgWaitForMultipleObjectsEx, PeekMessageW,
    TranslateMessage, IDYES, MB_ICONQUESTION, MB_YESNO, MSG, MWMO_INPUTAVAILABLE, PM_REMOVE,
    QS_ALLINPUT, WM_QUIT,
};

use crate::config::{current_epoch_ms, resolve_effective_ipc_path, AppConfig};
use crate::runtime::{
    current_local_hour, resolve_or_extract_hook_exe, run_install_hooks_with_ipc, run_test_hook,
    DaemonRuntime,
};
use crate::server::{IpcServer, IpcServerConfig, CHANNEL_CAPACITY};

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

/// Runs the native Win32 desktop island message loop.
pub fn run_gui(data_dir: PathBuf, mut config: AppConfig, portable: bool) -> Result<(), String> {
    let _singleton = acquire_singleton()?;
    let _ = std::fs::create_dir_all(&data_dir);
    let ipc_path = resolve_effective_ipc_path(&data_dir, portable);

    let (win_tx, win_rx) = mpsc::channel::<WindowEvent>();
    let mut windows = OverlayWindows::create(&config.ui.monitor, win_tx)?;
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
    let smtc = SmtcWorker::spawn(smtc_tx, origin).ok();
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

    // Strictly disable loopback HTTP IPC when both integrations are disabled (ADR-002).
    let (ipc_tx, ipc_rx) = mpsc::sync_channel(CHANNEL_CAPACITY);
    let mut ipc_server = if config.ipc_needed() {
        match IpcServer::start(
            IpcServerConfig {
                ipc_file: ipc_path.clone(),
                antigravity_enabled: config.antigravity_enabled,
                opencode_enabled: config.opencode_enabled,
                allow_debug_routes: false, // Never expose debug routes in GUI mode!
            },
            ipc_tx,
        ) {
            Ok(srv) => {
                runtime.started_ms = srv.started_ms();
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

    let mut user_visible = true;
    let mut hovering = false;
    let mut last_built_actions = std::collections::BTreeMap::new();
    let mut last_hit_frame: Option<notchi_protocol::HitTestFrame> = None;
    let mut last_was_software = false;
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

        // 2. Drain SMTC media updates.
        while let Ok(update) = smtc_rx.try_recv() {
            let now_mono = runtime.now_mono_s();
            let art_rgb = update.artwork.as_ref().map(|a| a.dominant_rgb);
            if let Some(art) = update.artwork {
                renderer.insert_image(art);
            }
            match update.snapshot {
                Some(snap) => {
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
                    runtime.timeline.clear();
                    runtime
                        .app_state
                        .update_media(None, Default::default(), now_mono);
                }
            }
            dirty = true;
        }

        // 3. Drain Win32 window/tray/hotkey events.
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
                                    &windows,
                                    portable,
                                    &ipc_path,
                                );
                                dirty = true;
                            }
                        }
                    }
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
                            TrayCommand::InstallHooks => {
                                let hook_exe = resolve_or_extract_hook_exe(&data_dir);
                                let custom_ipc = portable.then_some(ipc_path.as_path());
                                let _ = run_install_hooks_with_ipc(
                                    &hook_exe,
                                    None,
                                    Some(&data_dir),
                                    None,
                                    runtime.app_state.settings.opencode_mode,
                                    notchi_agents::HookPlatform::Windows,
                                    false,
                                    false,
                                    false,
                                    custom_ipc,
                                );
                            }
                            TrayCommand::TestHook => {
                                let hook_exe = resolve_or_extract_hook_exe(&data_dir);
                                let _ = run_test_hook(&hook_exe, Some(&ipc_path), false);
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

        // 4. Advance runtime clock/springs/timeline and render when needed.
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
    let _ = smtc;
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
    windows: &OverlayWindows,
    portable: bool,
    ipc_path: &std::path::Path,
) {
    let _ = windows;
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
            HostEffect::InstallAntigravityHooks => {
                let hook_exe = resolve_or_extract_hook_exe(&runtime.data_dir);
                let _ = run_install_hooks_with_ipc(
                    &hook_exe,
                    None,
                    Some(&runtime.data_dir),
                    None,
                    runtime.app_state.settings.opencode_mode,
                    notchi_agents::HookPlatform::Windows,
                    false,
                    true,
                    false,
                    None,
                );
            }
            HostEffect::UninstallAntigravityHooks => {
                let _ =
                    crate::runtime::run_uninstall_hooks(None, Some(&runtime.data_dir), None, false);
            }
            HostEffect::InstallOpenCodePlugin(mode) => {
                let hook_exe = resolve_or_extract_hook_exe(&runtime.data_dir);
                let custom_ipc = portable.then_some(ipc_path);
                let _ = run_install_hooks_with_ipc(
                    &hook_exe,
                    None,
                    Some(&runtime.data_dir),
                    None,
                    *mode,
                    notchi_agents::HookPlatform::Windows,
                    true,
                    false,
                    false,
                    custom_ipc,
                );
            }
            HostEffect::TestHook => {
                let hook_exe = resolve_or_extract_hook_exe(&runtime.data_dir);
                let _ = run_test_hook(&hook_exe, Some(ipc_path), false);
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
