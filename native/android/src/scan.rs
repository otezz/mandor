//! The camera's screen of `Scan.kt`, and reading the codes in its pictures.

use std::sync::Mutex;

use jni::JNIEnv;
use jni::objects::{JByteArray, JObject, JString};
use jni::sys::{jint, jstring};
use mandor_ui::app::{Found, Scanner, is_mandors};

use crate::bridge::Bridge;

static KOTLIN: Bridge = Bridge::new("scanner");
static WAITING: Mutex<Option<Found>> = Mutex::new(None);

pub struct Camera;

impl Scanner for Camera {
    fn scan(&self, found: Found) {
        *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(found);
        KOTLIN.call(|env, scan| env.call_method(scan, "open", "()V", &[]).map(drop));
    }
}

fn tell(found: Result<String, String>) {
    let waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(waiting) = waiting {
        waiting(found);
    }
}

/// Mandor's link among the codes in a picture; an empty one when there are only others.
fn link_in(luma: &[u8], width: usize, height: usize, stride: usize) -> Option<String> {
    // The last row may end without its padding.
    if stride < width || luma.len() < stride * height.checked_sub(1)? + width {
        return None;
    }
    let mut picture =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| luma[y * stride + x]);
    let codes = picture.detect_grids();
    let mut codes = codes.iter().filter_map(|c| Some(c.decode().ok()?.1));
    let first = codes.next()?;
    let all = std::iter::once(first).chain(codes);
    Some(all.into_iter().find(|c| is_mandors(c)).unwrap_or_default())
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Scan_attach(env: JNIEnv, scan: JObject) {
    KOTLIN.attach(&env, &scan);
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Scan_read(
    env: JNIEnv,
    _: JObject,
    luma: JByteArray,
    width: jint,
    height: jint,
    stride: jint,
) -> jstring {
    let read = || {
        let luma = env.convert_byte_array(&luma).ok()?;
        let (w, h, stride) = (width as usize, height as usize, stride as usize);
        let link = std::panic::catch_unwind(|| link_in(&luma, w, h, stride)).ok()??;
        env.new_string(link).ok()
    };
    read().map_or(std::ptr::null_mut(), |link| link.into_raw())
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Scan_found(
    mut env: JNIEnv,
    _: JObject,
    link: JString,
) {
    if let Ok(link) = env.get_string(&link) {
        tell(Ok(link.into()));
    }
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Scan_failed(
    mut env: JNIEnv,
    _: JObject,
    why: JString,
) {
    if let Ok(why) = env.get_string(&why) {
        tell(Err(why.into()));
    }
}
