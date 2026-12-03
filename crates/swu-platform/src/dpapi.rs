//! Windows DPAPI data protection compatible with Python's `WindowsDpapiProtector`.

use std::ptr;

use windows_sys::Win32::Foundation::LocalFree;
use windows_sys::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};

use crate::PlatformError;

struct LocalFreeGuard(*mut u8);

impl Drop for LocalFreeGuard {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: pointer was allocated by CryptProtectData / CryptUnprotectData and owned here.
            unsafe {
                LocalFree(self.0.cast());
            }
        }
    }
}

/// Protect bytes for the current Windows user and machine with `dwFlags = 0x1` (`CRYPTPROTECT_UI_FORBIDDEN`),
/// matching Python `WindowsDpapiProtector.protect` byte-for-byte.
pub fn dpapi_protect(plain: &[u8]) -> Result<Vec<u8>, PlatformError> {
    let len = u32::try_from(plain.len()).map_err(|_| PlatformError)?;
    let mut empty_anchor = 0u8;
    let input = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: if plain.is_empty() {
            &mut empty_anchor
        } else {
            plain.as_ptr().cast_mut()
        },
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    // SAFETY: input blob references valid memory for the duration of the call; output is freed by LocalFreeGuard.
    let ok = unsafe {
        CryptProtectData(
            &input,
            ptr::null(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(PlatformError);
    }
    let _guard = LocalFreeGuard(output.pbData);
    if output.cbData == 0 {
        return Ok(Vec::new());
    }
    if output.pbData.is_null() {
        return Err(PlatformError);
    }
    // SAFETY: CryptProtectData succeeded and returned a valid non-null buffer of cbData bytes.
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    Ok(bytes.to_vec())
}

/// Unprotect bytes created by Windows DPAPI (`dwFlags = 0x1`, no entropy/description),
/// matching Python `WindowsDpapiProtector.unprotect` byte-for-byte.
pub fn dpapi_unprotect(cipher: &[u8]) -> Result<Vec<u8>, PlatformError> {
    if cipher.is_empty() {
        return Err(PlatformError);
    }
    let len = u32::try_from(cipher.len()).map_err(|_| PlatformError)?;
    let input = CRYPT_INTEGER_BLOB {
        cbData: len,
        pbData: cipher.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };

    // SAFETY: input blob references valid memory for the duration of the call; output is freed by LocalFreeGuard.
    let ok = unsafe {
        CryptUnprotectData(
            &input,
            ptr::null_mut(),
            ptr::null(),
            ptr::null(),
            ptr::null(),
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut output,
        )
    };
    if ok == 0 {
        return Err(PlatformError);
    }
    let _guard = LocalFreeGuard(output.pbData);
    if output.cbData == 0 {
        return Ok(Vec::new());
    }
    if output.pbData.is_null() {
        return Err(PlatformError);
    }
    // SAFETY: CryptUnprotectData succeeded and returned a valid non-null buffer of cbData bytes.
    let bytes = unsafe { std::slice::from_raw_parts(output.pbData, output.cbData as usize) };
    Ok(bytes.to_vec())
}
