//! The C functions (iOS): `clients/mobile/include/freefall.h`.

use std::ffi::{CStr, CString, c_char};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::time::Duration;

use crate::Phone;

fn own(text: &str) -> *mut c_char {
    CString::new(text.replace('\0', "")).unwrap_or_default().into_raw()
}

/// # Safety
/// `p` is null or a C string that outlives the result.
unsafe fn read<'a>(p: *const c_char) -> &'a str {
    if p.is_null() {
        return "";
    }
    unsafe { CStr::from_ptr(p) }.to_str().unwrap_or("")
}

/// Start a session. Null on failure: then `*error` is a message to release
/// with `freefall_text_free`.
///
/// # Safety
/// `settings` is a C string; `error` is null or writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn freefall_new(settings: *const c_char, error: *mut *mut c_char) -> *mut Phone {
    let settings = unsafe { read(settings) };
    match catch_unwind(|| Phone::new(settings)).unwrap_or_else(|_| Err("internal error".into())) {
        Ok(p) => Box::into_raw(Box::new(p)),
        Err(e) => {
            if !error.is_null() {
                unsafe { *error = own(&e) };
            }
            std::ptr::null_mut()
        }
    }
}

/// Send one message. False when it was refused.
///
/// # Safety
/// `phone` is null or a live session; `message` is a C string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn freefall_send(phone: *const Phone, message: *const c_char) -> bool {
    let (phone, message) = unsafe { (phone.as_ref(), read(message)) };
    let sent = || phone.is_some_and(|p| p.send(message).is_ok());
    catch_unwind(AssertUnwindSafe(sent)).unwrap_or(false)
}

/// Give it a screenshot. False when it was refused.
///
/// # Safety
/// As `freefall_send`; `jpeg` is null or points to `len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn freefall_frame(
    phone: *const Phone,
    jpeg: *const u8,
    len: usize,
    about: *const c_char,
) -> bool {
    if jpeg.is_null() {
        return false;
    }
    let (phone, about) = unsafe { (phone.as_ref(), read(about)) };
    let jpeg = unsafe { std::slice::from_raw_parts(jpeg, len) };
    let taken = || phone.is_some_and(|p| p.frame(jpeg, about).is_ok());
    catch_unwind(AssertUnwindSafe(taken)).unwrap_or(false)
}

/// The next message for the app, or null after `timeout_ms`. Release it with
/// `freefall_text_free`.
///
/// # Safety
/// `phone` is null or a live session.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn freefall_next(phone: *const Phone, timeout_ms: u32) -> *mut c_char {
    let phone = unsafe { phone.as_ref() };
    let next = || phone.and_then(|p| p.next(Duration::from_millis(timeout_ms.into())));
    let text = catch_unwind(AssertUnwindSafe(next)).unwrap_or(None);
    text.map_or(std::ptr::null_mut(), |t| own(&t))
}

/// # Safety
/// `text` is null or came from this library, and is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn freefall_text_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

/// End the session.
///
/// # Safety
/// `phone` is null or came from `freefall_new`; no other call still uses it,
/// and it is freed once.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn freefall_free(phone: *mut Phone) {
    if !phone.is_null() {
        let phone = unsafe { Box::from_raw(phone) };
        let _ = catch_unwind(AssertUnwindSafe(|| drop(phone)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_session_through_c() {
        let c = |s: &str| CString::new(s).unwrap();
        unsafe {
            let mut error = std::ptr::null_mut();
            assert!(freefall_new(c("{").as_ptr(), &mut error).is_null());
            assert!(read(error).starts_with("config:"));
            freefall_text_free(error);
            let settings = c(r#"{"data_dir": "/nowhere", "provider": "fake:demo"}"#);
            let p = freefall_new(settings.as_ptr(), std::ptr::null_mut());
            assert!(!p.is_null());
            let first = freefall_next(p, 1000);
            assert!(read(first).contains("Listening"));
            freefall_text_free(first);
            let second = freefall_next(p, 1000);
            assert!(read(second).contains("working"));
            freefall_text_free(second);
            assert!(!freefall_send(p, c("nonsense").as_ptr()));
            assert!(!freefall_frame(p, [1u8, 2].as_ptr(), 2, c("{}").as_ptr()));
            assert!(freefall_next(p, 1).is_null());
            freefall_free(p);
        }
    }
}
