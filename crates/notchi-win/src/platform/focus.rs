//! Window focus & Jump-to-Window service (ADR-001, ADR-005).
//!
//! - `CreateToolhelp32Snapshot` ancestor PID resolution
//! - `EnumWindows` filtering out `DWMWA_CLOAKED != 0`
//! - `AllowSetForegroundWindow(target_pid)` (strictly NEVER `ASFW_ANY`)
//!   -> `SetForegroundWindow` -> `IsHungAppWindow`-guarded `AttachThreadInput`
//!   -> `FlashWindowEx` fallback (strictly NO `VK_MENU` spoofing!)
//! - Browser tab/window selection reusing `notchi_lyrics::pick_window`

use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;

use notchi_lyrics::{pick_window, WindowCandidate};
use notchi_protocol::strip_invisible_format_chars;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, TRUE};
use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, EnumWindows, FlashWindowEx, GetWindowTextLengthW, GetWindowTextW,
    GetWindowThreadProcessId, IsHungAppWindow, IsIconic, IsWindowVisible, SetForegroundWindow,
    ShowWindow, FLASHWINFO, FLASHW_CAPTION, FLASHW_TRAY, SW_RESTORE,
};
use windows_core::BOOL;

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: Handle came from `CreateToolhelp32Snapshot` and is closed once here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

