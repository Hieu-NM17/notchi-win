//! Event-driven fullscreen auto-hide detector (`ABM_NEW` AppBar without `ABM_SETPOS`,
//! `SHQueryUserNotificationState`, and per-monitor culprit HWND tracking, ADR-001).

use std::mem::size_of;

use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, HMONITOR, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Shell::{
    SHAppBarMessage, SHQueryUserNotificationState, ABM_NEW, ABM_REMOVE, APPBARDATA,
    QUNS_ACCEPTS_NOTIFICATIONS, QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetForegroundWindow, GetWindowLongW, GetWindowRect, IsWindow, IsWindowVisible,
    IsZoomed, GWL_STYLE, WS_CAPTION, WS_THICKFRAME,
};

/// Tracks fullscreen state on the overlay's target monitor without reserving desktop space.
pub struct FullscreenMonitor {
    helper_hwnd: HWND,
    appbar_registered: bool,
    callback_msg: u32,
    culprit_hwnd: Option<HWND>,
    is_fullscreen: bool,
}

impl FullscreenMonitor {
    /// Registers an event-only AppBar (`ABM_NEW`, never `ABM_SETPOS`) tied to `helper_hwnd`.
    pub fn new(helper_hwnd: HWND, callback_msg: u32) -> Self {
        let mut s = Self {
            helper_hwnd,
            appbar_registered: false,
            callback_msg,
            culprit_hwnd: None,
            is_fullscreen: false,
        };
        s.register_appbar();
        s
    }

    /// Re-registers the AppBar after `TaskbarCreated`.
    pub fn register_appbar(&mut self) {
        let mut abd = APPBARDATA {
            cbSize: u32::try_from(size_of::<APPBARDATA>()).unwrap_or(0),
            hWnd: self.helper_hwnd,
            uCallbackMessage: self.callback_msg,
            ..Default::default()
        };
        // SAFETY: `abd` is fully initialized with `cbSize` and a live helper HWND;
        // strictly uses `ABM_NEW` and never `ABM_SETPOS` (never shrinks work area).
        let ok = unsafe { SHAppBarMessage(ABM_NEW, &mut abd) };
        self.appbar_registered = ok != 0;
    }

    /// Unregisters the AppBar cleanly.
    pub fn unregister(&mut self) {
        if self.appbar_registered {
            let mut abd = APPBARDATA {
                cbSize: u32::try_from(size_of::<APPBARDATA>()).unwrap_or(0),
                hWnd: self.helper_hwnd,
                ..Default::default()
            };
            // SAFETY: Unregisters the previously registered AppBar HWND.
            unsafe {
                let _ = SHAppBarMessage(ABM_REMOVE, &mut abd);
            }
            self.appbar_registered = false;
        }
    }

    /// Handles `ABN_FULLSCREENAPP` (`lparam != 0` entering fullscreen).
    pub fn on_appbar_notification(&mut self, wparam: usize, lparam: LPARAM, target_mon: HMONITOR) {
        // ABN_FULLSCREENAPP == 2
        if wparam == 2 {
            let entering = lparam.0 != 0;
            if entering {
                let _ = self.evaluate(target_mon);
            } else {
                self.culprit_hwnd = None;
                self.is_fullscreen = false;
            }
        }
    }

