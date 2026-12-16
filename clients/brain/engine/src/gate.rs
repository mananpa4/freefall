//! The safety gate: rules, the risk score, the name floor, the fast path and
//! the verdict in command order. Port of `SafetyGate` in
//! `freefall/safety/gate.py`; the pure rules are in the `freefall-gate` crate.

use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use freefall_gate::rules::{self, CHORD_MODIFIERS, LINE_BREAKS, TEXT_VERBS, has_line_break, typed_key, unside};
use freefall_gate::{Action, Platform, Rules};
use freefall_lines::commands::{Command, element_name, quote};
use freefall_lines::elements::element_role;
use freefall_pycompat::re::PyRe;
use freefall_pycompat::text::{digit_value, is_format_char, len, lower, prefix, strip};
use serde_json::{Map, Value};

use crate::data::words as w;
use crate::decide::{self, Answer, DecideError, Decider, LEVELS};
use crate::frame::Frame;
use crate::risk::{backs_out, risky};
use crate::text::{letter_script, normalize, readings};

/// An accessibility element as the table gives it (untrusted app text).
pub type Element = Map<String, Value>;

const NAME_KEYS: &[&str] = &["title", "label", "placeholder", "help", "id"];
const ELEMENT_REF_VERBS: &[&str] = &[
    "el_press",
    "el_type",
    "el_focus",
    "el_point",
    "el_box",
    "el_circle",
    "el_arrow",
    "el_highlight",
    "el_step",
    "el_label",
    "el_answer",
    "el_card",
    "el_marker",
];
/// The client refused a fast line because the field took no AX focus.
pub const AX_FOCUS_FAILED: &str = "ax_focus_failed";
const TYPED_LINE_CAP: usize = 4000;
const TYPED_LINE_NOTE: &str = " (the whole typed line)";
const UNKNOWN_FOCUS: &str = "the focused element is unknown";

fn text_of<'a>(el: &'a Element, k: &str) -> Option<&'a str> {
    el.get(k).and_then(Value::as_str).map(strip).filter(|s| !s.is_empty())
}

fn name_of(el: &Element) -> String {
    element_name(&Value::Object(el.clone()))
}

/// `button "Send"`, or `button in "Message actions"` when it has no name.
pub fn describe_element(el: &Element) -> String {
    let (role, name) = (element_role(el), name_of(el));
    if !name.is_empty() {
        return format!("{role} {}", quote(prefix(&name, 80)));
    }
    match text_of(el, "ancestor") {
        Some(a) => format!("{role} in {}", quote(prefix(a, 80))),
        None => role,
    }
}

/// Every name the element goes by.
fn element_names(el: &Element) -> Vec<&str> {
    let out: Vec<&str> = NAME_KEYS.iter().filter_map(|k| text_of(el, k)).collect();
    if out.is_empty() {
        return text_of(el, "ancestor").into_iter().collect();
    }
    out
}

/// The element an element line carries.
pub fn command_element(cmd: &Command) -> Option<&Element> {
    cmd.args
        .get("element")
        .and_then(Value::as_object)
        .filter(|_| is_element_ref(&cmd.verb))
}

pub fn is_element_ref(verb: &str) -> bool {
    verb.starts_with("el_") || ELEMENT_REF_VERBS.contains(&verb)
}

/// The line and what an element id stands for.
pub fn describe_command(cmd: &Command) -> String {
    match command_element(cmd) {
        Some(el) => format!("{} ({})", cmd.raw, describe_element(el)),
        None => cmd.raw.clone(),
    }
}

pub fn arg_str<'a>(cmd: &'a Command, k: &str) -> Option<&'a str> {
    cmd.args.get(k).and_then(Value::as_str)
}

pub fn arg_keys(cmd: &Command) -> Vec<String> {
    let keys = cmd.args.get("keys").and_then(Value::as_array);
    keys.into_iter()
        .flatten()
        .filter_map(|k| k.as_str().map(str::to_string))
        .collect()
}

/// What the rules read of a command.
pub fn rule_command(cmd: &Command) -> rules::Command {
    rules::Command {
        verb: cmd.verb.clone(),
        text: arg_str(cmd, "text").map(str::to_string),
        keys: cmd.args.contains_key("keys").then(|| arg_keys(cmd)),
        key: arg_str(cmd, "key").map(str::to_string),
        modifier: cmd.args.get("modifier").and_then(Value::as_bool),
    }
}

