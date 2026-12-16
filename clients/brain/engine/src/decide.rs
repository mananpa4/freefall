//! Deciders: bounded, typed judgments from a fast model or the offline check.
//! Port of `freefall/decide/`.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

use crate::config::{Config, split_spec};
use crate::data::words as w;
use crate::frame::Frame;
use crate::http::{Http, post_json};
use crate::providers::{self, Message, Part, Provider};
use crate::risk;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Predicate,
    Score,
}

#[derive(Debug, Clone)]
pub struct Question {
    pub name: &'static str,
    pub kind: Kind,
    pub instructions: &'static str,
    pub levels: u32,
}

pub fn step_done() -> Question {
    Question {
        name: "step_done",
        kind: Kind::Predicate,
        instructions: w::Q_STEP_DONE,
        levels: 0,
    }
}

pub fn needs_replan() -> Question {
    Question {
        name: "needs_replan",
        kind: Kind::Predicate,
        instructions: w::Q_NEEDS_REPLAN,
        levels: 0,
    }
}

pub fn risk_question() -> Question {
    Question {
        name: "risk",
        kind: Kind::Score,
        instructions: w::Q_RISK,
        levels: LEVELS,
    }
}

pub const LEVELS: u32 = 5;

#[derive(Debug, Clone, PartialEq)]
pub struct Answer {
    pub name: String,
    /// A probability (0..1) for a predicate, a level (0..levels-1) for a score.
    pub value: Option<f64>,
}

/// Why a decider gave no answer.
#[derive(Debug, Clone, PartialEq)]
pub enum DecideError {
    /// It could not be reached or timed out: the gate uses the offline check.
    Failed(String),
    /// It answered, with nothing usable: the gate asks.
    Malformed(String),
}

pub trait Decider: Send + Sync {
    fn name(&self) -> String;
    fn decide(&self, questions: &[Question], text: &str, images: &[Frame]) -> Result<Vec<Answer>, DecideError>;
}

pub struct Local;

impl Decider for Local {
    fn name(&self) -> String {
        "local".into()
    }
    fn decide(&self, questions: &[Question], text: &str, _: &[Frame]) -> Result<Vec<Answer>, DecideError> {
        let value = |q: &Question| match (q.kind, q.name) {
            (Kind::Score, _) => risk::risk_level(text, q.levels),
            (_, "addressed_to_agent") if risk::imperative(text) => 0.85,
            (_, "addressed_to_agent") => 0.3,
            (_, "needs_replan") => 0.1,
            _ => 0.5,
        };
        Ok(questions.iter().map(|q| answer(q, value(q))).collect())
    }
}

fn answer(q: &Question, v: f64) -> Answer {
    Answer {
        name: q.name.into(),
        value: Some(v),
    }
}

/// Scripted answers for tests and offline runs (`FREEFALL_FAKE_ANSWERS`).
#[derive(Default)]
pub struct Fake {
    pub answers: HashMap<String, f64>,
    pub delay: Duration,
}

impl Decider for Fake {
    fn name(&self) -> String {
        "fake".into()
    }
    fn decide(&self, questions: &[Question], _: &str, _: &[Frame]) -> Result<Vec<Answer>, DecideError> {
        std::thread::sleep(self.delay);
        let default = |q: &Question| if q.kind == Kind::Predicate { 0.5 } else { 0.0 };
        Ok(questions
            .iter()
            .map(|q| answer(q, self.answers.get(q.name).copied().unwrap_or_else(|| default(q))))
            .collect())
    }
}