    /// Evaluates whether a fullscreen app currently covers `target_mon`, caching the culprit HWND.
    pub fn evaluate(&mut self, target_mon: HMONITOR) -> bool {
        // If our cached culprit is still alive, visible, and covering `target_mon`, stay hidden.
        if let Some(culprit) = self.culprit_hwnd {
            if is_hwnd_fullscreen_on_monitor(culprit, target_mon) {
                self.is_fullscreen = true;
                return true;
            }
            self.culprit_hwnd = None;
        }

        // Check foreground window geometry on the target monitor.
        // SAFETY: `GetForegroundWindow` has no preconditions.
        let fg = unsafe { GetForegroundWindow() };
        if !fg.0.is_null() && is_hwnd_fullscreen_on_monitor(fg, target_mon) {
            self.culprit_hwnd = Some(fg);
            self.is_fullscreen = true;
            return true;
        }

        // Consult Shell notification state (D3D fullscreen / presentation / busy).
        // SAFETY: `SHQueryUserNotificationState` takes no raw pointers.
        if let Ok(state) = unsafe { SHQueryUserNotificationState() } {
            if state == QUNS_RUNNING_D3D_FULL_SCREEN || state == QUNS_BUSY {
                if !fg.0.is_null() && !is_excluded_shell_hwnd(fg) {
                    // Only hide when the fullscreen/busy foreground app sits on our monitor.
                    // SAFETY: `MonitorFromWindow` accepts any valid HWND.
                    let fg_mon = unsafe { MonitorFromWindow(fg, MONITOR_DEFAULTTONEAREST) };
                    if fg_mon == target_mon {
                        self.culprit_hwnd = Some(fg);
                        self.is_fullscreen = true;
                        return true;
                    }
                }
            } else if state == QUNS_ACCEPTS_NOTIFICATIONS {
                self.is_fullscreen = false;
                return false;
            }
        }

        self.is_fullscreen = false;
        false
    }

    /// Returns cached fullscreen status.
    #[must_use]
    pub const fn is_hidden(&self) -> bool {
        self.is_fullscreen
    }
}

impl Drop for FullscreenMonitor {
    fn drop(&mut self) {
        self.unregister();
    }
}

fn is_excluded_shell_class(class_name: &str) -> bool {
    class_name.eq_ignore_ascii_case("Progman")
        || class_name.eq_ignore_ascii_case("WorkerW")
        || class_name == "#32769"
        || class_name.eq_ignore_ascii_case("Shell_TrayWnd")
        || class_name.eq_ignore_ascii_case("Shell_SecondaryTrayWnd")
}

fn is_excluded_shell_hwnd(hwnd: HWND) -> bool {
    if hwnd.0.is_null() {
        return true;
    }
    let mut class_buf = [0u16; 64];
    // SAFETY: `GetClassNameW` writes at most `class_buf.len()` UTF-16 code units and returns 0 on error.
    let len = unsafe { GetClassNameW(hwnd, &mut class_buf) };
    if len <= 0 {
        return false;
    }
    let count = usize::try_from(len).unwrap_or(0).min(class_buf.len());
    let name = String::from_utf16_lossy(&class_buf[..count]);
    is_excluded_shell_class(&name)
}

fn is_hwnd_fullscreen_on_monitor(hwnd: HWND, target_mon: HMONITOR) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    // SAFETY: `IsWindow`, `IsWindowVisible`, `IsZoomed`, `GetWindowLongW`, `MonitorFromWindow`,
    // `GetWindowRect`, and `GetMonitorInfoW` are safe on arbitrary HWNDs (invalid HWNDs fail cleanly).
    unsafe {
        if !IsWindow(Some(hwnd)).as_bool() || !IsWindowVisible(hwnd).as_bool() {
            return false;
        }
        if is_excluded_shell_hwnd(hwnd) || IsZoomed(hwnd).as_bool() {
            return false;
        }
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        let has_caption = (style & WS_CAPTION.0) == WS_CAPTION.0;
        let has_thickframe = (style & WS_THICKFRAME.0) == WS_THICKFRAME.0;
        if has_caption && has_thickframe {
            return false;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if mon != target_mon {
            return false;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &mut wr).is_err() {
            return false;
        }
        let mut mi = MONITORINFO {
            cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
            ..Default::default()
        };
        if !GetMonitorInfoW(mon, &mut mi).as_bool() {
            return false;
        }
        let mr = mi.rcMonitor;
        // Borderless window must cover or enclose the entire monitor bounds.
        wr.left <= mr.left && wr.top <= mr.top && wr.right >= mr.right && wr.bottom >= mr.bottom
    }
}
