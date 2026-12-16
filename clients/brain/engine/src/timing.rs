//! The clocks of one command (`freefall/clock.py`), in session seconds.

use serde_json::{Value, json};

#[derive(Debug, Clone, Default)]
pub struct Timing {
    pub turn: u32,
    pub index: u32,
    pub command: String,
    pub frame_t: f64,
    pub request_t: f64,
    pub headers_t: Option<f64>,
    pub line_start_t: f64,
    pub line_done_t: f64,
    pub dispatched_t: Option<f64>,
    pub app_response_t: Option<f64>,
    pub app_frame_seq: Option<u64>,
    pub feedback_t: Option<f64>,
    pub cmd_id: String,
    /// "allow", "confirm" or "deny"; "" when it was never decided.
    pub verdict: &'static str,
    pub error: Option<String>,
    /// A refusal that does not end the turn.
    pub soft: bool,
    /// Never sent: the run stopped first, or it repeated the last turns.
    pub skipped: bool,
    pub(crate) reported: Option<(f64, Option<f64>)>,
}

fn ms(a: Option<f64>, b: Option<f64>) -> Value {
    match (a, b) {
        (Some(a), Some(b)) => json!(((b - a) * 10_000.0).round() / 10.0),
        _ => Value::Null,
    }
}

impl Timing {
    /// A line that did not come from a model turn.
    pub fn now(turn: u32, index: u32, command: &str, frame_t: f64, now: f64) -> Timing {
        Timing {
            turn,
            index,
            command: command.into(),
            frame_t,
            request_t: now,
            headers_t: Some(now),
            line_start_t: now,
            line_done_t: now,
            ..Timing::default()
        }
    }

    pub fn report(&mut self) -> Value {
        self.reported = self.app_response_t.map(|t| (t, self.feedback_t));
        let headers = self.headers_t.or(Some(self.request_t));
        json!({
            "cmd_id": self.cmd_id,
            "obs": ms(Some(self.frame_t), Some(self.request_t)),
            "net": ms(Some(self.request_t), self.headers_t),
            "inf": ms(headers, Some(self.line_start_t)),
            "line": ms(Some(self.line_start_t), Some(self.line_done_t)),
            "disp": ms(Some(self.line_done_t), self.dispatched_t),
            "app": ms(self.dispatched_t, self.app_response_t),
            "fb": ms(self.app_response_t, self.feedback_t),
        })
    }

    /// It gained an app response or a feedback time since it was reported.
    pub fn has_news(&self) -> bool {
        let now = self.app_response_t.map(|t| (t, self.feedback_t));
        !self.cmd_id.is_empty() && now.is_some() && now != self.reported
    }
}
