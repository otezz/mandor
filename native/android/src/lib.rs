//! Mandor's sessions on an Android phone: the interface of `mandor-ui` in its narrow layout, with
//! notifications by `java/com/otezz/mandor/Push.kt` and a QR scanner by `Scan.kt`, and
//! pictures by `Shoot.kt`.
#![cfg(target_os = "android")]

mod bridge;
mod scan;
mod shoot;

use std::sync::Mutex;

use jni::JNIEnv;
use jni::objects::{JObject, JString, JValue};
use mandor_ui::app::{Device, Registration};
use mandor_ui::phone::Phone;

use bridge::Bridge;

rune::android_main!(start);

fn start() {
    mandor_ui::phone::run_with(Phone {
        built: mandor_ui::built!(),
        device: Some(&PUSH),
        scanner: Some(&scan::Camera),
        camera: Some(&shoot::Shoot),
        ..Default::default()
    });
}

/// `Push.kt`'s object, once the app has been on screen.
static THERE: Bridge = Bridge::new("notifications");
static TOLD: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);
static PUSH: Push = Push;

struct Push;

impl Push {
    fn tell(&self, name: &str, words: &str) {
        THERE.call(|env, push| {
            let words = env.new_string(words)?;
            let words = JValue::Object(&words);
            env.call_method(push, name, "(Ljava/lang/String;)V", &[words])?;
            Ok(())
        });
    }
}

impl Device for Push {
    fn look(&self) -> Option<Registration> {
        let words = THERE.call(|env, push| {
            let words = env.call_method(push, "look", "()Ljava/lang/String;", &[])?;
            let words = JString::from(words.l()?);
            Ok(String::from(env.get_string(&words)?))
        })?;
        Registration::read(&words)
    }

    fn turn_on(&self, key: &str) {
        self.tell("turnOn", key);
    }

    fn turn_off(&self) {
        THERE.call(|env, push| env.call_method(push, "turnOff", "()V", &[]).map(drop));
    }

    fn showing(&self, sessions: &[String]) {
        self.tell("showing", &sessions.join("\n"));
    }

    fn on_change(&self, told: Box<dyn Fn() + Send>) {
        *TOLD.lock().unwrap_or_else(|e| e.into_inner()) = Some(told);
    }
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandor_Push_attach(env: JNIEnv, push: JObject) {
    THERE.attach(&env, &push);
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandor_Push_changed(_: JNIEnv, _: JObject) {
    if let Some(told) = &*TOLD.lock().unwrap_or_else(|e| e.into_inner()) {
        told();
    }
}
