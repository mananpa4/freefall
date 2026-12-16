//! The brain inside a phone app. The app and this library exchange JSON
//! objects with an `op`; everything that decides is here, the app only shows
//! things and does what an `act` says.
//!
//! App to library (`Phone::send`):
//! - `say {text}`: the user's request. `stop`: end the task now.
//! - `done {id, ok, error?}`: the answer to `act`.
//! - `answer {id, approved}`: the answer to `confirm`.
//! - `http {id, status, type}`, then `http {id, data}`..., then
//!   `http {id, end, error?}`: the answer to `http`.
//!
//! Library to app (`Phone::next`):
//! - `working {on}`: a task started or nothing runs any more.
//! - `label {label}`, `say {text}`, `error {code, message}`,
//!   `task {title, state, notes}`.
//! - `confirm {id, summary, seconds}`: ask the user. No answer is a no.
//! - `act {id, do, ...}`: tap, long_press, swipe, type, key, open, press,
//!   focus, set_text. Points are fractions (0 to 1) of the screenshot.
//! - `draw {verb, ...}`: mark the screen (Guide), in fractions too.
//! - `http {id, url, headers, body, timeout_ms}`, `http_cancel {id}`.
//!
//! Screenshots come through `Phone::frame`, with the controls on them.

#[cfg(target_os = "android")]
mod android;
mod bridge;
mod ffi;
mod phone;

pub use phone::Phone;
