//! Calling an object of the Kotlin side.

use std::sync::OnceLock;

use jni::objects::{GlobalRef, JObject};
use jni::{JNIEnv, JavaVM};

/// One that is there once the app has been on screen.
pub struct Bridge {
    name: &'static str,
    there: OnceLock<(JavaVM, GlobalRef)>,
}

impl Bridge {
    pub const fn new(name: &'static str) -> Self {
        Self {
            name,
            there: OnceLock::new(),
        }
    }

    pub fn attach(&self, env: &JNIEnv, object: &JObject) {
        let there = || Ok((env.get_java_vm()?, env.new_global_ref(object)?));
        match jni::errors::Result::<_>::from(there()) {
            Ok(there) => drop(self.there.set(there)),
            Err(e) => log::warn!("no {}: {e}", self.name),
        }
    }

    pub fn call<T>(
        &self,
        does: impl FnOnce(&mut JNIEnv, &GlobalRef) -> jni::errors::Result<T>,
    ) -> Option<T> {
        let (vm, object) = self.there.get()?;
        let mut env = vm.attach_current_thread().ok()?;
        let done = env.with_local_frame(8, |env| {
            let done = does(env, object);
            if env.exception_check()? {
                env.exception_describe()?;
                env.exception_clear()?;
            }
            done
        });
        done.inspect_err(|e| log::warn!("{}: {e}", self.name)).ok()
    }
}
