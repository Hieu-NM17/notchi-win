//! Windows DPAPI secret protection with `CRYPTPROTECT_UI_FORBIDDEN`, per-user scope,
//! entropy `b"notchi-win/dpapi/v1"`, RAII `LocalFree`, and `zeroize` plaintext cleanup (ADR-001).

use std::ffi::c_void;
use std::slice;

use windows::Win32::Foundation::{LocalFree, HLOCAL};
use windows::Win32::Security::Cryptography::{
    CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
};
use zeroize::Zeroizing;

/// Application-specific DPAPI entropy binding blobs to `notchi-win` v1.
const DPAPI_ENTROPY: &[u8] = b"notchi-win/dpapi/v1";

struct CryptBlobGuard(CRYPT_INTEGER_BLOB);

impl Drop for CryptBlobGuard {
    fn drop(&mut self) {
        if !self.0.pbData.is_null() {
            // Wipe decrypted/allocated buffer memory before releasing to LocalFree.
            // SAFETY: `pbData` points to `cbData` bytes allocated by DPAPI.
            unsafe {
                let bytes = slice::from_raw_parts_mut(self.0.pbData, self.0.cbData as usize);
                for b in bytes {
                    std::ptr::write_volatile(b, 0);
                }
                let _ = LocalFree(Some(HLOCAL(self.0.pbData.cast::<c_void>())));
            }
            self.0.pbData = std::ptr::null_mut();
            self.0.cbData = 0;
        }
    }
}

/// Encrypts `plaintext` for the current Windows user account without interactive prompts.
#[allow(dead_code)]
pub fn protect_secret(plaintext: &[u8]) -> Result<Vec<u8>, String> {
    let cb_in = u32::try_from(plaintext.len())
        .map_err(|_| "DPAPI plaintext exceeds u32::MAX".to_owned())?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_in,
        // Win32 documents `pDataIn` as read-only input.
        pbData: plaintext.as_ptr().cast_mut(),
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(DPAPI_ENTROPY.len()).unwrap_or(0),
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    // SAFETY: All input blobs point to live memory for the duration of the call; `out_blob`
    // is zeroed and released by `CryptBlobGuard`.
    unsafe {
        CryptProtectData(
            &in_blob,
            windows::core::PCWSTR::null(),
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("CryptProtectData failed: {e}"))?;
    }
    let guard = CryptBlobGuard(out_blob);
    if guard.0.pbData.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: `guard.0.pbData` holds `cbData` valid initialized bytes.
    let bytes = unsafe { slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
    Ok(bytes.to_vec())
}

/// Decrypts a DPAPI blob protected by [`protect_secret`] into a zeroizing buffer.
#[allow(dead_code)]
pub fn unprotect_secret(ciphertext: &[u8]) -> Result<Zeroizing<Vec<u8>>, String> {
    let cb_in = u32::try_from(ciphertext.len())
        .map_err(|_| "DPAPI ciphertext exceeds u32::MAX".to_owned())?;
    let in_blob = CRYPT_INTEGER_BLOB {
        cbData: cb_in,
        pbData: ciphertext.as_ptr().cast_mut(),
    };
    let entropy_blob = CRYPT_INTEGER_BLOB {
        cbData: u32::try_from(DPAPI_ENTROPY.len()).unwrap_or(0),
        pbData: DPAPI_ENTROPY.as_ptr().cast_mut(),
    };
    let mut out_blob = CRYPT_INTEGER_BLOB::default();
    // SAFETY: Input blobs are live for the call; `out_blob` is wiped and freed by `CryptBlobGuard`.
    unsafe {
        CryptUnprotectData(
            &in_blob,
            None,
            Some(&entropy_blob),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out_blob,
        )
        .map_err(|e| format!("CryptUnprotectData failed: {e}"))?;
    }
    let guard = CryptBlobGuard(out_blob);
    if guard.0.pbData.is_null() {
        return Ok(Zeroizing::new(Vec::new()));
    }
    // SAFETY: `guard.0.pbData` holds `cbData` valid initialized bytes.
    let bytes = unsafe { slice::from_raw_parts(guard.0.pbData, guard.0.cbData as usize) };
    Ok(Zeroizing::new(bytes.to_vec()))
}
