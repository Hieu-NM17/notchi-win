//! Dual-window + hidden helper Win32 overlay topology (ADR-001).
//!
//! - `NotchiWin.Island`: `WS_POPUP`, `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED`
//!   Receives pointer input and displays the `alpha = 1/255` hit-mask DIB matching `HitTestFrame`
//!   (or full premultiplied ARGB frame in Software DIB fallback mode).
//!   `WM_NCHITTEST` returns `HTNOWHERE` only as a race guard — **NEVER `HTTRANSPARENT`**.
//! - `NotchiWin.Visual`: owned by `Island`,
//!   `WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED | WS_EX_TRANSPARENT`
//!   Hosts the DirectComposition visual swap chain (initialized with a cleared `alpha = 0`
//!   `UpdateLayeredWindow` DIB; styles never toggled per frame!).
//! - `NotchiWin.Helper`: hidden `0x0` window owning Tray, Hotkey, AppBar, and `TaskbarCreated`.

use std::ffi::c_void;
use std::mem::size_of;
use std::ptr;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::Arc;

use notchi_protocol::{HitTestFrame, MAX_SURFACE_HEIGHT_DP, MAX_SURFACE_WIDTH_DP};
use notchi_ui::MonitorChoice;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{
    COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, EnumDisplayMonitors,
    GetMonitorInfoW, MonitorFromPoint, SelectObject, AC_SRC_ALPHA, AC_SRC_OVER, BITMAPINFO,
    BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HDC, HGDIOBJ, HMONITOR,
    MONITORINFOEXW, MONITOR_DEFAULTTOPRIMARY,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForMonitor;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, KillTimer, PostMessageW,
    RegisterClassExW, RegisterWindowMessageW, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, UpdateLayeredWindow, GWLP_USERDATA, GWL_EXSTYLE, HTCLIENT, HTNOWHERE, HWND_TOPMOST,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SWP_NOZORDER,
    SWP_SHOWWINDOW, SW_HIDE, SW_SHOWNOACTIVATE, ULW_ALPHA, WA_INACTIVE, WHEEL_DELTA, WM_ACTIVATE,
    WM_APP, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_HOTKEY, WM_LBUTTONDOWN, WM_MOUSEMOVE,
    WM_MOUSEWHEEL, WM_NCHITTEST, WM_RBUTTONUP, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Timer ID polling cursor exit every 200 ms while hovering (zero `WH_MOUSE_LL`).
pub const TIMER_LEAVE_CHECK: usize = 1;
/// Custom tray callback message sent to `helper`.
pub const WM_APP_TRAY: u32 = WM_APP + 1;
/// Custom AppBar fullscreen callback message sent to `helper`.
pub const WM_APP_APPBAR: u32 = WM_APP + 2;
/// Custom wake message sent from background threads to UI thread.
pub const WM_APP_WAKE: u32 = WM_APP + 3;
/// `WM_MOUSELEAVE` constant from `Win32_UI_Controls`.
const WM_MOUSELEAVE_MSG: u32 = windows::Win32::UI::Controls::WM_MOUSELEAVE;

/// Thread-safe handle allowing background workers to wake the Win32 UI loop cleanly.
/// Cleared to `0` before `OverlayWindows::drop` destroys `helper`.
#[derive(Clone)]
pub struct WakeHandle {
    helper_hwnd: Arc<AtomicIsize>,
}

impl WakeHandle {
    /// Posts `WM_APP_WAKE` to the helper HWND if still alive.
    pub fn post_wake(&self) {
        let raw = self.helper_hwnd.load(Ordering::Acquire);
        if raw != 0 {
            let hwnd = HWND(raw as *mut c_void);
            // SAFETY: `PostMessageW` is thread-safe; `helper_hwnd` is zeroed prior to destroy.
            unsafe {
                let _ = PostMessageW(Some(hwnd), WM_APP_WAKE, WPARAM(0), LPARAM(0));
            }
        }
    }
}

/// Events delivered from panic-free Win32 WndProcs into the UI loop queue.
#[derive(Debug, Clone, Copy)]
pub enum WindowEvent {
    PointerMoveDip { x: f32, y: f32 },
    PointerDownDip { x: f32, y: f32 },
    MouseWheelDip { delta_dp: f32 },
    PointerLeave,
    LeaveCheckTimer,
    DisplayChanged,
    DpiChanged,
    Hotkey,
    TrayRightClick,
    TrayLeftClick,
    AppBarNotify { wparam: usize, lparam: isize },
    TaskbarCreated,
    Wake,
}

/// Callback sink stored in `GWLP_USERDATA` for panic-free WndProc dispatch.
struct WndSink {
    tx: std::sync::mpsc::Sender<WindowEvent>,
    taskbar_created_msg: u32,
    tracking_leave: bool,
    wants_keyboard_focus: bool,
    last_dpi: u32,
    last_hit: Option<HitTestFrame>,
}

/// Discovered monitor metadata for multi-monitor anchoring.
#[derive(Debug, Clone)]
pub struct MonitorMetrics {
    pub handle: HMONITOR,
    pub work_rect_px: RECT,
    pub dpi: u32,
    pub device_name: String,
}

impl MonitorMetrics {
    #[must_use]
    pub fn dpi_scale(&self) -> f32 {
        (self.dpi as f32 / 96.0).max(1.0)
    }

    #[must_use]
    pub fn width_dp(&self) -> f32 {
        let w_px = (self.work_rect_px.right - self.work_rect_px.left).max(640) as f32;
        w_px / self.dpi_scale()
    }
}

/// Owns the 3 top-level windows (`island`, `visual`, `helper`) and the `1/255` alpha hit-mask DIB.
pub struct OverlayWindows {
    pub island: HWND,
    pub visual: HWND,
    pub helper: HWND,
    pub monitor: MonitorMetrics,
    pub canvas_w_px: i32,
    pub canvas_h_px: i32,
    pub origin_x_px: i32,
    pub origin_y_px: i32,
    sink_ptr: *mut WndSink,
    wake_hwnd: Arc<AtomicIsize>,
    mask_buf: Vec<u32>,
    last_keyboard_focus: bool,
    leave_timer_active: bool,
}

impl OverlayWindows {
    /// Registers window classes, selects target monitor, and creates the 3 overlay windows.
    pub fn create(
        monitor_choice: &MonitorChoice,
        tx: std::sync::mpsc::Sender<WindowEvent>,
    ) -> Result<Self, String> {
        // SAFETY: Passing `None` returns the current process executable module handle.
        let hinst: HINSTANCE = unsafe { GetModuleHandleW(None) }
            .map_err(|e| format!("GetModuleHandleW failed: {e}"))?
            .into();
        // SAFETY: Static ASCII/UTF-16 message name.
        let taskbar_created_msg = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };

        register_class(hinst, w!("NotchiWin.Island"), island_wndproc)?;
        register_class(hinst, w!("NotchiWin.Visual"), visual_wndproc)?;
        register_class(hinst, w!("NotchiWin.Helper"), helper_wndproc)?;

        let monitor = select_monitor(monitor_choice);
        let scale = monitor.dpi_scale();
        let canvas_w_px = (MAX_SURFACE_WIDTH_DP * scale).round() as i32;
        let canvas_h_px = (MAX_SURFACE_HEIGHT_DP * scale).round() as i32;
        let mon_w = monitor.work_rect_px.right - monitor.work_rect_px.left;
        let origin_x_px = monitor.work_rect_px.left + (mon_w - canvas_w_px) / 2;
        let origin_y_px = monitor.work_rect_px.top;

        // SAFETY: Creating standard popup layered HWNDs on the UI thread; clean up any
        // already-created HWND on error before allocating raw `sink_ptr`.
        let island = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                w!("NotchiWin.Island"),
                w!("notchi-win"),
                WS_POPUP,
                origin_x_px,
                origin_y_px,
                canvas_w_px,
                canvas_h_px,
                None,
                None,
                Some(hinst),
                None,
            )
            .map_err(|e| format!("CreateWindowExW(Island) failed: {e}"))?
        };
        // SAFETY: Owned by `island`, permanently `WS_EX_LAYERED | WS_EX_TRANSPARENT`
        // (without `WS_EX_NOREDIRECTIONBITMAP`, matching MS layered DComp host guidance).
        let visual = match unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_LAYERED
                    | WS_EX_TRANSPARENT,
                w!("NotchiWin.Visual"),
                w!("notchi-win-visual"),
                WS_POPUP,
                origin_x_px,
                origin_y_px,
                canvas_w_px,
                canvas_h_px,
                Some(island),
                None,
                Some(hinst),
                None,
            )
        } {
            Ok(h) => h,
            Err(e) => {
                // SAFETY: `island` was created above and has no `GWLP_USERDATA` yet.
                unsafe {
                    let _ = DestroyWindow(island);
                }
                return Err(format!("CreateWindowExW(Visual) failed: {e}"));
            }
        };
        // SAFETY: Hidden `0x0` helper message window.
        let helper = match unsafe {
            CreateWindowExW(
                WS_EX_TOOLWINDOW,
                w!("NotchiWin.Helper"),
                w!("notchi-win-helper"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst),
                None,
            )
        } {
            Ok(h) => h,
            Err(e) => {
                // SAFETY: `visual` and `island` were created above and have no `GWLP_USERDATA` yet.
                unsafe {
                    let _ = DestroyWindow(visual);
                    let _ = DestroyWindow(island);
                }
                return Err(format!("CreateWindowExW(Helper) failed: {e}"));
            }
        };

        let sink = Box::new(WndSink {
            tx,
            taskbar_created_msg,
            tracking_leave: false,
            wants_keyboard_focus: false,
            last_dpi: monitor.dpi,
            last_hit: None,
        });
        let sink_ptr = Box::into_raw(sink);

        let mask_buf = vec![0u32; (canvas_w_px.max(1) as usize) * (canvas_h_px.max(1) as usize)];
        // Initialize layered DirectComposition host `visual` with a cleared `alpha = 0` DIB
        // before showing (matching NotchNeik / Microsoft layered composition guidance).
        upload_layered_dib(
            visual,
            origin_x_px,
            origin_y_px,
            canvas_w_px,
            canvas_h_px,
            &mask_buf,
        );

        // SAFETY: All 3 HWNDs succeeded; associates live `sink_ptr` before showing.
        unsafe {
            SetWindowLongPtrW(island, GWLP_USERDATA, sink_ptr as isize);
            SetWindowLongPtrW(helper, GWLP_USERDATA, sink_ptr as isize);
            let _ = ShowWindow(island, SW_SHOWNOACTIVATE);
            let _ = ShowWindow(visual, SW_SHOWNOACTIVATE);
        }

        let wake_hwnd = Arc::new(AtomicIsize::new(helper.0 as isize));

        Ok(Self {
            island,
            visual,
            helper,
            monitor,
            canvas_w_px,
            canvas_h_px,
            origin_x_px,
            origin_y_px,
            sink_ptr,
            wake_hwnd,
            mask_buf,
            last_keyboard_focus: false,
            leave_timer_active: false,
        })
    }

    /// Re-anchors both windows onto the selected monitor after display or DPI changes.
    pub fn reposition(&mut self, monitor_choice: &MonitorChoice) {
        self.monitor = select_monitor(monitor_choice);
        let scale = self.monitor.dpi_scale();
        self.canvas_w_px = (MAX_SURFACE_WIDTH_DP * scale).round() as i32;
        self.canvas_h_px = (MAX_SURFACE_HEIGHT_DP * scale).round() as i32;
        let mon_w = self.monitor.work_rect_px.right - self.monitor.work_rect_px.left;
        self.origin_x_px = self.monitor.work_rect_px.left + (mon_w - self.canvas_w_px) / 2;
        self.origin_y_px = self.monitor.work_rect_px.top;
        self.mask_buf.resize(
            (self.canvas_w_px.max(1) as usize) * (self.canvas_h_px.max(1) as usize),
            0,
        );

        // SAFETY: Valid live HWNDs resized/positioned without activating.
        unsafe {
            let _ = SetWindowPos(
                self.island,
                Some(HWND_TOPMOST),
                self.origin_x_px,
                self.origin_y_px,
                self.canvas_w_px,
                self.canvas_h_px,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            let _ = SetWindowPos(
                self.visual,
                Some(HWND_TOPMOST),
                self.origin_x_px,
                self.origin_y_px,
                self.canvas_w_px,
                self.canvas_h_px,
                SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_SHOWWINDOW,
            );
        }
    }

    /// Shows or hides both `island` and `visual` windows without stealing focus.
    pub fn set_visible(&self, visible: bool) {
        let cmd = if visible { SW_SHOWNOACTIVATE } else { SW_HIDE };
        // SAFETY: Valid live HWNDs.
        unsafe {
            let _ = ShowWindow(self.island, cmd);
            let _ = ShowWindow(self.visual, cmd);
        }
    }

    /// Starts or stops the `200 ms` hover leave-check timer so idle CPU stays near zero.
    pub fn set_leave_timer(&mut self, active: bool) {
        if active == self.leave_timer_active {
            return;
        }
        self.leave_timer_active = active;
        // SAFETY: Manages `TIMER_LEAVE_CHECK` on live `helper` HWND strictly on the UI thread.
        unsafe {
            if active {
                let _ = SetTimer(Some(self.helper), TIMER_LEAVE_CHECK, 200, None);
            } else {
                let _ = KillTimer(Some(self.helper), TIMER_LEAVE_CHECK);
            }
        }
    }

    /// Updates `WS_EX_NOACTIVATE` strictly on `island` when `wants_keyboard_focus` changes.
    pub fn set_keyboard_focus(&mut self, wants_focus: bool) {
        if wants_focus == self.last_keyboard_focus {
            return;
        }
        self.last_keyboard_focus = wants_focus;
        if !self.sink_ptr.is_null() {
            // SAFETY: `self.sink_ptr` is exclusively accessed on the UI thread.
            unsafe {
                (*self.sink_ptr).wants_keyboard_focus = wants_focus;
            }
        }
        // SAFETY: Mutates only `WS_EX_NOACTIVATE` on input window (never click-through styles!),
        // then flushes cached window frame/style flags via `SWP_FRAMECHANGED`.
        unsafe {
            let ex = GetWindowLongPtrW(self.island, GWL_EXSTYLE);
            let next = if wants_focus {
                ex & !(WS_EX_NOACTIVATE.0 as isize)
            } else {
                ex | (WS_EX_NOACTIVATE.0 as isize)
            };
            SetWindowLongPtrW(self.island, GWL_EXSTYLE, next);
            let _ = SetWindowPos(
                self.island,
                None,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED,
            );
        }
    }

    /// Updates the `island` `1/255` alpha hit-mask DIB from `hit` (analytic `NotchSilhouette` +
    /// `mask_shapes` + `extra_margin_dip`). Pixels outside remain `alpha = 0` for OS click-through.
    pub fn upload_hit_mask(&mut self, hit: &HitTestFrame) {
        if !self.sink_ptr.is_null() {
            // SAFETY: `self.sink_ptr` is exclusively accessed on the UI thread.
            unsafe {
                (*self.sink_ptr).last_hit = Some(hit.clone());
            }
        }
        let w = self.canvas_w_px.max(1) as usize;
        let h = self.canvas_h_px.max(1) as usize;
        let scale = self.monitor.dpi_scale();
        if self.mask_buf.len() != w * h {
            self.mask_buf.resize(w * h, 0);
        }
        for y in 0..h {
            let py_dip = (y as f32 + 0.5) / scale;
            let row = y * w;
            for x in 0..w {
                let px_dip = (x as f32 + 0.5) / scale;
                // 1/255 alpha pixel (premultiplied 0x0100_0000): invisible yet catches pointer input.
                self.mask_buf[row + x] = if hit.contains_mask(px_dip, py_dip) {
                    0x0100_0000
                } else {
                    0x0000_0000
                };
            }
        }
        upload_layered_dib(
            self.island,
            self.origin_x_px,
            self.origin_y_px,
            self.canvas_w_px,
            self.canvas_h_px,
            &self.mask_buf,
        );
    }

    /// Uploads a full premultiplied BGRA software frame directly onto `island` (Software fallback).
    pub fn upload_software_frame(&self, bgra_premul: &[u32]) {
        upload_layered_dib(
            self.island,
            self.origin_x_px,
            self.origin_y_px,
            self.canvas_w_px,
            self.canvas_h_px,
            bgra_premul,
        );
    }

    /// Returns a cloneable thread-safe wake handle cleared automatically on Drop.
    #[must_use]
    pub fn wake_handle(&self) -> WakeHandle {
        WakeHandle {
            helper_hwnd: Arc::clone(&self.wake_hwnd),
        }
    }

    /// Posts a wake event to the helper HWND from background threads.
    #[allow(dead_code)]
    pub fn post_wake(&self) {
        self.wake_handle().post_wake();
    }
}

