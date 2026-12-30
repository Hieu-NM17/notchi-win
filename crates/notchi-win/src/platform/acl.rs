//! NTFS DACL hardening for `ipc.json` (owner-SID + `SYSTEM` only, inheritance disabled, ADR-002).

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
    SetNamedSecurityInfoW, SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: Handle was returned by `OpenProcessToken` and is closed once here.
            let _ = unsafe { CloseHandle(self.0) };
        }
    }
}

struct LocalMemGuard(*mut c_void);

impl Drop for LocalMemGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: Memory was allocated by a Win32 API documented to require `LocalFree`.
            let _ = unsafe { LocalFree(Some(HLOCAL(self.0))) };
        }
    }
}

/// Applies `D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)` to `path`, disabling inherited ACEs.
pub fn restrict_file_to_owner_and_system(path: &Path) -> Result<(), String> {
    let user_sid_str = current_user_sid_string()?;
    let sddl = format!("D:P(A;;FA;;;{user_sid_str})(A;;FA;;;SY)");
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_path: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut sd = PSECURITY_DESCRIPTOR::default();
    // SAFETY: `wide_sddl` is valid NUL-terminated UTF-16; `sd` is freed by `LocalMemGuard`.
    unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            PCWSTR(wide_sddl.as_ptr()),
            SDDL_REVISION_1,
            &mut sd,
            None,
        )
        .map_err(|e| format!("ConvertStringSecurityDescriptorToSecurityDescriptorW failed: {e}"))?;
    }
    let _sd_guard = LocalMemGuard(sd.0);

    let mut dacl_present = windows::core::BOOL(0);
    let mut dacl_defaulted = windows::core::BOOL(0);
    let mut dacl: *mut ACL = ptr::null_mut();
    // SAFETY: `sd` is a valid security descriptor owned by `_sd_guard`.
    unsafe {
        GetSecurityDescriptorDacl(sd, &mut dacl_present, &mut dacl, &mut dacl_defaulted)
            .map_err(|e| format!("GetSecurityDescriptorDacl failed: {e}"))?;
    }
    if !dacl_present.as_bool() || dacl.is_null() {
        return Err("SDDL produced no DACL".to_owned());
    }

    // SAFETY: `wide_path` is NUL-terminated UTF-16; `dacl` remains valid for the call via `_sd_guard`.
    let err = unsafe {
        SetNamedSecurityInfoW(
            PCWSTR(wide_path.as_ptr()),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl),
            None,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(format!("SetNamedSecurityInfoW failed: {err:?}"));
    }
    Ok(())
}

fn current_user_sid_string() -> Result<String, String> {
    let mut token = HANDLE::default();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle; `token` is closed by `HandleGuard`.
    unsafe {
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|e| format!("OpenProcessToken failed: {e}"))?;
    }
    let token_guard = HandleGuard(token);

    let mut needed: u32 = 0;
    // SAFETY: First query with null buffer asks Win32 for required byte length.
    let _ = unsafe { GetTokenInformation(token_guard.0, TokenUser, None, 0, &mut needed) };
    if needed == 0 {
        return Err("GetTokenInformation returned zero buffer length".to_owned());
    }

    let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: `buf` is 8-byte aligned and at least `needed` bytes long.
    unsafe {
        GetTokenInformation(
            token_guard.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast::<c_void>()),
            needed,
            &mut needed,
        )
        .map_err(|e| format!("GetTokenInformation(TokenUser) failed: {e}"))?;
    }

    // SAFETY: `buf` was successfully populated with a `TOKEN_USER` structure by Win32.
    let token_user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let mut sid_pwstr = PWSTR::null();
    // SAFETY: `token_user.User.Sid` points into `buf` which stays alive; `sid_pwstr` is freed via `LocalMemGuard`.
    unsafe {
        ConvertSidToStringSidW(token_user.User.Sid, &mut sid_pwstr)
            .map_err(|e| format!("ConvertSidToStringSidW failed: {e}"))?;
    }
    let _sid_guard = LocalMemGuard(sid_pwstr.0.cast::<c_void>());
    // SAFETY: `sid_pwstr` is a valid NUL-terminated UTF-16 string returned by `ConvertSidToStringSidW`.
    unsafe {
        sid_pwstr
            .to_string()
            .map_err(|e| format!("invalid UTF-16 SID string: {e}"))
    }
}
