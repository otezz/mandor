//! The camera's screen of `scan.m`, and which of the codes it sees count.

use std::ffi::{CStr, c_char};
use std::sync::Mutex;

use mandor_ui::app::{Found, Scanner, is_mandors};

static WAITING: Mutex<Option<Found>> = Mutex::new(None);

pub struct Camera;

// SAFETY: `scan.m` defines it so, and it may be called on any thread.
#[allow(unsafe_code)]
unsafe extern "C" {
    safe fn mandor_scan(
        seen: extern "C" fn(*const c_char) -> bool,
        ended: extern "C" fn(*const c_char),
    );
}

impl Scanner for Camera {
    fn scan(&self, found: Found) {
        *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
        mandor_scan(seen, ended);
    }
}

fn waiting() -> Option<Found> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

fn text(words: *const c_char) -> Option<String> {
    if words.is_null() {
        return None;
    }
    // SAFETY: `scan.m` only passes null or the text of an NSString, which outlives the call.
    #[allow(unsafe_code)]
    let words = unsafe { CStr::from_ptr(words) };
    Some(words.to_string_lossy().into_owned())
}

extern "C" fn seen(code: *const c_char) -> bool {
    let Some(code) = text(code).filter(|c| is_mandors(c)) else {
        return false;
    };
    if let Some(found) = waiting() {
        found(Ok(code));
    }
    true
}

extern "C" fn ended(why: *const c_char) {
    if let (Some(found), Some(why)) = (waiting(), text(why)) {
        found(Err(why));
    }
}