impl Drop for OverlayWindows {
    fn drop(&mut self) {
        // Zero wake handle before destroying `helper` so background workers stop posting.
        self.wake_hwnd.store(0, Ordering::Release);
        // SAFETY: Clear user-data pointers before destroying HWNDs so no callback touches freed state.
        unsafe {
            SetWindowLongPtrW(self.island, GWLP_USERDATA, 0);
            SetWindowLongPtrW(self.helper, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.visual);
            let _ = DestroyWindow(self.island);
            let _ = DestroyWindow(self.helper);
            if !self.sink_ptr.is_null() {
                drop(Box::from_raw(self.sink_ptr));
                self.sink_ptr = ptr::null_mut();
            }
        }
    }
}

fn upload_layered_dib(hwnd: HWND, x: i32, y: i32, w: i32, h: i32, pixels: &[u32]) {
    if w <= 0 || h <= 0 || pixels.len() < (w as usize) * (h as usize) {
        return;
    }
    // SAFETY: Creates a temporary top-down 32-bit DIB section, copies premultiplied pixels,
    // updates the layered window via `UpdateLayeredWindow`, and frees all GDI handles cleanly.
    unsafe {
        let mem_dc: HDC = CreateCompatibleDC(None);
        if mem_dc.is_invalid() {
            return;
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
                biWidth: w,
                biHeight: -h, // top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits_ptr: *mut c_void = ptr::null_mut();
        let Ok(hbmp) = CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits_ptr, None, 0)
        else {
            let _ = DeleteDC(mem_dc);
            return;
        };
        if bits_ptr.is_null() {
            let _ = DeleteObject(HGDIOBJ(hbmp.0));
            let _ = DeleteDC(mem_dc);
            return;
        }
        let count = (w as usize) * (h as usize);
        ptr::copy_nonoverlapping(pixels.as_ptr(), bits_ptr.cast::<u32>(), count);

        let prev = SelectObject(mem_dc, HGDIOBJ(hbmp.0));
        let dst_pt = POINT { x, y };
        let win_sz = SIZE { cx: w, cy: h };
        let src_pt = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        let _ = UpdateLayeredWindow(
            hwnd,
            None,
            Some(&dst_pt),
            Some(&win_sz),
            Some(mem_dc),
            Some(&src_pt),
            COLORREF(0),
            Some(&blend),
            ULW_ALPHA,
        );
        let _ = SelectObject(mem_dc, prev);
        let _ = DeleteObject(HGDIOBJ(hbmp.0));
        let _ = DeleteDC(mem_dc);
    }
}

