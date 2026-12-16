//! The Freefall brain in Rust: it looks at the screen, asks a model for
//! command lines, checks each line and sends it to the client to run.
//!
//! The Python brain (`src/freefall`) stays the reference. The pure parts are
//! held to it by `tests/parity.rs`, whose inputs and answers come from the
//! Python code (`clients/scripts/gen_brain_data.py`).

pub mod acting;
pub mod app_notes;
pub mod config;
pub mod data;
pub mod decide;
pub mod doctor;
pub mod egress;
pub mod frame;
pub mod gate;
pub mod http;
pub mod image;
pub mod instant;
pub mod named;
pub mod phrases;
pub mod planner;
pub mod prompt;
pub mod providers;
pub mod redact;
pub mod risk;
pub mod server;
pub mod session;
pub mod stream_guard;
pub mod tasks;
pub mod text;
pub mod timing;
pub mod url;