/// A field name the fast path understands, naming nothing sensitive.
pub fn fast_name_ok(text: &str) -> bool {
    static SENSITIVE: OnceLock<PyRe> = OnceLock::new();
    let n = normalize(text);
    if n.chars().any(|c| digit_value(c).is_some()) {
        return false;
    }
    let scripts: Vec<u8> = n.chars().filter_map(letter_script).collect();
    let mixed = scripts.contains(&1) && scripts.contains(&2);
    if scripts.len() < 2 || scripts.contains(&0) || mixed || risky(text) {
        return false;
    }
    let sensitive = SENSITIVE.get_or_init(|| PyRe::plain(w::SENSITIVE_FIELD));
    !readings(text).iter().any(|r| sensitive.is_search(r))
}

/// One line of plain text: no line break, control or format character.
pub fn plain_line(text: &str) -> bool {
    !has_line_break(text) && !text.chars().any(|c| c.is_control() || is_format_char(c))
}

/// Where typed text can first move focus out of the field: a control
/// character other than a line break (Tab, backtab, Escape ...).
pub fn leaves_field_at(text: &str) -> Option<usize> {
    text.char_indices()
        .find(|(_, c)| c.is_control() && !LINE_BREAKS.contains(c))
        .map(|(i, _)| i)
}

fn tab_then_press(text: &str) -> bool {
    leaves_field_at(text).is_some_and(|i| text[i..].contains(' ') || has_line_break(&text[i..]))
}

fn is_text(cmd: &Command) -> bool {
    TEXT_VERBS.contains(&cmd.verb.as_str())
}

/// Space or Return reaching whatever has focus.
fn presses_focus(cmd: &Command) -> bool {
    let text = arg_str(cmd, "text").unwrap_or("");
    rules::is_focus_key(&rule_command(cmd)) || is_text(cmd) && (text.contains(' ') || has_line_break(text))
}

/// 13 to 19 digits, maybe in groups, that pass the card checksum. Only in the
/// Rust brain.
pub fn has_card_number(text: &str) -> bool {
    let luhn = |d: &[u32]| {
        let doubled = |n: u32| if n > 4 { n * 2 - 9 } else { n * 2 };
        let each = d.iter().rev().enumerate();
        let sum: u32 = each.map(|(i, n)| if i % 2 == 1 { doubled(*n) } else { *n }).sum();
        sum.is_multiple_of(10) && d.iter().any(|n| *n != d[0])
    };
    text.split(|c: char| !c.is_ascii_digit() && !matches!(c, ' ' | '-'))
        .any(|run| {
            let digits: Vec<u32> = run.chars().filter_map(|c| c.to_digit(10)).collect();
            (13..=19).contains(&digits.len()) && luhn(&digits)
        })
}

/// Text typed since the last Return, for the whole session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TypedLine {
    pub text: String,
    pub overflow: bool,
}

/// The text after its last line break that ends a line (a backslash before
/// the break continues it).
fn line_after(text: &str) -> Option<&str> {
    let mut found = None;
    let mut before = '\0';
    for (i, c) in text.char_indices() {
        if LINE_BREAKS.contains(&c) && before != '\\' {
            found = Some(&text[i + c.len_utf8()..]);
        }
        before = c;
    }
    found
}

#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    pub action: Action,
    pub reason: String,
    /// 0..1.
    pub risk: Option<f64>,
    pub backend: String,
    /// Allowed by the fast path, without a decider call.
    pub fast: bool,
}

impl Verdict {
    pub fn new(action: Action, reason: impl Into<String>) -> Verdict {
        Verdict {
            action,
            reason: reason.into(),
            risk: None,
            backend: String::new(),
            fast: false,
        }
    }

    /// The same score with another outcome.
    fn turned(&self, action: Action, reason: impl Into<String>) -> Verdict {
        Verdict {
            risk: self.risk,
            backend: self.backend.clone(),
            ..Verdict::new(action, reason)
        }
    }
}

/// The score on 0..1, or None when it is unusable.
fn normalized_score(a: &Answer) -> Option<f64> {
    let top = f64::from(LEVELS - 1);
    a.value.filter(|s| (0.0..=top).contains(s)).map(|s| s / top)
}

