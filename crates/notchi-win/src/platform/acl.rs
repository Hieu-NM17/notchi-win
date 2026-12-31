//! NTFS DACL hardening for `<data_dir>` and `ipc.json` (owner-SID + `SYSTEM` +
//! `Administrators` only, inheritance disabled, non-reparse handle-based `SetSecurityInfo`, ADR-002 & S5).

use std::ffi::c_void;
use std::path::Path;
use std::ptr;

use windows::core::{PCWSTR, PWSTR};
use windows::Win32::Foundation::{CloseHandle, LocalFree, ERROR_SUCCESS, HANDLE, HLOCAL};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT,
};
use windows::Win32::Security::{
    GetSecurityDescriptorDacl, GetTokenInformation, TokenUser, ACL, DACL_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, TOKEN_QUERY, TOKEN_USER,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, GetFileInformationByHandle, GetVolumeInformationW, GetVolumePathNameW,
    BY_HANDLE_FILE_INFORMATION, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAGS_AND_ATTRIBUTES,
    FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// `FILE_PERSISTENT_ACLS` flag returned by `GetVolumeInformationW`.
const FILE_PERSISTENT_ACLS: u32 = 0x0000_0008;
/// `READ_CONTROL | WRITE_DAC` standard access rights required by `SetSecurityInfo(SE_FILE_OBJECT)`.
const READ_CONTROL_AND_WRITE_DAC: u32 = 0x0002_0000 | 0x0004_0000;

/// Result of attempting to apply an owner+`SYSTEM` NTFS DACL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AclOutcome {
    /// Volume supports persistent ACLs and the owner+`SYSTEM` DACL was applied.
    Applied,
    /// Volume does not support persistent ACLs (e.g., FAT32/exFAT USB portable drive).
    UnsupportedFilesystem,
}

struct HandleGuard(HANDLE);

impl Drop for HandleGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0 .0.is_null() {
            // SAFETY: Handle was returned by `OpenProcessToken` or `CreateFileW` and is closed once.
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

/// Applies `D:P(A;;FA;;;<USER_SID>)(A;;FA;;;SY)(A;;FA;;;BA)` to a file via a non-reparse handle.
pub fn restrict_file_to_owner_and_system(path: &Path) -> Result<AclOutcome, String> {
    restrict_object_to_owner_and_system(path, false)
}

/// Applies `D:P(A;OICI;FA;;;<USER_SID>)(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)` to a directory via a non-reparse handle.
pub fn restrict_dir_to_owner_and_system(path: &Path) -> Result<AclOutcome, String> {
    restrict_object_to_owner_and_system(path, true)
}

fn volume_supports_persistent_acls(path: &Path) -> Result<bool, String> {
    let wide_path: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut vol_root = vec![0u16; 512];
    // SAFETY: `wide_path` is NUL-terminated UTF-16; `vol_root` receives the volume root path.
    let ok = unsafe { GetVolumePathNameW(PCWSTR(wide_path.as_ptr()), &mut vol_root) };
    if ok.is_err() {
        return Err(format!(
            "GetVolumePathNameW failed for '{}'",
            path.display()
        ));
    }
    let mut fs_flags: u32 = 0;
    // SAFETY: `vol_root` is NUL-terminated UTF-16 returned by `GetVolumePathNameW`.
    unsafe {
        GetVolumeInformationW(
            PCWSTR(vol_root.as_ptr()),
            None,
            None,
            None,
            Some(&mut fs_flags),
            None,
        )
        .map_err(|e| format!("GetVolumeInformationW failed for '{}': {e}", path.display()))?;
    }
    Ok((fs_flags & FILE_PERSISTENT_ACLS) != 0)
}

fn restrict_object_to_owner_and_system(path: &Path, is_dir: bool) -> Result<AclOutcome, String> {
    match volume_supports_persistent_acls(path) {
        Ok(true) => {}
        Ok(false) => {
            tracing::warn!(
                path = %path.display(),
                "volume does not support persistent NTFS ACLs (FAT32/exFAT); ipc.json will rely on loopback bearer auth"
            );
            return Ok(AclOutcome::UnsupportedFilesystem);
        }
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "could not query volume ACL capability; proceeding carefully");
        }
    }

    let user_sid_str = current_user_sid_string()?;
    let sddl = if is_dir {
        format!("D:P(A;OICI;FA;;;{user_sid_str})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)")
    } else {
        format!("D:P(A;;FA;;;{user_sid_str})(A;;FA;;;SY)(A;;FA;;;BA)")
    };
    let wide_sddl: Vec<u16> = sddl.encode_utf16().chain(std::iter::once(0)).collect();
    let wide_path: Vec<u16> = path
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();

    let mut flags: FILE_FLAGS_AND_ATTRIBUTES = FILE_FLAG_OPEN_REPARSE_POINT;
    if is_dir {
        flags |= FILE_FLAG_BACKUP_SEMANTICS;
    }
    // SAFETY: Opens existing object without following symlinks/junctions to eliminate TOCTOU.
    let handle = unsafe {
        CreateFileW(
            PCWSTR(wide_path.as_ptr()),
            READ_CONTROL_AND_WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            flags,
            None,
        )
        .map_err(|e| {
            format!(
                "CreateFileW(READ_CONTROL|WRITE_DAC) failed for '{}': {e}",
                path.display()
            )
        })?
    };
    let handle_guard = HandleGuard(handle);

    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: Queries attributes directly on the opened handle.
    unsafe {
        GetFileInformationByHandle(handle_guard.0, &mut info)
            .map_err(|e| format!("GetFileInformationByHandle failed: {e}"))?;
    }
    if (info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
        return Err(format!(
            "refusing to apply DACL to symlink or reparse point '{}'",
            path.display()
        ));
    }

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

    // SAFETY: `handle_guard.0` is a verified non-reparse handle opened with `READ_CONTROL | WRITE_DAC`;
    // `dacl` remains valid for the call via `_sd_guard`.
    let err = unsafe {
        SetSecurityInfo(
            handle_guard.0,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(dacl),
            None,
        )
    };
    if err != ERROR_SUCCESS {
        return Err(format!("SetSecurityInfo failed: {err:?}"));
    }
    Ok(AclOutcome::Applied)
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

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn restricts_temp_dir_and_file_and_allows_subsequent_io() {
        let dir = std::env::temp_dir().join(format!("notchi-acl-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("ipc.json");
        std::fs::write(&file, b"{}").unwrap();

        let dir_res = restrict_dir_to_owner_and_system(&dir).expect("restrict dir ACL");
        let file_res = restrict_file_to_owner_and_system(&file).expect("restrict file ACL");
        assert!(matches!(
            dir_res,
            AclOutcome::Applied | AclOutcome::UnsupportedFilesystem
        ));
        assert!(matches!(
            file_res,
            AclOutcome::Applied | AclOutcome::UnsupportedFilesystem
        ));

        assert_eq!(std::fs::read(&file).unwrap(), b"{}");
        std::fs::write(&file, b"{\"ok\":true}").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"{\"ok\":true}");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