fn register_class(
    hinst: HINSTANCE,
    name: PCWSTR,
    wndproc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT,
) -> Result<(), String> {
    let wc = WNDCLASSEXW {
        cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
        lpfnWndProc: Some(wndproc),
        hInstance: hinst,
        lpszClassName: name,
        ..Default::default()
    };
    // SAFETY: Standard Win32 window class registration; returns 0 on error.
    let atom = unsafe { RegisterClassExW(&wc) };
    if atom == 0 {
        let err = unsafe { windows::Win32::Foundation::GetLastError() };
        // Ignore CLASS_ALREADY_EXISTS (1410).
        if err.0 != 1410 {
            return Err(format!("RegisterClassExW failed: {err:?}"));
        }
    }
    Ok(())
}

/// Panic-free WndProc for `NotchiWin.Island`.
unsafe extern "system" fn island_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads `GWLP_USERDATA` strictly on UI thread; null-checked before dereferencing.
    let sink_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WndSink };
    if !sink_ptr.is_null() {
        let sink = unsafe { &mut *sink_ptr };
        let scale = (sink.last_dpi as f32 / 96.0).max(1.0);
        match msg {
            WM_NCHITTEST => {
                // Race guard ONLY: never return HTTRANSPARENT (cross-process click-through breaks).
                if let Some(ref hit) = sink.last_hit {
                    let sx = (lparam.0 & 0xFFFF) as i16 as f32;
                    let sy = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
                    let mut wr = RECT::default();
                    // SAFETY: `hwnd` is a live window and `wr` is a valid stack `RECT`.
                    if unsafe {
                        windows::Win32::UI::WindowsAndMessaging::GetWindowRect(hwnd, &mut wr)
                    }
                    .is_ok()
                    {
                        let lx = (sx - wr.left as f32) / scale;
                        let ly = (sy - wr.top as f32) / scale;
                        if !hit.contains_mask(lx, ly) {
                            return LRESULT(HTNOWHERE as isize);
                        }
                    }
                }
                return LRESULT(HTCLIENT as isize);
            }
            WM_MOUSEMOVE => {
                if !sink.tracking_leave {
                    let mut tme = TRACKMOUSEEVENT {
                        cbSize: u32::try_from(size_of::<TRACKMOUSEEVENT>()).unwrap_or(0),
                        dwFlags: TME_LEAVE,
                        hwndTrack: hwnd,
                        dwHoverTime: 0,
                    };
                    // SAFETY: `tme` is initialized with `cbSize` and live `hwnd`.
                    sink.tracking_leave = unsafe { TrackMouseEvent(&mut tme).is_ok() };
                }
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                let _ = sink.tx.send(WindowEvent::PointerMoveDip { x, y });
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let x = (lparam.0 & 0xFFFF) as i16 as f32 / scale;
                let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32 / scale;
                let _ = sink.tx.send(WindowEvent::PointerDownDip { x, y });
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let wheel = ((wparam.0 >> 16) & 0xFFFF) as i16 as f32;
                let denom = (WHEEL_DELTA as f32).max(1.0);
                // Positive `delta_dp` scrolls DOWN (#108 convention); Windows wheel-down is negative.
                let delta_dp = -(wheel / denom) * 36.0;
                if delta_dp.abs() > 0.01 {
                    let _ = sink.tx.send(WindowEvent::MouseWheelDip { delta_dp });
                }
                return LRESULT(0);
            }
            m if m == WM_MOUSELEAVE_MSG => {
                sink.tracking_leave = false;
                let _ = sink.tx.send(WindowEvent::PointerLeave);
                return LRESULT(0);
            }
            WM_ACTIVATE => {
                let state = (wparam.0 & 0xFFFF) as u32;
                if state == WA_INACTIVE && !sink.wants_keyboard_focus {
                    // SAFETY: Restores `WS_EX_NOACTIVATE` on `island` when deactivated without
                    // active keyboard focus and flushes frame style cache via `SWP_FRAMECHANGED`.
                    unsafe {
                        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                        if (ex & (WS_EX_NOACTIVATE.0 as isize)) == 0 {
                            SetWindowLongPtrW(
                                hwnd,
                                GWL_EXSTYLE,
                                ex | (WS_EX_NOACTIVATE.0 as isize),
                            );
                            let _ = SetWindowPos(
                                hwnd,
                                None,
                                0,
                                0,
                                0,
                                0,
                                SWP_NOMOVE
                                    | SWP_NOSIZE
                                    | SWP_NOZORDER
                                    | SWP_NOACTIVATE
                                    | SWP_FRAMECHANGED,
                            );
                        }
                    }
                }
                return LRESULT(0);
            }
            WM_DPICHANGED => {
                let new_dpi = (wparam.0 & 0xFFFF) as u32;
                if new_dpi >= 96 {
                    sink.last_dpi = new_dpi;
                    let _ = sink.tx.send(WindowEvent::DpiChanged);
                }
                return LRESULT(0);
            }
            _ => {}
        }
    }
    // SAFETY: Standard fallback message handling.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Panic-free pass-through WndProc for `NotchiWin.Visual`.