#[derive(Clone)]
pub struct Gate {
    pub rules: Rules,
    pub decider: Option<Arc<dyn Decider>>,
    pub threshold: f64,
    pub timeout: Duration,
    pub confirmations: bool,
    pub fast_path: bool,
    pub line: TypedLine,
    /// Keys the client says are down, named as the gate names them. A key
    /// either side holds counts.
    pub reported: Vec<String>,
}

/// Where a line lands, as the planner knows it.
#[derive(Debug, Clone, Default)]
pub struct Landing {
    /// Elements under the point, or with keyboard focus.
    pub targets: Vec<Element>,
    /// Keys earlier planned lines hold down.
    pub held: Vec<String>,
}

impl Gate {
    pub fn new(platform: Platform, decider: Option<Arc<dyn Decider>>) -> Gate {
        Gate {
            rules: Rules::new(platform),
            decider,
            threshold: 0.6,
            timeout: Duration::from_millis(2500),
            confirmations: true,
            fast_path: true,
            line: TypedLine::default(),
            reported: vec![],
        }
    }

    fn with_reported(&self, held: &[String]) -> Vec<String> {
        held.iter().chain(&self.reported).cloned().collect()
    }

    pub fn held_keys(&self) -> BTreeSet<String> {
        self.rules.held_keys(&self.reported)
    }

    pub fn mouse_held(&self) -> bool {
        self.rules.mouse_held(&self.reported)
    }

    /// Typed characters go down as chords, not text.
    fn chords(&self) -> bool {
        self.held_keys().iter().any(|k| CHORD_MODIFIERS.contains(&k.as_str()))
    }

    /// The line runs what was typed: Return, or Control+M / Control+J.
    fn enters_line(&self, cmd: &Command) -> bool {
        let control = self.held_keys().contains("control");
        let keys: Vec<String> = match cmd.verb.as_str() {
            "press" => arg_keys(cmd).iter().map(|k| unside(k)).collect(),
            "hold" => arg_str(cmd, "key").map(unside).into_iter().collect(),
            _ if is_text(cmd) => {
                let text = arg_str(cmd, "text").unwrap_or("");
                return if control {
                    text.chars()
                        .any(|c| matches!(typed_key(c).as_str(), "m" | "j" | "return"))
                } else {
                    has_line_break(text)
                };
            }
            _ => return false,
        };
        let has = |k: &str| keys.iter().any(|x| x == k);
        has("return") || (control || has("control")) && (has("m") || has("j"))
    }

    fn elements<'a>(cmd: &'a Command, targets: &'a [Element]) -> Vec<&'a Element> {
        match command_element(cmd) {
            Some(el) => vec![el],
            None => targets.iter().collect(),
        }
    }

    /// Why the action asks whatever the score.
    fn floor(cmd: &Command, targets: &[Element]) -> Option<String> {
        if is_text(cmd) && has_card_number(arg_str(cmd, "text").unwrap_or("")) {
            return Some("types a payment card number".into());
        }
        for el in Self::elements(cmd, targets) {
            if element_names(el).iter().any(|n| risky(n)) {
                return Some(format!("target is {}", describe_element(el)));
            }
            if let Some(dialog) = text_of(el, "dialog")
                && risky(dialog)
                && !backs_out(&name_of(el))
            {
                let (what, where_) = (describe_element(el), quote(prefix(dialog, 80)));
                return Some(format!("target is {what} in dialog {where_}"));
            }
        }
        None
    }

    /// An ordinary named text field the fast path may act on.
    fn fast_field(el: &Element) -> bool {
        let role = el.get("role").and_then(Value::as_str).unwrap_or("");
        let names = element_names(el);
        matches!(role, "AXTextField" | "AXSearchField")
            && !lower(text_of(el, "subrole").unwrap_or("")).contains("secure")
            && !name_of(el).is_empty()
            && text_of(el, "dialog").is_none()
            && !names.is_empty()
            && names.iter().all(|n| fast_name_ok(n))
    }

