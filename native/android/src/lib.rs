//! Mandor's sessions on an Android phone: the interface of `mandor-ui` in its narrow layout, with
//! notifications by `java/com/otezz/mandornative/Push.kt`.
#![cfg(target_os = "android")]

use std::sync::{Mutex, OnceLock};

use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::{JNIEnv, JavaVM};
use mandor_ui::app::{Device, Registration};

rune::android_main!(start);

fn start() {
    mandor_ui::phone::run_with(&PUSH);
}

/// `Push.kt`'s object, once the app has been on screen.
static THERE: OnceLock<(JavaVM, GlobalRef)> = OnceLock::new();
static TOLD: Mutex<Option<Box<dyn Fn() + Send>>> = Mutex::new(None);
static PUSH: Push = Push;

struct Push;

impl Push {
    fn call<T>(
        &self,
        does: impl FnOnce(&mut JNIEnv, &GlobalRef) -> jni::errors::Result<T>,
    ) -> Option<T> {
        let (vm, push) = THERE.get()?;
        let mut env = vm.attach_current_thread().ok()?;
        let done = env.with_local_frame(8, |env| {
            let done = does(env, push);
            if env.exception_check()? {
                env.exception_describe()?;
                env.exception_clear()?;
            }
            done
        });
        done.inspect_err(|e| log::warn!("notifications: {e}")).ok()
    }

    fn tell(&self, name: &str, words: &str) {
        self.call(|env, push| {
            let words = env.new_string(words)?;
            let words = JValue::Object(&words);
            env.call_method(push, name, "(Ljava/lang/String;)V", &[words])?;
            Ok(())
        });
    }
}

impl Device for Push {
    fn look(&self) -> Option<Registration> {
        let words = self.call(|env, push| {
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
        self.call(|env, push| env.call_method(push, "turnOff", "()V", &[]).map(drop));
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
extern "system" fn Java_com_otezz_mandornative_Push_attach(env: JNIEnv, push: JObject) {
    let there = || Ok((env.get_java_vm()?, env.new_global_ref(&push)?));
    match jni::errors::Result::<_>::from(there()) {
        Ok(there) => drop(THERE.set(there)),
        Err(e) => log::warn!("no notifications: {e}"),
    }
}

// SAFETY: nothing else has this name.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_com_otezz_mandornative_Push_changed(_: JNIEnv, _: JObject) {
    if let Some(told) = &*TOLD.lock().unwrap_or_else(|e| e.into_inner()) {
        told();
    }
}