unsafe extern "system" fn visual_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Visual window is permanently WS_EX_TRANSPARENT and delegates all messages.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

/// Panic-free WndProc for hidden `NotchiWin.Helper`.
unsafe extern "system" fn helper_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // SAFETY: Reads `GWLP_USERDATA` strictly on UI thread; null-checked before dereferencing.
    let sink_ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut WndSink };
    if !sink_ptr.is_null() {
        let sink = unsafe { &mut *sink_ptr };
        match msg {
            WM_TIMER if wparam.0 == TIMER_LEAVE_CHECK => {
                let _ = sink.tx.send(WindowEvent::LeaveCheckTimer);
                return LRESULT(0);
            }
            WM_DISPLAYCHANGE => {
                let _ = sink.tx.send(WindowEvent::DisplayChanged);
                return LRESULT(0);
            }
            WM_HOTKEY => {
                let _ = sink.tx.send(WindowEvent::Hotkey);
                return LRESULT(0);
            }
            WM_APP_TRAY => {
                let code = (lparam.0 & 0xFFFF) as u32;
                if code == WM_RBUTTONUP {
                    let _ = sink.tx.send(WindowEvent::TrayRightClick);
                } else if code == WM_LBUTTONDOWN {
                    let _ = sink.tx.send(WindowEvent::TrayLeftClick);
                }
                return LRESULT(0);
            }
            WM_APP_APPBAR => {
                let _ = sink.tx.send(WindowEvent::AppBarNotify {
                    wparam: wparam.0,
                    lparam: lparam.0,
                });
                return LRESULT(0);
            }
            WM_APP_WAKE => {
                let _ = sink.tx.send(WindowEvent::Wake);
                return LRESULT(0);
            }
            m if sink.taskbar_created_msg != 0 && m == sink.taskbar_created_msg => {
                let _ = sink.tx.send(WindowEvent::TaskbarCreated);
                return LRESULT(0);
            }
            _ => {}
        }
    }
    // SAFETY: Standard fallback message handling.
    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}