/// Resolves the ancestor PID chain starting from `start_pid` up to depth `max_depth`.
#[allow(dead_code)]
pub fn resolve_ancestor_pids(start_pid: u32, max_depth: usize) -> Vec<u32> {
    if start_pid == 0 || max_depth == 0 {
        return Vec::new();
    }
    // SAFETY: Snapshot with `TH32CS_SNAPPROCESS` takes no pointers.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return vec![start_pid];
    };
    let guard = HandleGuard(snap);

    let mut parents: HashMap<u32, u32> = HashMap::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` is initialized before calling `Process32FirstW`.
    if unsafe { Process32FirstW(guard.0, &mut entry) }.is_ok() {
        loop {
            parents.insert(entry.th32ProcessID, entry.th32ParentProcessID);
            // SAFETY: Reuses valid initialized `PROCESSENTRY32W` buffer.
            if unsafe { Process32NextW(guard.0, &mut entry) }.is_err() {
                break;
            }
        }
    }

    let mut chain = Vec::with_capacity(max_depth);
    let mut cur = start_pid;
    for _ in 0..max_depth {
        if cur == 0 || chain.contains(&cur) {
            break;
        }
        chain.push(cur);
        match parents.get(&cur).copied() {
            Some(parent) if parent != cur && parent != 0 => cur = parent,
            _ => break,
        }
    }
    chain
}

struct EnumWindowEntry {
    hwnd: HWND,
    pid: u32,
    title: String,
    cloaked: bool,
}

unsafe extern "system" fn enum_windows_cb(hwnd: HWND, lparam: LPARAM) -> BOOL {
    if lparam.0 == 0 {
        return TRUE;
    }
    // SAFETY: Caller passed a valid `&mut Vec<EnumWindowEntry>` via `lparam` for the
    // synchronous duration of `EnumWindows`.
    let out = unsafe { &mut *(lparam.0 as *mut Vec<EnumWindowEntry>) };
    // SAFETY: Standard Win32 window queries on enumerated HWND.
    let visible = unsafe { IsWindowVisible(hwnd).as_bool() };
    if !visible {
        return TRUE;
    }
    let title = read_window_title(hwnd);
    if title.trim().is_empty() {
        return TRUE;
    }
    let mut pid: u32 = 0;
    // SAFETY: Valid out-pointer for process ID.
    unsafe {
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let cloaked = is_window_cloaked(hwnd);
    out.push(EnumWindowEntry {
        hwnd,
        pid,
        title,
        cloaked,
    });
    TRUE
}

fn collect_visible_windows() -> Vec<EnumWindowEntry> {
    let mut list: Vec<EnumWindowEntry> = Vec::new();
    let ptr = (&mut list as *mut Vec<EnumWindowEntry>) as isize;
    // SAFETY: `list` remains pinned on the stack for the entire synchronous `EnumWindows` call.
    let _ = unsafe { EnumWindows(Some(enum_windows_cb), LPARAM(ptr)) };
    list
}

fn read_window_title(hwnd: HWND) -> String {
    // SAFETY: Queries window title length on a live enumerated HWND.
    let len = unsafe { GetWindowTextLengthW(hwnd) };
    if len <= 0 {
        return String::new();
    }
    let cap = (len as usize).saturating_add(1).min(1024);
    let mut buf = vec![0u16; cap];
    // SAFETY: `buf` holds `cap` writable UTF-16 code units.
    let written = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if written <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..(written as usize).min(buf.len())])
}

fn is_window_cloaked(hwnd: HWND) -> bool {
    let mut cloaked: u32 = 0;
    // SAFETY: Passes pointer to stack `u32` matching `size_of::<u32>()`.
    let hr = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            (&mut cloaked as *mut u32).cast::<c_void>(),
            u32::try_from(size_of::<u32>()).unwrap_or(4),
        )
    };
    hr.is_ok() && cloaked != 0
}

/// Focuses the first uncloaked top-level window matching `hook_pid` (or its ancestor chain),
/// falling back to `title_hint` substring matching.
pub fn focus_agent_window(hook_pid: Option<u32>, title_hint: Option<&str>) -> bool {
    let windows = collect_visible_windows();
    let pid_chain = hook_pid
        .map(|p| resolve_ancestor_pids(p, 8))
        .unwrap_or_default();

    for candidate_pid in &pid_chain {
        if let Some(entry) = windows
            .iter()
            .find(|w| !w.cloaked && w.pid == *candidate_pid)
        {
            return activate_hwnd(entry.hwnd, entry.pid);
        }
    }

    if let Some(hint) = title_hint.map(str::trim).filter(|s| !s.is_empty()) {
        let needle = strip_invisible_format_chars(hint).to_lowercase();
        if let Some(entry) = windows.iter().find(|w| {
            !w.cloaked
                && strip_invisible_format_chars(&w.title)
                    .to_lowercase()
                    .contains(&needle)
        }) {
            return activate_hwnd(entry.hwnd, entry.pid);
        }
    }

    false
}

/// Focuses the browser or media player window matching `(app_id, media_title)`
/// using `notchi_lyrics::pick_window`.
pub fn focus_browser_window(app_id: &str, media_title: &str) -> bool {
    let entries = collect_visible_windows();
    let pid_names = collect_process_names();
    let candidates: Vec<WindowCandidate> = entries
        .iter()
        .map(|e| WindowCandidate {
            hwnd: e.hwnd.0 as u64,
            pid: e.pid,
            app_id: pid_names.get(&e.pid).cloned().unwrap_or_default(),
            title: e.title.clone(),
            is_cloaked: e.cloaked,
            is_topmost_pip: false,
        })
        .collect();

    let Some(picked) = pick_window(&candidates, app_id, media_title) else {
        return false;
    };
    activate_hwnd(HWND(picked.hwnd as *mut c_void), picked.pid)
}

fn collect_process_names() -> HashMap<u32, String> {
    let mut map = HashMap::new();
    // SAFETY: Process snapshot requires no pointers.
    let Ok(snap) = (unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) }) else {
        return map;
    };
    let guard = HandleGuard(snap);
    let mut entry = PROCESSENTRY32W {
        dwSize: u32::try_from(size_of::<PROCESSENTRY32W>()).unwrap_or(0),
        ..Default::default()
    };
    // SAFETY: `entry.dwSize` initialized before iteration.
    if unsafe { Process32FirstW(guard.0, &mut entry) }.is_ok() {
        loop {
            let end = entry
                .szExeFile
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(entry.szExeFile.len());
            let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
            map.insert(entry.th32ProcessID, name);
            // SAFETY: Reuses valid `PROCESSENTRY32W`.
            if unsafe { Process32NextW(guard.0, &mut entry) }.is_err() {
                break;
            }
        }
    }
    map
}

/// Brings `hwnd` to foreground without `ASFW_ANY` or `VK_MENU` spoofing (ADR-001).
fn activate_hwnd(hwnd: HWND, target_pid: u32) -> bool {
    if hwnd.0.is_null() {
        return false;
    }
    // SAFETY: Standard Win32 window restore & foreground grant scoped strictly to `target_pid`.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            let _ = ShowWindow(hwnd, SW_RESTORE);
        }
        if target_pid != 0 {
            let _ = AllowSetForegroundWindow(target_pid);
        }
        if SetForegroundWindow(hwnd).as_bool() {
            return true;
        }

        // Guard AttachThreadInput with IsHungAppWindow so a hung target never deadlocks us.
        if !IsHungAppWindow(hwnd).as_bool() {
            let cur_tid = GetCurrentThreadId();
            let tgt_tid = GetWindowThreadProcessId(hwnd, None);
            if tgt_tid != 0 && tgt_tid != cur_tid {
                use windows::Win32::System::Threading::AttachThreadInput;
                let attached = AttachThreadInput(cur_tid, tgt_tid, true).as_bool();
                let focused = SetForegroundWindow(hwnd).as_bool();
                if attached {
                    let _ = AttachThreadInput(cur_tid, tgt_tid, false);
                }
                if focused {
                    return true;
                }
            }
        }

        // Non-invasive fallback: flash taskbar button/caption.
        let fwi = FLASHWINFO {
            cbSize: u32::try_from(size_of::<FLASHWINFO>()).unwrap_or(0),
            hwnd,
            dwFlags: FLASHW_CAPTION | FLASHW_TRAY,
            uCount: 3,
            dwTimeout: 0,
        };
        let _ = FlashWindowEx(&fwi);
        false
    }
}
