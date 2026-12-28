//! The phone's own camera app, opened by `Shoot.kt`, which hands over the picture.

use std::sync::Mutex;

use jni::JNIEnv;
use jni::objects::{JByteArray, JObject, JString};
use mandor_ui::app::{Camera, Taken};

use crate::bridge::Bridge;

static KOTLIN: Bridge = Bridge::new("camera");
static WAITING: Mutex<Option<Taken>> = Mutex::new(None);

pub struct Shoot;

impl Camera for Shoot {
    fn shoot(&self, taken: Taken) {
        *WAITING.lock().unwrap_or_else(|e| e.into_inner()) = Some(taken);
        KOTLIN.call(|env, shoot| env.call_method(shoot, "open", "()V", &[]).map(drop));
    }
}

fn tell(taken: Result<Vec<u8>, String>) {
    let waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(waiting) = waiting {
        waiting(taken);
    }
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Shoot_attach(env: JNIEnv, shoot: JObject) {
    KOTLIN.attach(&env, &shoot);
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Shoot_taken(
    env: JNIEnv,
    _: JObject,
    picture: JByteArray,
) {
    if let Ok(picture) = env.convert_byte_array(&picture) {
        tell(Ok(picture));
    }
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Shoot_failed(
    mut env: JNIEnv,
    _: JObject,
    why: JString,
) {
    if let Ok(why) = env.get_string(&why) {
        tell(Err(why.into()));
    }
}
