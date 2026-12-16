//! The same calls for Java: `app.freefall.Brain` (`clients/android`).

use std::sync::Arc;
use std::time::Duration;

use jni::EnvUnowned;
use jni::errors::{Result, ThrowRuntimeExAndDefault};
use jni::objects::{JByteArray, JClass, JString};
use jni::sys::{jboolean, jint, jlong};

use crate::Phone;

/// Java holds the session as a number. Each call keeps it alive while it runs.
fn phone(handle: jlong) -> Option<Arc<Phone>> {
    let p = handle as *const Phone;
    // SAFETY: the number came from `create` and Java zeroes it before `free`.
    (!p.is_null()).then(|| unsafe {
        Arc::increment_strong_count(p);
        Arc::from_raw(p)
    })
}

/// Throws with the reason when the settings are wrong.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_freefall_Brain_create<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    settings: JString<'l>,
) -> jlong {
    env.with_env(|env| -> Result<jlong> {
        match Phone::new(&settings.try_to_string(env)?) {
            Ok(p) => Ok(Arc::into_raw(Arc::new(p)) as jlong),
            Err(e) => {
                env.throw(e)?;
                Ok(0)
            }
        }
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_freefall_Brain_send<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    handle: jlong,
    message: JString<'l>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean> {
        let message = message.try_to_string(env)?;
        Ok(phone(handle).is_some_and(|p| p.send(&message).is_ok()))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_freefall_Brain_frame<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    handle: jlong,
    jpeg: JByteArray<'l>,
    about: JString<'l>,
) -> jboolean {
    env.with_env(|env| -> Result<jboolean> {
        let (jpeg, about) = (env.convert_byte_array(&jpeg)?, about.try_to_string(env)?);
        Ok(phone(handle).is_some_and(|p| p.frame(&jpeg, &about).is_ok()))
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

/// The next message, or null after `timeout_ms`.
#[unsafe(no_mangle)]
pub extern "system" fn Java_app_freefall_Brain_next<'l>(
    mut env: EnvUnowned<'l>,
    _: JClass<'l>,
    handle: jlong,
    timeout_ms: jint,
) -> JString<'l> {
    env.with_env(|env| -> Result<JString<'l>> {
        let wait = Duration::from_millis(timeout_ms.max(0) as u64);
        match phone(handle).and_then(|p| p.next(wait)) {
            Some(text) => env.new_string(text),
            None => Ok(JString::default()),
        }
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_app_freefall_Brain_free<'l>(mut env: EnvUnowned<'l>, _: JClass<'l>, handle: jlong) {
    env.with_env(|_| -> Result<()> {
        if handle != 0 {
            // SAFETY: gives up the count `create` handed to Java, once.
            drop(unsafe { Arc::from_raw(handle as *const Phone) });
        }
        Ok(())
    })
    .resolve::<ThrowRuntimeExAndDefault>()
}
