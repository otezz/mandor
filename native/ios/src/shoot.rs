//! The iPhone's own camera screen, opened by `shoot.m`, which hands over the picture.

use std::ffi::{CStr, c_char};
use std::sync::Mutex;

use mandor_ui::app::{Camera, Taken};

static WAITING: Mutex<Option<Taken>> = Mutex::new(None);

pub struct Shoot;

// SAFETY: `shoot.m` defines it so, and it may be called on any thread.
#[allow(unsafe_code)]
unsafe extern "C" {
    safe fn mandor_shoot(
        taken: extern "C" fn(*const u8, usize),
        ended: extern "C" fn(*const c_char),
    );
}

impl Camera for Shoot {
    fn shoot(&self, taken: Taken) {
        *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(taken);
        mandor_shoot(self::taken, ended);
    }
}

fn waiting() -> Option<Taken> {
    WAITING.lock().unwrap_or_else(|e| e.into_inner()).take()
}

extern "C" fn taken(picture: *const u8, len: usize) {
    if picture.is_null() {
        return;
    }
    // SAFETY: `shoot.m` passes the bytes of an NSData, which outlives the call.
    #[allow(unsafe_code)]
    let picture = unsafe { std::slice::from_raw_parts(picture, len) };
    if let Some(waiting) = waiting() {
        waiting(Ok(picture.to_vec()));
    }
}

extern "C" fn ended(why: *const c_char) {
    let waiting = waiting();
    if why.is_null() {
        return;
    }
    // SAFETY: `shoot.m` only passes null or the text of an NSString, which outlives the call.
    #[allow(unsafe_code)]
    let why = unsafe { CStr::from_ptr(why) };
    if let Some(waiting) = waiting {
        waiting(Err(why.to_string_lossy().into_owned()));
    }
}