    fn fast_allow(&self, cmd: &Command, held: &[String]) -> Option<String> {
        if !self.fast_path || self.rules.mode == "off" || !matches!(cmd.verb.as_str(), "el_press" | "el_type") {
            return None;
        }
        if !self.rules.held_keys(held).is_empty() || self.rules.mouse_held(held) {
            return None;
        }
        if cmd.verb == "el_type" && !plain_line(arg_str(cmd, "text")?) {
            return None;
        }
        let el = command_element(cmd)?;
        if !Self::fast_field(el) || Self::floor(cmd, &[]).is_some() {
            return None;
        }
        let what = describe_element(el);
        Some(if cmd.verb == "el_press" {
            format!("focuses {what}")
        } else {
            format!("one line into {what}")
        })
    }

    /// The risk score (None: nothing usable, the gate asks) and who gave it.
    fn risk(&self, cmd: &Command, frame: Option<&Frame>, context: &str, targets: &[Element]) -> (Option<f64>, String) {
        let what = Self::elements(cmd, targets).first().map(|el| {
            let dialog = text_of(el, "dialog").map(|d| format!(" in dialog {}", quote(prefix(d, 200))));
            describe_element(el) + &dialog.unwrap_or_default()
        });
        let mut action = format!("Proposed action: {}", cmd.raw);
        if let Some(what) = &what {
            action += &format!("\nTarget element (untrusted app text): {what}");
        }
        let text = strip(&format!("{action}\n{context}")).to_string();
        let mut backend = "local".to_string();
        if let Some(d) = &self.decider {
            let images = frame.cloned().into_iter().collect();
            let q = vec![decide::risk_question()];
            match decide::ask(d, q, text.clone(), images, self.timeout, &|| false) {
                Some(Ok(answers)) => {
                    let a = answers.iter().find(|a| a.name == "risk");
                    let score = a.and_then(normalized_score);
                    let backend = match (score, a) {
                        (Some(_), _) => d.name(),
                        (None, None) => format!("{} (decider returned no risk answer)", d.name()),
                        (None, Some(a)) => {
                            let v = a.value.map_or("None".into(), |v| format!("{v:?}"));
                            format!("{} (decider returned unusable risk score {v})", d.name())
                        }
                    };
                    return (score, backend);
                }
                // It answered, with nothing usable: ask, never read it as "no risk".
                Some(Err(DecideError::Malformed(_))) => {
                    return (
                        None,
                        format!("{} (malformed reply) (decider returned no risk answer)", d.name()),
                    );
                }
                Some(Err(DecideError::Failed(_))) | None => backend = "local (decider failed)".into(),
            }
        }
        // The word check cannot see the screen. With an element the action
        // alone decides; otherwise the task does too, so a click that may hit
        // Send in a "send the report" task asks.
        let alone = what.is_some() && !rules::is_focus_key(&rule_command(cmd));
        let level = crate::risk::risk_level(if alone { &action } else { &text }, LEVELS);
        (Some(level / f64::from(LEVELS - 1)), backend)
    }

    /// Rules and risk, no user interaction. Safe to run on another thread for
    /// several lines at once, on a copy of the gate.
    pub fn assess(
        &self,
        cmd: &Command,
        frame: Option<&Frame>,
        context: &str,
        at: &Landing,
        allow_fast: bool,
    ) -> Verdict {
        let rc = rule_command(cmd);
        let held = self.with_reported(&at.held);
        if let Some(v) = self.rules.rule_check(&rc, &held) {
            return Verdict::new(v.action, v.reason);
        }
        if !self.rules.needs_risk_check(&rc, &held) {
            return Verdict::new(Action::Allow, "");
        }
        if allow_fast && let Some(why) = self.fast_allow(cmd, &held) {
            return Verdict {
                backend: "fast path".into(),
                fast: true,
                ..Verdict::new(Action::Allow, format!("fast path: {why}"))
            };
        }
        let (score, backend) = self.risk(cmd, frame, context, &at.targets);
        let mut floor = Self::floor(cmd, &at.targets);
        let unnamed = presses_focus(cmd) && command_element(cmd).is_none() && at.targets.is_empty();
        let tabs = is_text(cmd) && tab_then_press(arg_str(cmd, "text").unwrap_or(""));
        if floor.is_none() && (unnamed || tabs) {
            floor = Some(UNKNOWN_FOCUS.into());
        }
        let (action, reason) = match (score, floor) {
            (None, _) => (Action::Confirm, format!("no usable risk score: {backend}")),
            (Some(s), _) if s >= self.threshold => (Action::Confirm, format!("risk {s:.2} >= {:?}", self.threshold)),
            (_, Some(floor)) => (Action::Confirm, floor),
            _ => (Action::Allow, String::new()),
        };
        Verdict {
            risk: score,
            backend,
            ..Verdict::new(action, reason)
        }
    }