unsafe extern "system" fn enum_monitors_cb(
    hmon: HMONITOR,
    _hdc: HDC,
    _rect: *mut RECT,
    lparam: LPARAM,
) -> windows_core::BOOL {
    if lparam.0 == 0 {
        return windows::Win32::Foundation::TRUE;
    }
    // SAFETY: Caller passes `&mut Vec<MonitorMetrics>` for synchronous `EnumDisplayMonitors`.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<MonitorMetrics>) };
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = u32::try_from(size_of::<MONITORINFOEXW>()).unwrap_or(0);
    // SAFETY: `info.monitorInfo.cbSize` is initialized before calling `GetMonitorInfoW`.
    if unsafe { GetMonitorInfoW(hmon, (&mut info.monitorInfo) as *mut _).as_bool() } {
        let mut dpi_x: u32 = 96;
        let mut dpi_y: u32 = 96;
        // SAFETY: Queries Per-Monitor DPI; ignores failure leaving 96 default.
        let _ = unsafe {
            GetDpiForMonitor(
                hmon,
                windows::Win32::UI::HiDpi::MDT_EFFECTIVE_DPI,
                &mut dpi_x,
                &mut dpi_y,
            )
        };
        let end = info
            .szDevice
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(info.szDevice.len());
        let mut anchor_rect = info.monitorInfo.rcMonitor;
        // Respect top-docked Windows taskbars without shrinking horizontal centering.
        if info.monitorInfo.rcWork.top > info.monitorInfo.rcMonitor.top {
            anchor_rect.top = info.monitorInfo.rcWork.top;
        }
        out.push(MonitorMetrics {
            handle: hmon,
            work_rect_px: anchor_rect,
            dpi: dpi_x.max(96),
            device_name: String::from_utf16_lossy(&info.szDevice[..end]),
        });
    }
    windows::Win32::Foundation::TRUE
}

/// Selects the configured monitor (`Primary` or matching device ID/name).
pub fn select_monitor(choice: &MonitorChoice) -> MonitorMetrics {
    let mut mons: Vec<MonitorMetrics> = Vec::new();
    let ptr = (&mut mons as *mut Vec<MonitorMetrics>) as isize;
    // SAFETY: `mons` lives on the stack for the entire synchronous `EnumDisplayMonitors` call.
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(enum_monitors_cb), LPARAM(ptr));
    }

    if let MonitorChoice::DeviceId { id, .. } = choice {
        if let Some(found) = mons.iter().find(|m| m.device_name == *id) {
            return found.clone();
        }
    }

    // SAFETY: Returns primary monitor handle safely.
    let primary = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    if let Some(found) = mons.iter().find(|m| m.handle == primary) {
        return found.clone();
    }
    mons.into_iter().next().unwrap_or(MonitorMetrics {
        handle: primary,
        work_rect_px: RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        },
        dpi: 96,
        device_name: "PRIMARY".to_owned(),
    })
}
