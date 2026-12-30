//! Startup DLL search-order hardening and link verification helper (ADR-001).

use windows::Win32::System::LibraryLoader::{
    SetDefaultDllDirectories, LOAD_LIBRARY_SEARCH_SYSTEM32,
};
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForSystem;

/// Restricts default DLL search order strictly to `System32` to block DLL planting.
///
/// Must be called as the very first statement in `main()` before any dynamic load.
pub fn harden_dll_search_order() {
    // SAFETY: Called once at process startup before spawning threads or loading DLLs.
    let _ = unsafe { SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_SYSTEM32) };
}

/// Lightweight side-effect-free probe verifying core Win32 APIs link cleanly.
#[must_use]
pub fn probe_windows_link_score() -> usize {
    let mut score = usize::try_from(WM_MOUSELEAVE).unwrap_or(0);
    // SAFETY: `GetCurrentProcessId` and `GetDpiForSystem` take no pointers and cannot fail UB.
    unsafe {
        score = score.wrapping_add(GetCurrentProcessId() as usize);
        score = score.wrapping_add(GetDpiForSystem() as usize);
    }
    score
}
