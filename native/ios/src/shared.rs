//! Where `share/share.m`, Mandor's part in the share sheet, leaves what it gets.

use std::ffi::{CStr, OsStr, c_char};
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;

// SAFETY: `shared.m` defines it so.
#[allow(unsafe_code)]
unsafe extern "C" {
    fn mandor_shared_folder(path: *mut c_char, size: usize) -> bool;
}

/// None when the app was signed without it.
pub fn folder() -> Option<PathBuf> {
    let mut path = [0_u8; 1024];
    // SAFETY: it writes at most as many bytes as there are.
    #[allow(unsafe_code)]
    let found = unsafe { mandor_shared_folder(path.as_mut_ptr().cast(), path.len()) };
    let path = CStr::from_bytes_until_nul(&path).ok().filter(|_| found)?;
    Some(OsStr::from_bytes(path.to_bytes()).into())
}