/// Every question answered once, with a value in range (`structured.answers`).
fn validate(questions: &[Question], reply: &Value) -> Result<Vec<Answer>, DecideError> {
    let bad = |why: &str| DecideError::Malformed(why.to_string());
    let rows = reply
        .get("answers")
        .and_then(Value::as_array)
        .ok_or_else(|| bad("Decision reply is not a JSON answers object"))?;
    if rows.len() != questions.len() {
        return Err(bad("Incomplete or duplicate decision answers"));
    }
    let mut out = vec![];
    for q in questions {
        let row = rows
            .iter()
            .find(|r| r.get("name").and_then(Value::as_str) == Some(q.name))
            .ok_or_else(|| bad("Incomplete or duplicate decision answers"))?;
        let (kind, key, top) = match q.kind {
            Kind::Predicate => ("predicate", "probability", 1.0),
            Kind::Score => ("score", "score", f64::from(q.levels - 1)),
        };
        if row.get("type").is_some_and(|t| t != kind) {
            return Err(bad("Refusal or wrong type in a decision answer"));
        }
        let v = row.get(key).and_then(Value::as_f64).filter(|v| (0.0..=top).contains(v));
        out.push(answer(q, v.ok_or_else(|| bad("Invalid decision value"))?));
    }
    Ok(out)
}

/// JSON answers from any planner model (`structured:<provider spec>`).
pub struct Structured(pub Arc<dyn Provider>);

impl Decider for Structured {
    fn name(&self) -> String {
        format!("structured:{}", self.0.name())
    }
    fn decide(&self, questions: &[Question], text: &str, images: &[Frame]) -> Result<Vec<Answer>, DecideError> {
        let rows: Vec<Value> = questions
            .iter()
            .map(|q| {
                let score = q.kind == Kind::Score;
                json!({
                    "name": q.name, "type": if score { "score" } else { "predicate" },
                    "instructions": q.instructions, "options": null, "levels": score.then_some(q.levels),
                })
            })
            .collect();
        let payload = json!({"text": text, "state": null, "questions": rows});
        let messages = [
            Message::system(w::STRUCTURED_PROMPT),
            Message::user(&payload.to_string()),
        ];
        let mut raw = String::new();
        self.0
            .stream(&messages, images, 800.max(128 * questions.len() as u32), &mut |part| {
                if let Part::Text(d) = part {
                    raw.push_str(&d.text);
                }
                true
            })
            .map_err(DecideError::Failed)?;
        let mut body = raw.trim();
        if let Some(inner) = body.strip_prefix("```").and_then(|b| b.strip_suffix("```")) {
            body = inner.strip_prefix("json").unwrap_or(inner).trim();
        }
        let reply: Value =
            serde_json::from_str(body).map_err(|_| DecideError::Malformed("Decision reply is not JSON".into()))?;
        validate(questions, &reply)
    }
}

/// The OpenAI Decisions endpoint (`openai:gpt-6-luna`).
pub struct OpenAiDecisions {
    pub http: Arc<dyn Http>,
    pub key: String,
    pub base_url: String,
}

const DECISIONS_MODEL: &str = "gpt-6-luna";

impl Decider for OpenAiDecisions {
    fn name(&self) -> String {
        format!("openai:{DECISIONS_MODEL}")
    }
    fn decide(&self, questions: &[Question], text: &str, images: &[Frame]) -> Result<Vec<Answer>, DecideError> {
        let items: Vec<Value> = questions
            .iter()
            .map(|q| match q.kind {
                Kind::Predicate => json!({"name": q.name, "type": "predicate", "instructions": q.instructions}),
                Kind::Score => {
                    let level = |i: u32| json!({"label": i.to_string(), "description": format!("Level {i} on a scale from 0 to {}", q.levels - 1)});
                    let levels: Vec<Value> = (0..q.levels).map(level).collect();
                    json!({"name": q.name, "type": "score", "instructions": q.instructions, "levels": levels})
                }
            })
            .collect();
        let mut parts = vec![];
        if !text.is_empty() {
            parts.push(json!({"type": "input_text", "text": text}));
        }
        parts.extend(images.iter().map(providers::openai_image));
        let body = json!({
            "model": DECISIONS_MODEL,
            "input": [{"role": "user", "content": parts}],
            "questions": items,
        });
        let headers = [("authorization".to_string(), format!("Bearer {}", self.key))];
        let url = format!("{}/decisions", self.base_url);
        let reply =
            post_json(&*self.http, &url, &headers, &body, Duration::from_secs(30)).map_err(DecideError::Failed)?;
        validate(questions, &reply)
    }
}