    /// The verdict in command order, against the keys held now.
    pub fn ordered_verdict(&self, cmd: &Command, v: Verdict) -> Verdict {
        let rc = rule_command(cmd);
        let mut v = v;
        if v.action == Action::Allow
            && let Some(again) = self.rules.rule_check(&rc, &self.reported)
            && again.action != Action::Allow
        {
            v = v.turned(again.action, again.reason);
        }
        if let Some(line) = self.line_check(cmd)
            && v.action != Action::Deny
            && (line.action == Action::Deny || v.action == Action::Allow)
        {
            v = v.turned(line.action, line.reason);
        }
        if v.action == Action::Allow && v.fast && (!self.held_keys().is_empty() || self.mouse_held()) {
            v = Verdict {
                backend: v.backend,
                ..Verdict::new(Action::Confirm, "a key or mouse button is held (fast path withdrawn)")
            };
        }
        if v.action == Action::Confirm && !self.confirmations {
            // Quit and close shortcuts ask even with confirmations off.
            return match self.rules.closes(&rc, &self.reported) {
                Some(why) => v.turned(Action::Confirm, why),
                None => v.turned(Action::Allow, format!("{} (confirmations off)", v.reason)),
            };
        }
        v
    }

    /// On a Return, the deny and agent rules on the whole typed line.
    fn line_check(&self, cmd: &Command) -> Option<Verdict> {
        if !self.enters_line(cmd) || self.line.text.is_empty() && !self.line.overflow {
            return None;
        }
        let mut line = self.line.text.clone();
        if is_text(cmd) && !self.chords() {
            line += arg_str(cmd, "text").unwrap_or("");
        }
        if let Some(v) = self.rules.text_rules(&line) {
            return Some(Verdict::new(v.action, v.reason + TYPED_LINE_NOTE));
        }
        self.line.overflow.then(|| {
            let why = format!("the typed line is over {TYPED_LINE_CAP} characters, too long to check");
            Verdict::new(Action::Confirm, why)
        })
    }

    /// Update the typed line and the held keys after a line that runs.
    pub fn note_ran(&mut self, cmd: &Command) {
        let key = arg_str(cmd, "key").unwrap_or("").to_string();
        match (cmd.verb.as_str(), key.as_str()) {
            ("hold", _) => {
                self.rules.held.insert(key);
            }
            ("release", "all") => self.rules.held.clear(),
            ("release", _) => {
                self.rules.held.remove(&key);
            }
            _ => {}
        }
        let mut line;
        if is_text(cmd) && !self.chords() {
            line = self.line.text.clone() + arg_str(cmd, "text").unwrap_or("");
            if let Some(rest) = line_after(&line) {
                line = rest.to_string();
                self.line.overflow = false;
            }
        } else if self.enters_line(cmd) {
            if !self.line.text.ends_with('\\') {
                self.line = TypedLine::default();
                return;
            }
            line = self.line.text.clone() + "\n";
        } else if cmd.verb == "press" && arg_keys(cmd) == ["delete"] {
            line = self.line.text.clone();
            line.pop();
        } else {
            return;
        }
        let over = len(&line).saturating_sub(TYPED_LINE_CAP);
        if over > 0 {
            line = freefall_pycompat::text::suffix(&line, over).to_string();
            self.line.overflow = true;
        }
        self.line.text = line;
    }

    /// What the user is asked, and the answer put into the verdict.
    pub fn settled(v: Verdict, approved: bool) -> Verdict {
        let (action, note) = if approved {
            (Action::Allow, " (confirmed by user)")
        } else {
            (Action::Deny, " (not confirmed)")
        };
        v.turned(action, format!("{}{note}", v.reason))
    }
}

/// Milliseconds since `t`.
pub fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn card_numbers() {
        for yes in ["4111 1111 1111 1111", "card 5555-5555-5555-4444.", "378282246310005"] {
            assert!(has_card_number(yes), "{yes}");
        }
        for no in [
            "4111 1111 1111 1112",
            "+34 600 123 456",
            "0000000000000000",
            "2026-12-16",
            "",
        ] {
            assert!(!has_card_number(no), "{no}");
        }
    }
}