/// Run a decider on its own thread; `None` when `give_up` says so first.
pub fn ask(
    decider: &Arc<dyn Decider>,
    questions: Vec<Question>,
    text: String,
    images: Vec<Frame>,
    timeout: Duration,
    give_up: &dyn Fn() -> bool,
) -> Option<Result<Vec<Answer>, DecideError>> {
    let (tx, rx) = std::sync::mpsc::channel();
    let d = decider.clone();
    std::thread::spawn(move || {
        let _ = tx.send(d.decide(&questions, &text, &images));
    });
    let end = Instant::now() + timeout;
    loop {
        let left = end.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left.min(Duration::from_millis(20))) {
            Ok(r) => return Some(r),
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Some(Err(DecideError::Failed("the decider crashed".into())));
            }
            Err(_) if give_up() => return None,
            Err(_) if left.is_zero() => return Some(Err(DecideError::Failed("TimeoutError".into()))),
            Err(_) => {}
        }
    }
}

/// `get_decider(spec)`.
pub fn get(spec: &str, cfg: &Config, http: &Arc<dyn Http>) -> Result<Arc<dyn Decider>, String> {
    let (kind, rest) = split_spec(spec);
    Ok(match kind.as_str() {
        "local" | "heuristic" | "none" => Arc::new(Local),
        "fake" => {
            let raw = std::env::var("FREEFALL_FAKE_ANSWERS").unwrap_or_default();
            let map: Map<String, Value> = if raw.is_empty() {
                Map::new()
            } else {
                serde_json::from_str(&raw).map_err(|_| "FREEFALL_FAKE_ANSWERS is not a JSON object")?
            };
            let ms: f64 = std::env::var("FREEFALL_FAKE_DECIDE_MS")
                .ok()
                .and_then(|v| v.parse().ok())
                .unwrap_or(0.0);
            Arc::new(Fake {
                answers: map.into_iter().filter_map(|(k, v)| Some((k, v.as_f64()?))).collect(),
                delay: Duration::from_secs_f64(ms.max(0.0) / 1000.0),
            })
        }
        "openai" | "openai-decisions" | "decisions" => {
            if !rest.is_empty() && rest != DECISIONS_MODEL {
                return Err(format!("Decisions requires {DECISIONS_MODEL}"));
            }
            Arc::new(OpenAiDecisions {
                http: http.clone(),
                key: cfg.api_key("openai").ok_or("no OpenAI API key (set OPENAI_API_KEY)")?,
                base_url: cfg.base_url("openai")?,
            })
        }
        "structured" => Arc::new(Structured(providers::get(&rest, cfg, http)?)),
        "jev" | "typesafe" | "nemotron" => {
            return Err(format!(
                "decider {kind:?} is not in the Rust brain yet; use the Python brain, or openai:, structured: or local"
            ));
        }
        _ => return Err(format!("unknown decider {kind:?}")),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_are_checked() {
        let q = [risk_question()];
        let ok = |v: Value| validate(&q, &v);
        assert_eq!(
            ok(json!({"answers": [{"name": "risk", "type": "score", "score": 2.5}]})).unwrap()[0].value,
            Some(2.5)
        );
        for bad in [
            json!({"answers": [{"name": "risk", "score": 7}]}),
            json!({"answers": [{"name": "risk", "score": "2"}]}),
            json!({"answers": [{"name": "risk", "type": "refusal", "score": 1}]}),
            json!({"answers": [{"name": "other", "score": 1}]}),
            json!({"answers": []}),
            json!({"error": "x"}),
        ] {
            assert!(matches!(ok(bad.clone()), Err(DecideError::Malformed(_))), "{bad}");
        }
    }
}
