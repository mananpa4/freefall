//! The planner loop: take the newest frame, stream the model, check each
//! complete line and send it to the client while the model keeps writing.
//! Port of `freefall/brain/loop.py` with `SessionBrain` and `WireSink` from
//! `freefall/server/dispatch.py`.
//!
//! One thread per task owns all of this. Model calls and risk decisions run on
//! their own threads and leave their answer in a `Slot`; every wait here also
//! reads the model's stream, so a line is checked while the one before it runs.

use std::collections::{BTreeSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use data_encoding::BASE64;
use freefall_gate::rules::{self, is_focus_key};
use freefall_gate::{Action, Platform};
use freefall_lines::commands::{
    Command, Elements, LineParser, MAX_LABEL_CHARS, Parsed, element_name, is_coord_verb, parse_line, quote,
};
use freefall_lines::draw::{DrawBudget, is_any_draw_verb};
use freefall_lines::elements::{ElementTable, clean_text};
use freefall_protocol::{Mode, ev};
use freefall_pycompat::text::{is_printable, len, lower, prefix, repr, strip};
use serde_json::{Map, Value, json};

use crate::config::Config;
use crate::decide::{self, Decider, Question};
use crate::frame::Frame;
use crate::gate::{
    AX_FOCUS_FAILED, Element, Gate, Landing, Verdict, arg_keys, arg_str, describe_command, is_element_ref,
    leaves_field_at, rule_command,
};
use crate::prompt::{Context, NORM1000, PIXELS, PromptOptions, build_context, system_prompt};
use crate::providers::{Message, Part, Provider, Usage};
use crate::redact::error_text;
use crate::session::{Reply, Session, State, random_hex};
use crate::stream_guard::StreamGuard;
use crate::timing::Timing;
use crate::{app_notes, image};

const MAX_STROKES_PER_TURN: u32 = 6;
const MAX_STROKE_POINTS: u32 = 40;
const LET_GO_S: f64 = 3.0;
const DONE_THRESHOLD: f64 = 0.5;
const EARLY_DONE_THRESHOLD: f64 = 0.8;
const REPLAN_THRESHOLD: f64 = 0.6;
const REPLAN_MIN_AREA: f64 = 0.02;
const MAX_RECOVERIES: u32 = 2;
/// A client.state this long after a focus move reflects it.
const FOCUS_REPORT_LAG_S: f64 = 1.2;
const DECIDE_TIMEOUT: Duration = Duration::from_secs(8);
const STOPPED_BEFORE_SEND: &str = "stopped_before_send";
const CLIPBOARD_NOTICE: &str = "I copied a picture to your clipboard. It replaced what you had copied before.";
const TEXT_ROLES: &[&str] = &[
    "AXTextField",
    "AXTextArea",
    "AXSearchField",
    "AXComboBox",
    "field",
    "combobox",
];
const MODIFIER_KEYS: &[&str] = &[
    "cmd",
    "shift",
    "option",
    "control",
    "fn",
    "rightcmd",
    "rightshift",
    "rightoption",
    "rightcontrol",
];

/// Shortcuts the system handles, not the app in front.
fn global_combos(platform: Platform) -> &'static [&'static [&'static str]] {
    match platform {
        Platform::Macos => &[
            &["cmd", "space"],
            &["cmd", "option", "space"],
            &["cmd", "tab"],
            &["cmd", "shift", "tab"],
        ],
        Platform::Windows => &[
            &["cmd"],
            &["cmd", "s"],
            &["cmd", "r"],
            &["cmd", "tab"],
            &["control", "escape"],
            &["option", "tab"],
            &["option", "shift", "tab"],
        ],
        Platform::Linux => &[
            &["cmd"],
            &["cmd", "space"],
            &["cmd", "tab"],
            &["option", "tab"],
            &["option", "shift", "tab"],
            &["option", "f2"],
        ],
    }
}

pub fn global_shortcut(cmd: &Command, platform: Platform) -> bool {
    if cmd.verb != "press" {
        return false;
    }
    let keys: BTreeSet<String> = arg_keys(cmd).iter().map(|k| rules::unside(k)).collect();
    global_combos(platform)
        .iter()
        .any(|c| c.len() == keys.len() && c.iter().all(|k| keys.contains(*k)))
}

/// `front` is what `open "opened"` asked for: "Chrome" is "Google Chrome".
fn same_app(opened: &str, front: &str) -> bool {
    let key = |s: &str| {
        let s = lower(strip(s));
        strip(s.strip_suffix(".app").unwrap_or(&s)).to_string()
    };
    let (a, b) = (key(opened), key(front));
    !a.is_empty() && !b.is_empty() && (b.contains(&a) || a.contains(&b) || b == "finder")
}

pub fn is_mutating(verb: &str) -> bool {
    matches!(
        verb,
        "click"
            | "double"
            | "drag"
            | "type"
            | "press"
            | "hold"
            | "scroll"
            | "open"
            | "copy"
            | "el_press"
            | "el_type"
            | "el_focus"
    )
}

/// What Guide mode lets through. A verb added later is refused until it is
/// listed here.
pub fn guide_allows(verb: &str) -> bool {
    matches!(
        verb,
        "say" | "done" | "note" | "task" | "wait" | "inspect" | "point_at" | "el_point"
    ) || is_any_draw_verb(verb)
}

/// After it, keyboard focus may be somewhere else.
fn moves_focus(cmd: &Command) -> bool {
    let modifier = |k: &str| MODIFIER_KEYS.contains(&k);
    match cmd.verb.as_str() {
        "el_focus" | "el_type" | "el_press" | "click" | "double" | "drag" | "open" | "type" => true,
        "hold" | "release" => !modifier(arg_str(cmd, "key").unwrap_or("")),
        "press" => !arg_keys(cmd).iter().all(|k| modifier(k)),
        _ => false,
    }
}

/// The four v1 ink lines with nothing new on them: every client draws these.
fn is_legacy_draw(cmd: &Command) -> bool {
    let keys: &[&str] = match cmd.verb.as_str() {
        "circle" => &["x", "y", "r"],
        "arrow" => &["x1", "y1", "x2", "y2"],
        "highlight" => &["x", "y", "w", "h"],
        "clear" => &[],
        _ => return false,
    };
    cmd.args.keys().all(|k| keys.contains(&k.as_str()))
}

/// The planner's hint for a client refusal that posted nothing.
fn recovery_hint(error: &str) -> Option<&'static str> {
    Some(match strip(error.split(':').next()?) {
        "no_target_app" => {
            "no app is receiving input yet. Write open \"App name\" for the app you need, or click inside one of its \
             windows first; system-wide shortcuts such as Spotlight do not work here."
        }
        "open_not_found" => {
            "no app or folder has that name on this computer. Use the exact app name, or do the job in an app that \
             is already open."
        }
        "off_target_app" => {
            "this session is limited to one app, so another app or a folder cannot be opened. Do the task inside the \
             shared app, or tell the user with say what you need them to share."
        }
        "element_disabled" => "that element is disabled right now. Look at the screenshot for what must happen first.",
        "off_target_element" => "that element is not in the app you are working in. Use the elements listed this turn.",
        "background_focus" => {
            "focusing that element would bring its app to the front, which Background mode never does. Click it by \
             its position, or type into it with type #N; if it really needs focus, say so with say and ask the user \
             to switch to Drive mode."
        }
        _ => return None,
    })
}

/// An answer from another thread.
pub struct Slot<T>(Arc<Mutex<Option<T>>>);

impl<T> Clone for Slot<T> {
    fn clone(&self) -> Slot<T> {
        Slot(self.0.clone())
    }
}

impl<T> Slot<T> {
    fn new(v: Option<T>) -> Slot<T> {
        Slot(Arc::new(Mutex::new(v)))
    }
    fn take(&self) -> Option<T> {
        self.0.lock().unwrap().take()
    }
}

/// A task's thread: how others end it.
pub struct Job {
    pub cancel: AtomicBool,
    /// Session time it must end by.
    pub deadline: f64,
}

/// Why a run ended from outside.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Halt {
    Cancelled,
    Timeout,
}

pub type Run<T> = Result<T, Halt>;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunResult {
    /// done, asked, unverified, max_turns, timeout, stopped, stuck or error.
    pub status: &'static str,
    pub summary: String,
    pub turns: u32,
    pub error: Option<String>,
    /// The provider's name when the model call itself failed.
    pub failed_model: String,
}

/// One line on its way to the client.
struct Item {
    cmd: Command,
    timing: Timing,
    check: Option<Slot<Verdict>>,
    landing: Landing,
    /// For `hold mouse`: where the button goes down.
    hold_at: Option<(i64, i64)>,
}

enum Event {
    Part(Part),
    End(Result<Usage, String>),
}

/// The model's reply as it arrives.
struct Turn {
    n: u32,
    frame: Frame,
    obs_t: f64,
    request_t: f64,
    headers_t: Option<f64>,
    rx: Receiver<(f64, Event)>,
    abort: Arc<AtomicBool>,
    guard: StreamGuard,
    parser: LineParser,
    line_start: Option<f64>,
    queue: VecDeque<Item>,
    commands: u32,
    done_seen: bool,
    /// No more text will be read.
    over: bool,
    failed: Option<String>,
}

impl Drop for Turn {
    fn drop(&mut self) {
        self.abort.store(true, Relaxed);
    }
}

/// Notices mid-turn that the screen changed under the plan.
struct Replan {
    request_t: f64,
    base: Option<Frame>,
    checked: u64,
    next_look: f64,
    asked: Option<Slot<Option<f64>>>,
    /// Waiting for the element table of this frame, until then.
    table_of: Option<(Frame, f64)>,
}

/// What running one line gave.
#[derive(Default)]
struct Sent {
    error: Option<String>,
    posted_t: Option<f64>,
    /// The client's own clock.
    client_t: Option<f64>,
    opened_app: Option<String>,
}

impl Sent {
    fn failed(why: impl Into<String>) -> Sent {
        Sent {
            error: Some(why.into()),
            ..Sent::default()
        }
    }
}

/// How a turn of the model ended.
enum Ended {
    Turn,
    Failed(String),
    /// `step_done` said the task was already complete.
    EarlyDone(f64),
}

pub struct Planner {
    s: Arc<Session>,
    job: Arc<Job>,
    provider: Option<Arc<dyn Provider>>,
    decider: Option<Arc<dyn Decider>>,
    cfg: Config,
    mode: Mode,
    platform: Platform,
    draws: bool,
    draw_visible: bool,
    target_app: Option<String>,
    /// A scripted planner: its lines never leave dry-run.
    scripted: bool,
    norm1000: bool,
    max_turns: u32,
    pub hints: Vec<String>,

    task: String,
    table: Option<ElementTable>,
    pub confirmed: Vec<String>,
    feedback: Vec<String>,
    pub said: Vec<String>,
    crops: Vec<Frame>,
    pub timings: Vec<Timing>,
    turn: Option<Turn>,
    replan: Option<Replan>,
    /// Timings waiting for the screen to react, and until when.
    watching: Vec<(usize, f64)>,

    interrupted: bool,
    stopped: Option<String>,
    releasing: bool,
    let_go_until: Option<f64>,
    moving_back: bool,

    pointer_at: Option<(i64, i64)>,
    focus: Option<Element>,
    client_stale: bool,
    planned_held: BTreeSet<String>,
    held_at: Option<(i64, i64)>,

    done_summary: Option<String>,
    last_dispatch: Option<(f64, Option<f64>)>,
    last_mutating: Option<Command>,
    /// Changed frames and the newest seq before that command, and its post
    /// time on the client's clock.
    at_mutation: Option<(u64, u64, Option<f64>)>,
    opened: Option<String>,
    clipboard_said: bool,
    recoveries: u32,

    turn_mutated: bool,
    inspected: bool,
    showed: bool,
    refused_turn: bool,
    strokes: u32,
    stroke_points: u32,
    stroke_capped: bool,
    verbs: BTreeSet<String>,
    budget: DrawBudget,
    actions: Vec<String>,
    prev_actions: Vec<String>,
    repeat_streak: u32,
    repeat_blocked: Vec<String>,
    changing: Vec<[i64; 4]>,
}

/// What a planner needs besides the session.
pub struct Setup {
    pub provider: Option<Arc<dyn Provider>>,
    pub decider: Option<Arc<dyn Decider>>,
    pub scripted: bool,
    pub hints: Vec<String>,
}

impl Planner {
    pub fn new(s: Arc<Session>, job: Arc<Job>, setup: Setup) -> Planner {
        let cfg = s.cfg.clone();
        let (mode, platform, target_app, draws, draw_visible) = {
            let st = s.lock();
            let has = |c: &str| st.capabilities.contains(c);
            (
                st.mode,
                st.platform,
                st.target_app.clone(),
                has("draw"),
                has("draw.visible"),
            )
        };
        let space = match cfg.coordinate_space.as_str() {
            "auto" => setup.provider.as_ref().map_or(PIXELS, |p| p.space()),
            other => other,
        };
        Planner {
            norm1000: space == NORM1000,
            max_turns: cfg.turns_for(mode.as_str()),
            s,
            job,
            provider: setup.provider,
            decider: setup.decider,
            cfg,
            mode,
            platform,
            draws,
            draw_visible,
            target_app,
            scripted: setup.scripted,
            hints: setup.hints,
            task: String::new(),
            table: None,
            confirmed: vec![],
            feedback: vec![],
            said: vec![],
            crops: vec![],
            timings: vec![],
            turn: None,
            replan: None,
            watching: vec![],
            interrupted: false,
            stopped: None,
            releasing: false,
            let_go_until: None,
            moving_back: false,
            pointer_at: None,
            focus: None,
            client_stale: false,
            planned_held: BTreeSet::new(),
            held_at: None,
            done_summary: None,
            last_dispatch: None,
            last_mutating: None,
            at_mutation: None,
            opened: None,
            clipboard_said: false,
            recoveries: 0,
            turn_mutated: false,
            inspected: false,
            showed: false,
            refused_turn: false,
            strokes: 0,
            stroke_points: 0,
            stroke_capped: false,
            verbs: BTreeSet::new(),
            budget: DrawBudget::default(),
            actions: vec![],
            prev_actions: vec![],
            repeat_streak: 0,
            repeat_blocked: vec![],
            changing: vec![],
        }
    }

    pub fn guide(&self) -> bool {
        self.mode == Mode::Guide
    }

    fn dry_run(&self) -> bool {
        self.mode == Mode::DryRun
    }

    fn now(&self) -> f64 {
        self.s.now()
    }

    /// The same task with other models.
    pub fn again(&self, setup: Setup) -> Planner {
        Planner::new(self.s.clone(), self.job.clone(), setup)
    }

    /// Do `f` unless the task was stopped, with the session locked: nothing of
    /// a stopped task goes out after the stop.
    fn live(&self, f: impl FnOnce(&Session, &mut State)) {
        let mut st = self.s.lock();
        if !self.job.cancel.load(Relaxed) {
            f(&self.s, &mut st);
        }
    }

    fn emit(&self, kind: &str, data: Value) {
        self.live(|s, _| s.emit(kind, data));
    }

    pub fn label(&self, v: &str) {
        self.live(|s, st| s.label(st, v));
    }

    pub fn publish(&self) {
        self.live(Session::publish);
    }

    fn windows_keys(&self) -> bool {
        self.platform == Platform::Windows
    }

    // ------------------------------------------------------------ waiting

    /// Wait for `f`, reading the model's stream meanwhile. `Ok(None)`: it did
    /// not happen in time.
    fn wait<T>(&mut self, timeout: f64, mut f: impl FnMut(&mut State) -> Option<T>) -> Run<Option<T>> {
        let end = self.now() + timeout;
        loop {
            let seen = self.s.lock().wake;
            self.pump();
            let s = self.s.clone();
            let mut st = s.lock();
            if let Some(v) = f(&mut st) {
                return Ok(Some(v));
            }
            drop(st);
            let left = end - self.now();
            if left <= 0.0 {
                return Ok(None);
            }
            self.rest(seen, left)?;
        }
    }

    /// Sleep until something changes since `seen`, at most 50 ms.
    fn rest(&self, seen: u64, left: f64) -> Run<()> {
        if self.s.gone() {
            return Err(Halt::Cancelled);
        }
        let now = self.now();
        match self.let_go_until {
            Some(t) if now >= t => return Err(Halt::Timeout),
            Some(_) => {}
            None if self.job.cancel.load(Relaxed) => return Err(Halt::Cancelled),
            None if now >= self.job.deadline => return Err(Halt::Timeout),
            None => {}
        }
        let st = self.s.lock();
        if st.wake == seen {
            let d = Duration::from_secs_f64(left.clamp(0.0, 0.05));
            drop(self.s.cv.wait_timeout(st, d));
        }
        Ok(())
    }

    fn background<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Slot<T> {
        let slot = Slot::new(None);
        let (out, s) = (slot.clone(), self.s.clone());
        std::thread::spawn(move || {
            let v = f();
            *out.0.lock().unwrap() = Some(v);
            s.bump();
        });
        slot
    }

    /// The probability a yes/no question gets, on another thread.
    fn decide(&self, q: Question, text: String, frame: &Frame) -> Slot<Option<f64>> {
        let Some(d) = self.decider.clone() else {
            return Slot::new(Some(None));
        };
        let images = vec![frame.clone()];
        self.background(move || {
            let name = q.name;
            let r = decide::ask(&d, vec![q], text, images, DECIDE_TIMEOUT, &|| false)?.ok()?;
            r.iter().find(|a| a.name == name)?.value
        })
    }

    /// Take in whatever arrived: the model's text, drawings' news, frames.
    fn pump(&mut self) {
        let news = std::mem::take(&mut self.s.lock().draw_feed);
        for (kind, ids, by) in news {
            match kind {
                "cleared" => self.budget.cleared(),
                "dismissed" => self.budget.dismissed(&ids),
                _ => {}
            }
            let line = crate::session::draw_feedback(kind, &ids, by);
            if !self.feedback.contains(&line) {
                self.feedback.push(line);
            }
        }
        self.read_stream();
        self.watch_screen();
        self.watch_plan();
    }

    /// The first changed frame after each posted line: the screen reacted.
    fn watch_screen(&mut self) {
        if self.watching.is_empty() {
            return;
        }
        let now = self.now();
        let s = self.s.clone();
        let st = s.lock();
        let timings = &mut self.timings;
        self.watching.retain(|&(i, until)| {
            let t = &mut timings[i];
            let at = t.dispatched_t.unwrap_or(f64::MAX);
            if let Some(f) = st.ring.frames.iter().find(|f| f.changed && f.t > at) {
                t.app_response_t = Some(f.t);
                t.app_frame_seq = Some(f.seq);
                return false;
            }
            now < until
        });
    }

    // ------------------------------------------------------------ stream

    fn halted(&self) -> bool {
        self.stopped.is_some() || self.interrupted
    }

    fn stopping(&self) -> bool {
        self.halted() && !self.releasing
    }

    fn read_stream(&mut self) {
        let Some(mut t) = self.turn.take() else { return };
        while !t.over {
            if self.halted() {
                t.over = true;
                break;
            }
            let (now, event) = match t.rx.try_recv() {
                Ok(e) => e,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => (self.now(), Event::End(Err("the model call crashed".into()))),
            };
            match event {
                Event::Part(Part::Headers) => t.headers_t = Some(now),
                Event::Part(Part::Text(d)) => {
                    // Each part of the reply once, in order: a repeated or
                    // reordered chunk never runs a line twice.
                    let chunk = t.guard.feed(&d);
                    if t.guard.diverged.is_some() {
                        self.feedback.push(
                            "Your reply started over with different lines after some had already run. Look at the new \
                             screenshot and plan from there."
                                .into(),
                        );
                        t.over = true;
                        break;
                    }
                    if t.line_start.is_none() && !strip(&chunk).is_empty() {
                        t.line_start = Some(now);
                    }
                    let parsed = t.parser.feed(&chunk);
                    if chunk.contains('\n') {
                        let started = t.line_start;
                        self.take_lines(&mut t, parsed, now, started);
                        t.line_start = (!strip(&t.parser.buffer).is_empty()).then_some(now);
                    }
                }
                Event::End(Ok(_)) => {
                    t.over = true;
                    if t.guard.missing() > 0 {
                        // A gap that was never filled: the lines after it never run.
                        self.feedback
                            .push("Part of your reply was lost in transit; the lines after it did not run.".into());
                    } else {
                        let parsed = t.parser.flush();
                        let started = t.line_start;
                        self.take_lines(&mut t, parsed, now, started);
                    }
                }
                Event::End(Err(e)) => {
                    t.over = true;
                    t.queue.clear();
                    t.failed = Some(error_text(&e));
                }
            }
        }
        if t.over {
            t.abort.store(true, Relaxed);
        }
        self.turn = Some(t);
    }

    fn take_lines(&mut self, t: &mut Turn, parsed: Vec<Parsed>, now: f64, started: Option<f64>) {
        for p in parsed {
            if t.done_seen {
                return; // `done` ends the turn: lines after it never run
            }
            let cmd = match p {
                Parsed::Rejected(r) => {
                    self.feedback.push(format!("rejected {}: {}", repr(&r.raw), r.reason));
                    continue;
                }
                Parsed::Command(c) => c,
            };
            t.commands += 1;
            t.done_seen = cmd.verb == "done";
            let timing = Timing {
                turn: t.n,
                index: t.commands,
                command: cmd.raw.clone(),
                frame_t: t.obs_t,
                request_t: t.request_t,
                headers_t: t.headers_t,
                line_start_t: started.unwrap_or(now),
                line_done_t: now,
                ..Timing::default()
            };
            let item = self.item(cmd, timing, &t.frame);
            t.queue.push_back(item);
        }
    }

    /// Plan where a line lands and start checking it. Call in line order.
    fn item(&mut self, cmd: Command, timing: Timing, frame: &Frame) -> Item {
        let (landing, hold_at) = self.plan(&cmd);
        let check = self.assess(&cmd, frame, &landing, true);
        Item {
            cmd,
            timing,
            check: Some(check),
            landing,
            hold_at,
        }
    }

    fn assess(&self, cmd: &Command, frame: &Frame, landing: &Landing, fast: bool) -> Slot<Verdict> {
        let recent = &self.confirmed[self.confirmed.len().saturating_sub(4)..];
        let context = format!("Task: {}\nRecent: {}", self.task, recent.join("; "));
        let gate = self.gate();
        let (cmd, frame, landing) = (cmd.clone(), frame.clone(), landing.clone());
        self.background(move || gate.assess(&cmd, Some(&frame), &context, &landing, fast))
    }

    // ------------------------------------------------------------ the gate

    fn gate(&self) -> Gate {
        let st = self.s.lock();
        let mut g = Gate::new(self.platform, self.decider.clone());
        if self.dry_run() {
            // Off counts in dry runs only.
            g.rules.mode = self.cfg.risk_check.clone();
        }
        g.rules.held = st.held.clone();
        g.threshold = self.cfg.risk_threshold;
        g.timeout = Duration::from_secs_f64(self.cfg.risk_timeout_s.clamp(0.0, 60.0));
        g.confirmations = st.confirmations;
        g.fast_path = self.cfg.risk_fast_path;
        g.line = st.line.clone();
        // No report yet: the client holds nothing.
        let reported = st.client.as_ref().map_or(&[][..], |c| &c.held);
        g.reported = rules::reported_held(Some(reported), self.windows_keys())
            .into_iter()
            .collect();
        g
    }

    /// The smallest element of this turn's table under a point.
    fn hit(&self, x: i64, y: i64) -> Option<&(i64, Element)> {
        let n = |el: &Element, k: &str| el.get(k).and_then(Value::as_i64).unwrap_or(0);
        let over = |el: &Element| {
            let (ex, ey) = (n(el, "x"), n(el, "y"));
            (ex..ex + n(el, "w")).contains(&x) && (ey..ey + n(el, "h")).contains(&y)
        };
        let table = self.table.as_ref()?;
        let hits = table.elements.iter().filter(|(_, el)| over(el));
        hits.min_by_key(|(id, el)| (n(el, "w") * n(el, "h"), *id))
    }

    fn under(&self, at: Option<(i64, i64)>) -> Vec<Element> {
        at.and_then(|(x, y)| self.hit(x, y))
            .map(|(_, el)| el.clone())
            .into_iter()
            .collect()
    }

    /// The focused element as the client last reported it, unless a line that
    /// moves focus has run since.
    fn client_focus(&self) -> Option<Element> {
        let st = self.s.lock();
        if st.state_t < st.focus_moved_t + FOCUS_REPORT_LAG_S && st.focus_moved_t > 0.0 {
            return None;
        }
        let f = st.client.as_ref()?.ax_focus.as_ref()?;
        let after = f
            .after_cmd
            .as_deref()
            .and_then(|c| c.strip_prefix("c_"))
            .filter(|n| n.len() <= 22 && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<i64>().ok())
            .unwrap_or(0);
        if after < st.focus_moved_serial || after > st.serial {
            return None;
        }
        let clean = |v: &str| clean_text(Some(&json!(v)));
        let mut el = Map::new();
        el.insert("role".into(), prefix(&clean(&f.role)?, 64).into());
        if let Some(t) = clean(&f.title) {
            el.insert("title".into(), t.into());
        }
        if let Some(c) = f.context.as_deref().and_then(clean) {
            el.insert("dialog".into(), c.into());
        }
        Some(el)
    }

    /// What Space or Return would press: the planned focus and the client's
    /// report. Both are checked.
    fn focused(&self) -> Vec<Element> {
        let report = if self.client_stale { None } else { self.client_focus() };
        self.focus.clone().into_iter().chain(report).collect()
    }

    /// Where a line lands; also moves the planned pointer, focus and held
    /// keys, which later lines are checked against before this one has run.
    fn plan(&mut self, cmd: &Command) -> (Landing, Option<(i64, i64)>) {
        let held: Vec<String> = self.planned_held.iter().cloned().collect();
        let v = cmd.verb.as_str();
        let key = arg_str(cmd, "key").unwrap_or("").to_string();
        let at = |x: &str, y: &str| cmd.args.contains_key(x).then(|| (cmd.int(x), cmd.int(y)));
        let focus_key = is_focus_key(&rule_command(cmd));
        let text = arg_str(cmd, "text").unwrap_or("");
        let lets_go = key == "mouse" || key == "all" && self.planned_held.contains("mouse");
        let targets = match v {
            "click" | "double" => self.under(at("x", "y")),
            "drag" => self.under(at("x2", "y2")),
            "hold" | "release" if lets_go && self.pointer_at.is_some() => self.under(self.pointer_at),
            _ if focus_key || v == "type" && text.contains([' ', '\n', '\r']) => self.focused(),
            _ => vec![],
        };
        match v {
            "move" | "click" | "double" | "scroll" => self.pointer_at = at("x", "y").or(self.pointer_at),
            "drag" => self.pointer_at = at("x2", "y2"),
            _ => {}
        }
        let mut hold_at = None;
        match v {
            "hold" => {
                if key == "mouse" {
                    hold_at = self.pointer_at;
                }
                self.planned_held.insert(key);
            }
            "release" if key == "all" => self.planned_held.clear(),
            "release" => {
                self.planned_held.remove(&key);
            }
            _ => {}
        }
        if moves_focus(cmd) {
            self.client_stale = true;
            let element = || cmd.args.get("element").and_then(Value::as_object).cloned();
            let field = |el: Option<Element>| {
                el.filter(|e| TEXT_ROLES.contains(&e.get("role").and_then(Value::as_str).unwrap_or("")))
            };
            self.focus = match v {
                // A typed Tab or Escape can reach a control nobody can name.
                "el_type" | "type" if leaves_field_at(text).is_some() => None,
                "el_focus" | "el_type" => element(),
                "type" => self.focus.take(),
                "el_press" => field(element()),
                // A text field keeps focus once clicked; a button may open a
                // dialog whose default button takes it.
                _ if focus_key || matches!(v, "click" | "double") => field(targets.first().cloned()),
                _ => None,
            };
        }
        (Landing { targets, held }, hold_at)
    }

    /// A line that did not run: drop the focus it planned.
    fn not_run(&mut self, cmd: &Command) {
        if moves_focus(cmd) {
            self.focus = None;
        }
    }

    /// The verdict in command order, with the user's answer when it asks.
    fn finalize(&mut self, cmd: &Command, v: Verdict) -> Run<Verdict> {
        let mut v = self.gate().ordered_verdict(cmd, v);
        let id = self.s.lock().cmd_id.clone();
        let outcome = match v.action {
            Action::Allow => "allow",
            Action::Confirm => "confirm",
            Action::Deny => "block",
        };
        let data = json!({"cmd_id": id, "outcome": outcome, "risk": v.risk, "reason": v.reason});
        self.emit(ev::SAFETY_FINISHED, data);
        if v.action == Action::Confirm && !self.dry_run() {
            let yes = self.ask(cmd, &v, &id)?;
            v = Gate::settled(v, yes);
        }
        if v.action != Action::Deny {
            let mut g = self.gate();
            g.note_ran(cmd);
            let mut st = self.s.lock();
            st.held = g.rules.held;
            st.line = g.line;
        }
        Ok(v)
    }

    fn ask(&mut self, cmd: &Command, v: &Verdict, id: &str) -> Run<bool> {
        self.label("Waiting for you");
        // A floor on the target names what the line lands on.
        let target = v.reason.strip_prefix("target is ");
        let target = target.or_else(|| v.reason.starts_with("the focused element").then_some(v.reason.as_str()));
        let mut what = match target {
            Some(t) => format!("{} ({t})", cmd.raw),
            None => describe_command(cmd),
        };
        let held: Vec<String> = self.s.lock().held.iter().cloned().collect();
        if !held.is_empty() {
            what += &format!(" (held: {})", held.join(", "));
        }
        let key = random_hex();
        let data = json!({"confirm_id": key, "cmd_id": id, "summary": what, "countdown_s": 60});
        let reply = self.request(&key, ev::CONFIRM_REQUEST, data, 60.0)?;
        self.label("Working");
        Ok(matches!(reply, Some(Reply::Confirm(true))))
    }

    /// Send an event and wait for its answer.
    fn request(&mut self, key: &str, kind: &str, data: Value, timeout: f64) -> Run<Option<Reply>> {
        self.s.lock().waiting.insert(key.into());
        self.emit(kind, data);
        let r = self.wait(timeout, |st| st.replies.remove(key));
        let mut st = self.s.lock();
        st.waiting.remove(key);
        st.replies.remove(key);
        r
    }

    // ------------------------------------------------------------ refusals

    /// Guide mode never acts. Background refuses system shortcuts and the rest
    /// of their turn, never the lines that let go of the mouse.
    fn refuses(&self, cmd: &Command) -> bool {
        let global = self.mode == Mode::Background && !self.releasing;
        global && (self.refused_turn || global_shortcut(cmd, self.platform)) || self.guide() && !guide_allows(&cmd.verb)
    }

    fn refuse(&mut self, cmd: &Command, t: &mut Timing) {
        self.not_run(cmd);
        t.dispatched_t = Some(self.now());
        t.verdict = "deny";
        let line = cmd.as_written();
        if self.guide() {
            self.confirmed.push(format!("{line} (refused: guide mode never acts)"));
            self.feedback.push(format!(
                "{line} refused: Guide mode never acts. Show it with point, circle or arrow and let the user do it."
            ));
        } else if self.refused_turn {
            self.confirmed
                .push(format!("{line} (skipped: an earlier line was refused)"));
        } else {
            self.refused_turn = true;
            self.confirmed.push(format!("{line} (refused: background mode)"));
            let how = if self.platform == Platform::Macos {
                "To launch or switch to an app write open \"App Name\"."
            } else {
                "Work inside the app you are given, or click inside one of its windows."
            };
            self.feedback.push(format!(
                "{line} refused: in Background mode keys reach only the app in front, so system shortcuts (app \
                 search, the app switcher) do nothing. {how} The rest of that turn was skipped."
            ));
        }
    }

    /// Why a drawing may not go out (capability, limits). The run goes on.
    fn draw_refusal(&mut self, cmd: &Command) -> Option<String> {
        if !is_any_draw_verb(&cmd.verb) {
            return None;
        }
        if !self.draws && !is_legacy_draw(cmd) {
            return Some(
                "this client cannot draw that; use say, point, or plain circle, arrow and highlight lines without \
                 labels, ids or options"
                    .into(),
            );
        }
        let now = self.now();
        self.budget.check(&cmd.verb, &cmd.args, now)
    }

    /// Why a line is past this turn's mouse drawing limits. Once one is, the
    /// rest of the turn is skipped, except letting go of what is held.
    fn stroke_limit(&mut self, cmd: &Command) -> Option<String> {
        let held = self.held_at.is_some() || self.gate().mouse_held();
        let key = arg_str(cmd, "key").unwrap_or("");
        if self.stroke_capped {
            let lets_go = cmd.verb == "release" && (key != "mouse" || held);
            return (!lets_go).then(|| "an earlier line went past the drawing limit".into());
        }
        if cmd.verb == "drag" || cmd.verb == "hold" && key == "mouse" {
            if self.strokes >= MAX_STROKES_PER_TURN {
                return Some(format!("more than {MAX_STROKES_PER_TURN} strokes in one turn"));
            }
            self.strokes += 1;
            if cmd.verb == "hold" {
                self.stroke_points = 0;
            }
        } else if cmd.verb == "move" && held {
            if self.stroke_points >= MAX_STROKE_POINTS {
                return Some(format!("more than {MAX_STROKE_POINTS} move points in one stroke"));
            }
            self.stroke_points += 1;
        }
        None
    }

    /// Record an action line; true when the last two turns ran these same
    /// actions and this turn is starting a third copy.
    fn repeats(&mut self, cmd: &Command) -> bool {
        self.actions.push(cmd.as_written().into());
        self.repeat_streak >= 1 && self.prev_actions.starts_with(&self.actions)
    }

    // ------------------------------------------------------------ dispatch

    /// Check one line, send it and take in what came of it.
    fn dispatch(&mut self, item: Item, frame: &Frame) -> Run<()> {
        let Item {
            cmd,
            mut timing,
            check,
            landing,
            hold_at,
        } = item;
        if self.stopping() {
            self.not_run(&cmd);
            return Ok(());
        }
        self.verbs.insert(cmd.verb.clone());
        if self.refuses(&cmd) {
            self.refuse(&cmd, &mut timing);
            self.timings.push(timing);
            return Ok(());
        }
        if cmd.verb == "point" {
            timing.verdict = "allow";
            timing.error = Some("no_pointer".into());
            timing.dispatched_t = Some(self.now());
            self.confirmed.push(format!("{} (error: no pointer lane)", cmd.raw));
            self.feedback
                .push("point is unavailable here. Use click/move/scroll lines instead.".into());
            self.timings.push(timing);
            return Ok(());
        }
        if let Some(why) = self.draw_refusal(&cmd) {
            let line = cmd.as_written();
            self.confirmed.push(format!("{line} (not drawn: {why})"));
            self.feedback.push(format!("{line} not drawn: {why}"));
            return self.soft_deny(timing);
        }
        if let Some(why) = self.stroke_limit(&cmd) {
            let line = cmd.as_written();
            self.confirmed.push(format!("{line} (skipped: {why})"));
            if !self.stroke_capped {
                self.feedback.push(format!(
                    "{line} and the rest of that turn were skipped: {why}. One turn draws at most \
                     {MAX_STROKES_PER_TURN} strokes and {MAX_STROKE_POINTS} move points in one stroke; look at the \
                     new screenshot and draw the rest now."
                ));
            }
            self.stroke_capped = true;
            self.not_run(&cmd);
            if cmd.verb == "hold" && arg_str(&cmd, "key") == Some("mouse") {
                self.planned_held.remove("mouse"); // the button never goes down
            }
            return self.soft_deny(timing);
        }
        let id = {
            let mut st = self.s.lock();
            st.serial += 1;
            st.cmd_id = format!("c_{:012}", st.serial);
            st.cmd_id.clone()
        };
        timing.cmd_id = id.clone();
        // Where the line will act, so the overlay can fly there while the gate
        // decides. Nothing is posted before it allows it.
        let acts = is_mutating(&cmd.verb) && cmd.verb != "copy" && !self.guide();
        let preview = acts.then(|| target(&cmd, frame)).flatten();
        let started = match &preview {
            Some(t) => json!({"cmd_id": id, "target": t, "frame_seq": frame.seq}),
            None => json!({"cmd_id": id}),
        };
        self.emit(ev::SAFETY_STARTED, started);
        let verb = cmd.verb.clone();
        let raw = cmd.raw.clone();
        let r = self.gated(cmd, &mut timing, check, landing, hold_at, frame);
        if preview.is_some() && self.s.lock().sent_cmd_id != id {
            // It showed where it would act but never went out.
            self.emit(ev::SAFETY_FINISHED, json!({"cmd_id": id, "withdrawn": true}));
        }
        r?;
        self.emit(ev::CLOCK_REPORT, timing.report());
        let (error, denied, skipped) = (timing.error.clone(), timing.verdict == "deny", timing.skipped);
        self.timings.push(timing);
        if skipped || error.is_some() && (is_any_draw_verb(&verb) || verb == "inspect") {
            return Ok(()); // nothing was acted on: the run goes on
        }
        if error.is_some() || denied {
            self.done_summary = None;
            // A click before it may have worked. Its screen cannot verify this step.
            self.refused_turn = true;
            self.interrupted = true;
            let hint = error.as_deref().and_then(recovery_hint);
            let may_recover = matches!(self.mode, Mode::Background | Mode::DryRun) && self.recoveries < MAX_RECOVERIES;
            if error.as_deref() == Some("stale_target") {
                let seq = frame.seq;
                let fresh = self.wait(5.0, |st| st.ring.newest().filter(|f| f.seq > seq).map(|_| ()))?;
                if fresh.is_none() {
                    self.kill("no fresh frame");
                }
            } else if let (Some(hint), true) = (hint, may_recover) {
                // Nothing was posted: the planner may try another way.
                self.recoveries += 1;
                let code = error.unwrap_or_default();
                let code = code.split(':').next().unwrap_or("").to_string();
                self.feedback.push(format!("{raw} did not run ({code}): {hint}"));
            } else {
                self.kill("command failed or denied");
            }
        } else if verb == "note" {
            self.publish();
        } else if is_mutating(&verb) {
            self.recoveries = 0;
            self.turn_mutated = true;
            if !self.dry_run() {
                let until = self.now() + self.cfg.app_response_timeout_s;
                self.watching.push((self.timings.len() - 1, until));
            }
        }
        Ok(())
    }

    fn soft_deny(&mut self, mut t: Timing) -> Run<()> {
        t.dispatched_t = Some(self.now());
        t.verdict = "deny";
        t.soft = true;
        self.timings.push(t);
        Ok(())
    }

    fn kill(&mut self, why: &str) {
        self.stopped.get_or_insert_with(|| why.into());
    }

    /// `point X Y` on an element becomes `point #N`: the client then uses the
    /// element's own place instead of the model's pixel guess.
    fn snap(&self, cmd: Command) -> Command {
        let hit = (cmd.verb == "point_at")
            .then(|| self.hit(cmd.int("x"), cmd.int("y")))
            .flatten();
        let Some((n, el)) = hit else { return cmd };
        let given = arg_str(&cmd, "label").filter(|l| !l.is_empty());
        let el_value = Value::Object(el.clone());
        let label = given.map_or_else(
            || prefix(&element_name(&el_value), MAX_LABEL_CHARS).to_string(),
            str::to_string,
        );
        let line = match given {
            Some(l) => format!("point #{n} {}", quote(l)),
            None => format!("point #{n}"),
        };
        let table = self.table.as_ref().map(|t| t.table.clone());
        let args = json!({"el": n, "element": el_value, "table": table, "label": label});
        let mut out = Command::new("el_point", args.as_object().unwrap().clone(), &line, cmd.index);
        out.source = Some(cmd.as_written().into());
        out
    }

    /// The gate, then the client.
    fn gated(
        &mut self,
        cmd: Command,
        t: &mut Timing,
        check: Option<Slot<Verdict>>,
        landing: Landing,
        hold_at: Option<(i64, i64)>,
        frame: &Frame,
    ) -> Run<()> {
        if is_mutating(&cmd.verb) && self.repeats(&cmd) {
            self.not_run(&cmd);
            self.finalize(&cmd, Verdict::new(Action::Deny, "repeated action"))?;
            t.dispatched_t = Some(self.now());
            t.verdict = "deny";
            t.skipped = true;
            let typed = matches!(cmd.verb.as_str(), "type" | "el_type");
            let line = cmd.as_written();
            self.repeat_blocked
                .push(if typed { "type [redacted]".into() } else { line.into() });
            self.confirmed.push(format!(
                "{line} (skipped: the same action already ran in the last two turns)"
            ));
            return Ok(());
        }
        self.showed = true;
        let cmd = self.snap(cmd);
        let text = arg_str(&cmd, "text").unwrap_or("").to_string();
        // A note belongs to the task that is active now.
        let note_task = self.s.lock().tasks.active().map(|t| t.id);
        match cmd.verb.as_str() {
            "task" => self.task_line(&cmd),
            "say" | "answer" | "el_answer" => self.said.push(text.clone()),
            "inspect" => {
                self.inspected = true;
                let (x, y) = (cmd.int("x"), cmd.int("y"));
                let b = [
                    x.max(0),
                    y.max(0),
                    (x + cmd.int("w")).min(frame.width),
                    (y + cmd.int("h")).min(frame.height),
                ];
                match image::zoom(frame, b) {
                    Ok(f) => self.crops.push(f),
                    Err(e) => self.feedback.push(format!("inspect failed: {e}")),
                }
            }
            "done" => self.done_summary = Some(if text.is_empty() { "done".into() } else { text.clone() }),
            _ => {}
        }
        let mouse = arg_str(&cmd, "key") == Some("mouse");
        let hold_mouse = mouse && cmd.verb == "hold";
        let held = self.s.lock().held.clone(); // restored if a stop skips this line
        let mut verdict = if hold_mouse && hold_at.is_none() {
            self.feedback.push(format!(
                "{} refused: move the pointer to the start point first (move X Y), then hold mouse.",
                cmd.as_written()
            ));
            let why = "hold mouse needs a move or click first, so a refused release can let go safely";
            Verdict::new(Action::Deny, why)
        } else {
            let check = check.unwrap_or_else(|| self.assess(&cmd, frame, &landing, true));
            let v = self.checked(&check)?;
            self.finalize(&cmd, v)?
        };
        t.verdict = verdict.action_name();
        if verdict.action == Action::Deny {
            self.budget.release(&cmd.verb, &cmd.args);
            t.dispatched_t = Some(self.now());
            self.confirmed
                .push(format!("{} (denied: {})", cmd.as_written(), verdict.reason));
            let all = arg_str(&cmd, "key") == Some("all") && self.held_at.is_some();
            if cmd.verb == "release" && (mouse || all) {
                self.release_where_pressed(frame)?;
            } else if hold_mouse {
                self.planned_held.remove("mouse");
            }
            self.not_run(&cmd);
            return Ok(());
        }
        if self.stopping() {
            self.skip_stopped(&cmd, t, held);
            return Ok(());
        }
        let (changes0, seq0) = {
            let st = self.s.lock();
            (st.ring.changes, st.ring.seq)
        };
        let mut sent = self.execute(&cmd, frame, verdict.fast)?;
        let failed_focus = sent.error.as_deref().is_some_and(|e| e.starts_with(AX_FOCUS_FAILED));
        if verdict.fast && failed_focus {
            // The field refused accessibility focus and nothing was posted.
            // Check the line the normal way, then send it without the flag.
            let check = self.assess(&cmd, frame, &landing, false);
            let v = self.checked(&check)?;
            verdict = self.finalize(&cmd, v)?;
            t.verdict = verdict.action_name();
            if verdict.action == Action::Deny {
                sent = Sent::failed(format!("denied: {}", verdict.reason));
            } else if self.stopping() {
                self.skip_stopped(&cmd, t, held);
                return Ok(());
            } else {
                sent = self.execute(&cmd, frame, false)?;
            }
        }
        if sent.error.as_deref() == Some(STOPPED_BEFORE_SEND) {
            self.skip_stopped(&cmd, t, held);
            return Ok(());
        }
        let posted = sent.posted_t.unwrap_or_else(|| self.now());
        t.dispatched_t = Some(posted);
        if moves_focus(&cmd) {
            let now = self.now();
            let mut st = self.s.lock();
            st.focus_moved_t = now;
            st.focus_moved_serial = st.serial;
        }
        let ok = sent.error.is_none();
        if ok && mouse {
            self.held_at = hold_at.filter(|_| cmd.verb == "hold");
        } else if ok && cmd.verb == "release" && arg_str(&cmd, "key") == Some("all") {
            self.held_at = None;
        }
        if is_mutating(&cmd.verb) {
            // The settle wait is for the last line sent; the no-change check
            // is for the last one that worked.
            self.last_dispatch = Some((posted, sent.client_t));
            if ok {
                self.last_mutating = Some(cmd.clone());
                self.at_mutation = Some((changes0, seq0, sent.client_t));
            }
        }
        let mut status = match &sent.error {
            None => "ok".to_string(),
            Some(e) => format!("error: {e}"),
        };
        if verdict.action == Action::Confirm && self.dry_run() {
            status += ", would ask user";
        }
        self.confirmed.push(format!("{} ({status})", cmd.as_written()));
        match sent.error {
            None if cmd.verb == "note" => self.s.lock().tasks.note(note_task, &text),
            None if cmd.verb == "open" => {
                // A URL names a page, not the app that handles it.
                let name = strip(&text);
                let url = name.split_once(':').is_some_and(|(s, _)| {
                    s.starts_with(|c: char| c.is_ascii_alphabetic())
                        && s.chars().all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c))
                });
                self.opened = (!url).then(|| sent.opened_app.unwrap_or(text));
            }
            None => {}
            Some(e) => {
                self.not_run(&cmd);
                self.budget.release(&cmd.verb, &cmd.args);
                self.feedback.push(format!("{} failed: {e}", cmd.as_written()));
                t.error = Some(e);
            }
        }
        Ok(())
    }

    fn checked(&mut self, check: &Slot<Verdict>) -> Run<Verdict> {
        let timeout = self.cfg.risk_timeout_s.clamp(0.0, 60.0) + 5.0;
        let v = self.wait(timeout, |_| check.take())?;
        Ok(v.unwrap_or_else(|| Verdict::new(Action::Confirm, "no usable risk score: the check did not finish")))
    }

    /// The run stopped while this line waited: it is not sent.
    fn skip_stopped(&mut self, cmd: &Command, t: &mut Timing, held: BTreeSet<String>) {
        t.dispatched_t = Some(self.now());
        t.skipped = true;
        self.s.lock().held = held; // a hold that never reached the computer
        if is_mutating(&cmd.verb) && self.actions.last().map(String::as_str) == Some(cmd.as_written()) {
            self.actions.pop();
        }
        self.budget.release(&cmd.verb, &cmd.args);
        if cmd.verb == "hold" && arg_str(cmd, "key") == Some("mouse") {
            self.planned_held.remove("mouse");
        }
        self.not_run(cmd);
        self.confirmed
            .push(format!("{} (skipped: interrupted)", cmd.as_written()));
    }

    fn task_line(&mut self, cmd: &Command) {
        let mut st = self.s.lock();
        let id = cmd.int("id");
        let line = match arg_str(cmd, "op").unwrap_or("") {
            "add" => {
                let (id, status) = st.tasks.add(arg_str(cmd, "text").unwrap_or(""), false);
                format!("task #{id} added ({status})")
            }
            "activate" if st.tasks.activate(id) => format!("task #{id} activated"),
            "done" if st.tasks.done(id) => format!("task #{id} done"),
            _ => format!("task #{id} not found"),
        };
        drop(st);
        self.feedback.push(line);
    }

    /// Send a checked line to the client and wait for its answer.
    fn execute(&mut self, cmd: &Command, frame: &Frame, fast: bool) -> Run<Sent> {
        let (mode_ok, newest, id) = {
            let st = self.s.lock();
            (st.mode_ok(self.mode), st.ring.newest().cloned(), st.cmd_id.clone())
        };
        if self.scripted && !self.s.lock().scripted_ok(self.mode) {
            return Ok(Sent::failed("dry_run_only"));
        }
        if self.guide() && !guide_allows(&cmd.verb) {
            return Ok(Sent::failed("guide_mode: Guide never acts"));
        }
        match cmd.verb.as_str() {
            "say" => self.emit(ev::SAY, json!({"text": arg_str(cmd, "text")})),
            "task" => self.publish(),
            _ => {}
        }
        if !mode_ok {
            return Ok(Sent::failed("mode_unavailable"));
        }
        if newest.is_some_and(|n| stale(cmd, frame, &n, self.now())) {
            return Ok(Sent::failed("stale_target"));
        }
        if cmd.verb == "inspect" {
            let data = json!({"shape": "rect", "params": cmd.args, "color": "#4285ff", "ttl_ms": 1200});
            self.emit(ev::INK_DRAW, data);
        }
        let mut item = json!({
            "cmd_id": id,
            "line": cmd.raw,
            "seq": frame.seq,
            "frame_seq": frame.seq,
            "mode": self.mode.as_str(),
        });
        if let Some(t) = target(cmd, frame) {
            item["target"] = t;
        }
        if cmd.verb == "copy" {
            // Cut from the frame the model looked at.
            let (x, y) = (cmd.int("x"), cmd.int("y"));
            let b = [x, y, x + cmd.int("w"), y + cmd.int("h")];
            let crop = image::decode(&frame.jpeg).ok().and_then(|i| i.crop(b));
            let Some(crop) = crop.filter(|c| c.w >= 2 && c.h >= 2) else {
                return Ok(Sent::failed("bad_command: nothing to copy in that region"));
            };
            item["image"] = json!({"png": BASE64.encode(&crop.png()), "width": crop.w, "height": crop.h});
        }
        if is_element_ref(&cmd.verb) {
            let Some(table) = cmd.args.get("table").and_then(Value::as_str) else {
                return Ok(Sent::failed("no element table"));
            };
            item["element"] = json!({"table": table, "n": cmd.int("el")});
            if fast {
                // No click or keys at its centre if accessibility focus fails.
                item["ax_only"] = json!(true);
            }
        }
        self.label("Working");
        if self.stopping() {
            return Ok(Sent::failed(STOPPED_BEFORE_SEND));
        }
        self.s.lock().sent_cmd_id = id.clone();
        let reply = self.request(&id, ev::COMMANDS, json!({"cmds": [item]}), 30.0)?;
        let Some(Reply::Ack(r)) = reply else {
            return Ok(Sent::failed("no acknowledgement"));
        };
        if !r.ok {
            let why = r.error.filter(|e| !e.is_empty());
            return Ok(Sent::failed(why.unwrap_or_else(|| "no acknowledgement".into())));
        }
        if cmd.verb == "copy" && !self.dry_run() && !self.clipboard_said {
            self.clipboard_said = true;
            self.emit(ev::SAY, json!({"text": CLIPBOARD_NOTICE}));
        }
        let now = self.now();
        if cmd.verb == "scroll" {
            self.s.lock().last_scroll = Some((now, cmd.int("dx"), cmd.int("dy")));
        }
        let opened = r.observed.as_ref().and_then(|o| o.get("opened_app")?.as_str());
        let opened =
            opened.filter(|n| cmd.verb == "open" && self.mode == Mode::Drive && is_printable(n) && len(n) <= 256);
        Ok(Sent {
            error: None,
            posted_t: Some(now),
            client_t: Some(r.at).filter(|t| t.is_finite()),
            opened_app: opened.map(str::to_string),
        })
    }

    // ------------------------------------------------------------ letting go

    /// Take a held button back to where it went down and let go there: a
    /// button fires where it is released. Both lines skip the gate, since they
    /// undo a press it allowed.
    fn release_where_pressed(&mut self, frame: &Frame) -> Run<()> {
        let Some((x, y)) = self.held_at.take() else {
            return Ok(());
        };
        self.pointer_at = Some((x, y));
        for (line, back) in [(format!("move {x} {y}"), true), ("release mouse".into(), false)] {
            let Some(Parsed::Command(cmd)) = parse_line(
                &line,
                Some(frame.width),
                Some(frame.height),
                0,
                None,
                self.windows_keys(),
            ) else {
                return Ok(());
            };
            let timing = Timing::now(0, 0, &line, frame.t, self.now());
            let why = "release where pressed (the release was refused)";
            self.moving_back = back; // stays set if the move stalls
            let n = self.timings.len();
            self.dispatch(
                Item {
                    cmd,
                    timing,
                    check: Some(Slot::new(Some(Verdict::new(Action::Allow, why)))),
                    landing: Landing::default(),
                    hold_at: None,
                },
                frame,
            )?;
            self.moving_back = false;
            let ran = self
                .timings
                .get(n)
                .is_some_and(|t| t.verdict == "allow" && t.error.is_none() && !t.skipped);
            if !ran {
                return Ok(()); // the client's own stop takes it back instead
            }
        }
        Ok(())
    }

    /// The run is ending, however it ends, with the button maybe still down.
    pub fn let_go(&mut self) {
        self.turn = None;
        self.replan = None;
        // After a stop the client lets go itself.
        if self.held_at.is_none() || self.job.cancel.load(Relaxed) {
            return;
        }
        let Some(frame) = self.s.lock().ring.newest().cloned() else {
            return;
        };
        self.releasing = true;
        self.let_go_until = Some(self.now() + LET_GO_S);
        let _ = self.release_where_pressed(&frame);
        if self.moving_back {
            // The move stalled. The client runs lines in order, so the button
            // still goes up after it, where it went down.
            self.moving_back = false;
            let id = {
                let mut st = self.s.lock();
                st.serial += 1;
                st.cmd_id = format!("c_{:012}", st.serial);
                st.cmd_id.clone()
            };
            let item = json!({
                "cmd_id": id, "line": "release mouse", "seq": frame.seq, "frame_seq": frame.seq,
                "mode": self.mode.as_str(),
            });
            self.emit(ev::COMMANDS, json!({"cmds": [item]}));
        }
        self.let_go_until = None;
        self.releasing = false;
    }

    /// Send the clocks that gained a screen reaction since.
    pub fn report_updates(&mut self) {
        let news = self.timings.iter_mut().filter(|t| t.has_news());
        let reports: Vec<Value> = news.map(Timing::report).collect();
        for r in reports {
            self.emit(ev::CLOCK_REPORT, r);
        }
    }

    // ------------------------------------------------------------ a turn

    fn run_turn(&mut self, n: u32, early: Option<Slot<Option<f64>>>) -> Run<Ended> {
        let (seq, w, h, frames) = {
            let st = self.s.lock();
            let keep = self.cfg.frames_per_turn.clamp(1, 16) as usize;
            let skip = st.ring.frames.len().saturating_sub(keep);
            let frames: Vec<Frame> = st.ring.frames.iter().skip(skip).cloned().collect();
            let f = frames.last().cloned().unwrap_or_default();
            (f.seq, f.width, f.height, frames)
        };
        let Some(frame) = frames.last().cloned() else {
            return Ok(Ended::Failed("no frames captured".into()));
        };
        self.budget.new_turn();
        self.table = None;
        if self.target_app.is_some() {
            // The client sends the table just after the frame.
            let ready = |st: &mut State| {
                let t = st.elements.latest.as_ref();
                (t.is_none() || t.is_some_and(|t| t.frame_seq >= seq as i64)).then_some(())
            };
            self.wait(0.3, ready)?;
            self.table = self.s.lock().elements.for_frame(w, h).cloned();
        }
        self.client_stale = false;
        self.planned_held = self.s.lock().held.clone();
        let request_t = self.now();
        for t in &mut self.timings {
            if t.app_response_t.is_some() && t.feedback_t.is_none() && t.app_frame_seq.is_some_and(|s| s <= seq) {
                t.feedback_t = Some(request_t);
            }
        }
        if !self.crops.is_empty() {
            let shown = |(i, c): (usize, &Frame)| format!("Image {} shows {}", frames.len() + 1 + i, c.label);
            let zooms: Vec<String> = self.crops.iter().enumerate().map(shown).collect();
            self.feedback.push(format!(
                "Use image {} for screen coordinates. Zooms from the previous turn use pixel bounds (left, top, \
                 right, bottom). {}.",
                frames.len(),
                zooms.join(". ")
            ));
        }
        let table = self.table.as_ref().filter(|t| !t.is_empty());
        let space = if self.norm1000 { NORM1000 } else { PIXELS };
        let context = {
            let st = self.s.lock();
            let notes = st.tasks.active().map(|t| st.tasks.notes(t.id).to_vec());
            let app = self.target_app.clone().or_else(|| st.frontmost_app());
            let notes_for_app = st
                .app_notes
                .then(|| app_notes::for_app(&self.cfg.data_dir, app.as_deref()))
                .flatten();
            let held = st.client.as_ref().map(|c| c.held.join(", ")).unwrap_or_default();
            build_context(
                &Context {
                    task: &self.task,
                    turn: n,
                    max_turns: self.max_turns,
                    held: if held.is_empty() { "none".into() } else { held },
                    confirmed: &self.confirmed,
                    feedback: &self.feedback,
                    tasks_summary: st.tasks.summary(),
                    notes: &notes.unwrap_or_default(),
                    hints: self.hints.clone(),
                    dry_run: self.dry_run(),
                    norm1000: self.norm1000,
                    elements: table.map(|t| t.lines(space, t.len())).unwrap_or_default(),
                    elements_truncated: table.is_some_and(|t| t.truncated),
                    guide: self.guide(),
                    app_notes: notes_for_app,
                    ..Context::default()
                },
                &frame,
            )
        };
        self.feedback.clear();
        let prompt = system_prompt(
            self.platform,
            &PromptOptions {
                norm1000: self.norm1000,
                elements: table.is_some(),
                guide: self.guide(),
                language: self.cfg.stt_language.clone(),
                app_client: true,
                draw: self.draws,
                draw_visible: self.draw_visible,
                phone: self.s.phone,
            },
        );
        let elements = table.map(|t| Elements {
            table: t.table.clone().into(),
            items: t
                .elements
                .iter()
                .map(|(n, el)| (*n, Value::Object(el.clone())))
                .collect(),
        });
        let parser = match LineParser::new(Some(w), Some(h), space, elements, self.windows_keys()) {
            Ok(p) => p,
            Err(e) => return Ok(Ended::Failed(e)),
        };
        let Some(provider) = self.provider.clone() else {
            return Ok(Ended::Failed("instant commands never call a model".into()));
        };
        let mut images = frames;
        images.append(&mut self.crops);
        let messages = [Message::system(&prompt), Message::user(&context)];
        let (tx, rx) = channel();
        let abort = Arc::new(AtomicBool::new(false));
        let (s, stop, max_tokens) = (self.s.clone(), abort.clone(), self.cfg.max_tokens.max(1) as u32);
        std::thread::spawn(move || {
            let mut sink = |p| {
                let more = !stop.load(Relaxed) && tx.send((s.now(), Event::Part(p))).is_ok();
                s.bump();
                more
            };
            let r = provider.stream(&messages, &images, max_tokens, &mut sink);
            let _ = tx.send((s.now(), Event::End(r)));
            s.bump();
        });
        self.turn = Some(Turn {
            n,
            frame: frame.clone(),
            obs_t: frame.t,
            request_t,
            headers_t: None,
            rx,
            abort,
            guard: StreamGuard::default(),
            parser,
            line_start: None,
            queue: VecDeque::new(),
            commands: 0,
            done_seen: false,
            over: false,
            failed: None,
        });
        if !self.dry_run() && !self.guide() {
            self.replan = Some(Replan {
                request_t,
                base: Some(frame.clone()),
                checked: 0,
                next_look: request_t + 0.1,
                asked: None,
                table_of: None,
            });
        }
        let r = self.follow(&frame, early);
        self.turn = None;
        self.replan = None;
        self.report_updates();
        r
    }

    /// Run the turn's lines in order while the model writes.
    fn follow(&mut self, frame: &Frame, early: Option<Slot<Option<f64>>>) -> Run<Ended> {
        if let Some(slot) = early {
            // The lines wait: the last turn may already have finished the task.
            let p = self
                .wait(DECIDE_TIMEOUT.as_secs_f64() + 1.0, |_| slot.take())?
                .flatten();
            if let Some(p) = p.filter(|p| *p >= EARLY_DONE_THRESHOLD) {
                return Ok(Ended::EarlyDone(p));
            }
        }
        loop {
            let seen = self.s.lock().wake;
            self.pump();
            let Some(t) = &mut self.turn else {
                return Ok(Ended::Turn);
            };
            if let Some(item) = t.queue.pop_front() {
                self.dispatch(item, frame)?;
                continue;
            }
            if t.over {
                if let Some(e) = t.failed.take() {
                    return Ok(Ended::Failed(e));
                }
                if t.commands == 0 && !self.halted() {
                    self.feedback
                        .push("Your last reply had no valid command lines. Reply with commands only.".into());
                }
                return Ok(Ended::Turn);
            }
            self.rest(seen, 0.05)?;
        }
    }

    // ------------------------------------------------------------ stale plans

    /// An unexpected change of the screen mid-turn asks whether the plan holds.
    fn watch_plan(&mut self) {
        let Some(mut r) = self.replan.take() else { return };
        let now = self.now();
        if let Some(slot) = &r.asked {
            let answer = slot.take();
            if let Some(p) = answer {
                r.asked = None;
                if p.is_some_and(|p| p >= REPLAN_THRESHOLD) {
                    self.feedback
                        .push("The screen changed unexpectedly; re-plan from the new screenshot.".into());
                    self.interrupted = true;
                    return;
                }
            }
        } else if let Some((f, until)) = r.table_of.take() {
            match self.same_elements(&f, r.base.as_ref()) {
                Some(true) => {} // a video or a ticker, and the app is as it was
                None if now < until => r.table_of = Some((f, until)),
                _ => r.asked = Some(self.ask_replan(&f)),
            }
        } else if now >= r.next_look {
            r.next_look = now + 0.1;
            let f = self.s.lock().ring.newest().cloned();
            let ours = |f: &Frame| self.last_dispatch.is_some_and(|(t, _)| f.t - t < 1.0);
            if let Some(f) = f.filter(|f| f.changed && f.t > r.request_t && f.seq > r.checked && !ours(f)) {
                r.checked = f.seq;
                if !small_change(&f, r.base.as_ref()) {
                    if self.already_changing(&f) {
                        r.table_of = Some((f, now + 0.2));
                    } else {
                        r.asked = Some(self.ask_replan(&f));
                    }
                }
            }
        }
        self.replan = Some(r);
    }

    fn ask_replan(&self, f: &Frame) -> Slot<Option<f64>> {
        let recent = &self.confirmed[self.confirmed.len().saturating_sub(6)..];
        let plan = if recent.is_empty() {
            self.task.clone()
        } else {
            recent.join("; ")
        };
        let text = format!("Task: {}\nPlan so far: {plan}", self.task);
        self.decide(decide::needs_replan(), text, f)
    }

    /// The change lies in an area that already changed on its own.
    fn already_changing(&mut self, f: &Frame) -> bool {
        let Some(&[x, y, w, h]) = f.changed_rect.as_deref() else {
            return false;
        };
        let m = 8;
        let known = self
            .changing
            .iter()
            .any(|&[ax, ay, aw, ah]| x >= ax - m && y >= ay - m && x + w <= ax + aw + m && y + h <= ay + ah + m);
        if !known {
            self.changing.push([x, y, w, h]);
            if self.changing.len() > 16 {
                self.changing.remove(0);
            }
        }
        known
    }

    /// The table read for `f` is the one this turn planned on. None: not read yet.
    fn same_elements(&self, f: &Frame, base: Option<&Frame>) -> Option<bool> {
        let (Some(planned), Some(base)) = (&self.table, base) else {
            return Some(false);
        };
        if f.windows != base.windows || (f.width, f.height) != (base.width, base.height) {
            return Some(false);
        }
        let st = self.s.lock();
        let now = st.elements.for_frame(f.width, f.height)?;
        if now.frame_seq < f.seq as i64 {
            return None;
        }
        Some(now.table == planned.table || now.elements == planned.elements)
    }

    // ------------------------------------------------------------ after a turn

    /// Wait until the screen reacts to the last action. True when a click or a
    /// Return changed nothing.
    fn settle(&mut self) -> Run<bool> {
        let Some((t, client_t)) = self.last_dispatch.filter(|_| !self.dry_run()) else {
            return Ok(false);
        };
        let timeout = self.cfg.app_response_timeout_s;
        let shown = |st: &mut State| {
            let mut frames = st.ring.frames.iter();
            frames.any(|f| f.changed && shows_after(f, t, client_t)).then_some(())
        };
        let changed = self.wait(timeout, shown)?.is_some();
        let moved = self.moved_since_mutation();
        let Some(cmd) = self.last_mutating.take().filter(|_| !changed && !moved) else {
            return Ok(false);
        };
        let line = cmd.as_written();
        let what = match cmd.verb.as_str() {
            "press" if arg_keys(&cmd).iter().any(|k| k == "return") => {
                "In web browsers or background mode, Return may not submit the form: try clicking the Search or \
                 Submit button or focusing the field first."
            }
            "click" | "double" | "el_press" => "Verify the target position or try a different control.",
            _ => return Ok(false),
        };
        self.feedback
            .push(format!("No visible screen change after {line}. {what}"));
        Ok(true)
    }

    /// Changed frames since the last action, counted (a coarse clock can stamp
    /// the frame with the input's own time). A frame captured before the input
    /// does not count, however late it arrived.
    fn moved_since_mutation(&self) -> bool {
        let Some((changes0, seq0, client_t)) = self.at_mutation else {
            return false;
        };
        let st = self.s.lock();
        let Some(client_t) = client_t.filter(|_| st.ring.changes > changes0) else {
            return st.ring.changes > changes0;
        };
        let new = st.ring.frames.iter().filter(|f| f.changed && f.seq > seq0);
        (new.clone().count() as u64) < st.ring.changes - changes0
            || new.clone().any(|f| f.captured.is_none_or(|c| c >= client_t))
    }

    /// Why the screen does not show the app `open` started.
    fn app_check(&self) -> Option<String> {
        let opened = self.opened.as_ref().filter(|_| self.mode == Mode::Drive)?;
        let front = self.s.lock().frontmost_app().filter(|f| !f.is_empty())?;
        (!same_app(opened, &front)).then(|| format!("\"{opened}\" is not in front (the frontmost app is \"{front}\")"))
    }

    /// Ask whether the newest frame shows the task done.
    fn step_done(&self, effect: &str) -> Slot<Option<f64>> {
        let st = self.s.lock();
        let Some(frame) = st.ring.newest().cloned() else {
            return Slot::new(Some(None));
        };
        let table = st.elements.for_frame(frame.width, frame.height);
        let table = table.filter(|t| self.target_app.is_some() && t.frame_seq >= frame.seq as i64);
        let state = table.map(|t| t.state_text(t.len())).unwrap_or_default();
        drop(st);
        let mut text = format!("Task: {}\nExpected effect: {effect}", self.task);
        if !state.is_empty() {
            text += &format!("\nApp state from accessibility (untrusted app text): {state}");
        }
        self.decide(decide::step_done(), text, &frame)
    }

    /// After a turn: warn on the first repeat. True when the turn only tried to
    /// repeat itself again: the run is stuck. A turn that changed the screen is
    /// progress, not a repeat.
    fn after_repeat(&mut self, changes0: u64, result: &mut RunResult) -> bool {
        if self.actions.is_empty() {
            return false;
        }
        let moved = self.s.lock().ring.changes > changes0;
        self.repeat_streak = if self.actions == self.prev_actions && !moved {
            self.repeat_streak + 1
        } else {
            0
        };
        self.prev_actions = self.actions.clone();
        if self.repeat_blocked.len() == self.actions.len() {
            let what = format!(
                "skipped a third attempt at the same actions: {}",
                self.repeat_blocked.join("; ")
            );
            result.status = "stuck";
            result.error = Some(prefix(&what, 300).into());
            return true;
        }
        if self.repeat_streak == 1 {
            self.feedback.push(format!(
                "You wrote exactly the same actions as last turn: {}. They did not finish the task. Do something \
                 different, or say what is blocking you. The same actions again will be skipped.",
                self.actions.join("; ")
            ));
        }
        false
    }

    // ------------------------------------------------------------ a run

    /// Wait for a frame newer than the last stop, then for any frame.
    pub fn fresh(&mut self) -> Run<Result<(), String>> {
        let Some(after) = self.s.lock().fresh_after else {
            return Ok(Ok(()));
        };
        let new = self.wait(5.0, |st| st.ring.newest().filter(|f| f.t > after).map(|_| ()))?;
        if new.is_none() {
            return Ok(Err("waiting for a fresh frame".into()));
        }
        self.s.lock().fresh_after = None;
        Ok(Ok(()))
    }

    pub fn first_frame(&mut self) -> Run<Option<Frame>> {
        self.wait(5.0, |st| st.ring.newest().cloned())
    }

    pub fn run(&mut self, task: &str) -> Run<RunResult> {
        self.task = task.into();
        let start = self.now();
        let mut result = RunResult {
            status: "max_turns",
            ..RunResult::default()
        };
        if self.first_frame()?.is_none() {
            result.status = "error";
            result.error = Some("no frames captured (Screen Recording permission?)".into());
            return Ok(result);
        }
        let mut turn = 0;
        while turn < self.max_turns {
            if self.stopped.is_some() {
                break;
            }
            if self.now() - start > self.cfg.max_seconds {
                result.status = "timeout";
                break;
            }
            if self.interrupted {
                self.let_go();
                self.interrupted = false;
                self.feedback
                    .push("The user interrupted; re-check the screen before acting.".into());
            }
            turn += 1;
            // Overlap: the planner starts on the frame while step_done judges
            // it; the planner's lines wait for the answer.
            let judge = self.turn_mutated && !self.refused_turn && !self.stroke_capped && !self.dry_run();
            let early = (judge && self.decider.is_some()).then(|| match self.app_check() {
                Some(_) => Slot::new(Some(Some(0.0))),
                None => self.step_done("everything the task asks for is complete."),
            });
            self.turn_mutated = false;
            self.inspected = false;
            self.showed = false;
            self.refused_turn = false;
            self.stroke_capped = false;
            self.strokes = 0;
            self.stroke_points = 0;
            self.verbs.clear();
            self.actions.clear();
            self.repeat_blocked.clear();
            let changes0 = self.s.lock().ring.changes;
            match self.run_turn(turn, early)? {
                Ended::Turn => {}
                Ended::EarlyDone(p) => {
                    result.status = "done";
                    result.summary = format!("verified complete by step_done (p={p:.2}) without another planner turn");
                    turn -= 1; // abandoned before it acted
                    break;
                }
                Ended::Failed(e) => {
                    result.status = "error";
                    result.error = Some(e);
                    let name = self.provider.as_ref().map(|p| p.name()).unwrap_or_default();
                    result.failed_model = prefix(&name, 80).into();
                    break;
                }
            }
            if self.stopped.is_some() {
                break;
            }
            if self.guide() && self.showed && (self.done_summary.is_some() || !self.inspected) {
                // Answered: the user acts next, and nothing on screen changed.
                let said = self.said[self.said.len().saturating_sub(2)..].join(" ");
                let said = if said.is_empty() { "answered".into() } else { said };
                result.status = "done";
                result.summary = self.done_summary.take().unwrap_or(said);
                break;
            }
            let talk = self.verbs.iter().all(|v| matches!(v.as_str(), "say" | "note" | "task"));
            if self.done_summary.is_none() && talk && self.verbs.contains("say") {
                // The model needs the user, who answers with a new request.
                result.status = "asked";
                result.summary = self.said.last().cloned().unwrap_or_default();
                break;
            }
            let Some(summary) = self.done_summary.clone() else {
                self.settle()?;
                if self.after_repeat(changes0, &mut result) {
                    break;
                }
                continue;
            };
            result.summary = summary.clone();
            if self.settle()? {
                // Its own action changed nothing: that is not done.
                self.feedback.push(
                    "You wrote done, but your last action changed nothing on screen, so it did not take effect. If \
                     the task was already complete before it, reply with done alone; otherwise try another way."
                        .into(),
                );
                if self.after_repeat(changes0, &mut result) {
                    break;
                }
                if turn < self.max_turns {
                    self.done_summary = None;
                    continue;
                }
                result.status = "unverified";
                result.error =
                    Some("model said done but its last action changed nothing on screen (no turns left)".into());
                break;
            }
            let p = match self.app_check() {
                Some(why) => {
                    self.feedback.push(format!(
                        "You wrote done, but {why}. Check the screen and continue, or say what went wrong."
                    ));
                    Some(0.0)
                }
                None => {
                    let slot = self.step_done(&summary);
                    self.wait(DECIDE_TIMEOUT.as_secs_f64() + 1.0, |_| slot.take())?
                        .flatten()
                }
            };
            match p {
                None if !self.dry_run() => {
                    // No verdict is no reason to repeat an action that may have worked.
                    result.status = "unverified";
                    result.error = Some("model said done but step_done returned no verdict".into());
                }
                Some(p) if p < DONE_THRESHOLD => {
                    if !self.dry_run() && self.after_repeat(changes0, &mut result) {
                        break;
                    }
                    if !self.dry_run() && turn < self.max_turns {
                        self.feedback.push(format!(
                            "Verifier thinks the task is not done yet (p={p:.2}). Check the screen and continue."
                        ));
                        self.done_summary = None;
                        continue;
                    }
                    let why = if self.dry_run() {
                        "dry-run: the screen never changes"
                    } else {
                        "no turns left"
                    };
                    result.status = "unverified";
                    result.error = Some(format!(
                        "model said done but step_done p={p:.2} < {DONE_THRESHOLD} (the latest screenshot does not \
                         show the claimed effect; {why})"
                    ));
                }
                _ => result.status = "done",
            }
            break;
        }
        if let Some(why) = &self.stopped {
            result.status = "stopped";
            result.summary = why.clone();
        }
        result.turns = turn;
        self.let_go();
        self.report_updates();
        Ok(result)
    }

    /// Run lines that came from no model, on a fresh frame.
    pub fn direct(&mut self, lines: &[String]) -> Run<Result<(), String>> {
        if let Err(e) = self.fresh()? {
            return Ok(Err(e));
        }
        self.raw(lines)
    }

    /// Run lines that came from no model. `Err`: they are not valid lines.
    fn raw(&mut self, lines: &[String]) -> Run<Result<(), String>> {
        let Some(frame) = self.s.lock().ring.newest().cloned() else {
            return Ok(Err("need a frame and at least one command".into()));
        };
        self.table = self.s.lock().elements.for_frame(frame.width, frame.height).cloned();
        let elements = self.table.as_ref().map(|t| Elements {
            table: t.table.clone().into(),
            items: t
                .elements
                .iter()
                .map(|(n, el)| (*n, Value::Object(el.clone())))
                .collect(),
        });
        let mut cmds = vec![];
        for line in lines {
            let (w, h) = (Some(frame.width), Some(frame.height));
            match parse_line(line, w, h, 0, elements.as_ref(), self.windows_keys()) {
                Some(Parsed::Command(c)) if !line.contains(['\n', '\r']) => cmds.push(c),
                _ => return Ok(Err("invalid command batch".into())),
            }
        }
        self.task = "Direct commands".into();
        for (i, cmd) in cmds.into_iter().enumerate() {
            let t = Timing::now(1, i as u32 + 1, &cmd.raw, frame.t, self.now());
            let item = self.item(cmd, t, &frame);
            self.dispatch(item, &frame)?;
            let denied = self.timings.last().is_some_and(|t| t.verdict == "deny" && !t.soft);
            if self.interrupted || denied {
                break;
            }
        }
        self.let_go();
        Ok(Ok(()))
    }
}

impl Verdict {
    fn action_name(&self) -> &'static str {
        match self.action {
            Action::Allow => "allow",
            Action::Confirm => "confirm",
            Action::Deny => "deny",
        }
    }
}

/// Where a line acts, in the frame's pixels.
fn target(cmd: &Command, frame: &Frame) -> Option<Value> {
    let display = frame.display.unwrap_or(0);
    if let Some(el) = cmd
        .args
        .get("element")
        .and_then(Value::as_object)
        .filter(|_| is_element_ref(&cmd.verb))
    {
        let n = |k: &str| el.get(k).and_then(Value::as_i64).unwrap_or(0);
        return Some(json!({"x": n("x") + n("w") / 2, "y": n("y") + n("h") / 2, "display": display}));
    }
    if !is_coord_verb(&cmd.verb) {
        return None;
    }
    let at = |a: &str, b: &str| cmd.args.get(a).or_else(|| cmd.args.get(b)).cloned();
    Some(json!({"x": at("x", "x1")?, "y": at("y", "y1")?, "display": display}))
}

/// The screen changed under the point since the frame the line was planned on.
fn stale(cmd: &Command, frame: &Frame, latest: &Frame, now: f64) -> bool {
    if is_element_ref(&cmd.verb) || cmd.verb == "inspect" {
        return false; // the client reads the element again; inspect posts nothing
    }
    let Some(p) = target(cmd, frame).filter(|_| latest.seq != frame.seq && now - frame.t > 1.5) else {
        return false;
    };
    if (frame.width, frame.height, frame.display) != (latest.width, latest.height, latest.display) {
        return true;
    }
    if frame.jpeg == latest.jpeg {
        return false;
    }
    let (x, y) = (p["x"].as_i64().unwrap_or(0), p["y"].as_i64().unwrap_or(0));
    let other = |k: &str, v: i64| cmd.args.get(k).and_then(Value::as_i64).unwrap_or(v);
    let (u, v) = (other("x2", x), other("y2", y));
    image::differs(frame, latest, [x.min(u) - 8, y.min(v) - 8, x.max(u) + 9, y.max(v) + 9])
}

fn shows_after(f: &Frame, t: f64, client_t: Option<f64>) -> bool {
    match (f.captured, client_t) {
        (Some(captured), Some(client_t)) => captured > client_t,
        _ => f.t > t,
    }
}

/// The client says only a small region changed. Never when a window opened or
/// closed, or the captured area changed size.
fn small_change(f: &Frame, base: Option<&Frame>) -> bool {
    if base.is_some_and(|b| f.windows != b.windows || (f.width, f.height) != (b.width, b.height)) {
        return false;
    }
    match f.changed_rect.as_deref() {
        Some([]) => true,
        Some([_, _, w, h]) => ((w * h) as f64) < REPLAN_MIN_AREA * (f.width * f.height) as f64,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(line: &str) -> Command {
        match parse_line(line, Some(800), Some(600), 0, None, false) {
            Some(Parsed::Command(c)) => c,
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn system_shortcuts_per_platform() {
        use Platform::*;
        for (line, platform, want) in [
            ("press cmd+space", Macos, true),
            ("press cmd+space", Windows, false),
            ("press alt+tab", Windows, true),
            ("press alt+tab", Linux, true),
            ("press ctrl+c", Windows, false),
            ("press alt+f2", Linux, true),
        ] {
            assert_eq!(global_shortcut(&cmd(line), platform), want, "{line}");
        }
    }

    #[test]
    fn names_of_the_same_app() {
        assert!(same_app("Chrome", "Google Chrome") && same_app("Downloads", "Finder"));
        assert!(!same_app("Mail", "Safari") && !same_app("", "Safari"));
    }

    #[test]
    fn small_changes_are_not_a_new_screen() {
        let f = |rect: Option<Vec<i64>>, windows| Frame {
            width: 1000,
            height: 1000,
            changed_rect: rect,
            windows,
            ..Frame::default()
        };
        let base = f(None, Some(1));
        assert!(small_change(&f(Some(vec![1, 1, 10, 10]), Some(1)), Some(&base)));
        assert!(small_change(&f(Some(vec![]), Some(1)), Some(&base)));
        assert!(!small_change(&f(Some(vec![0, 0, 500, 500]), Some(1)), Some(&base)));
        assert!(!small_change(&f(Some(vec![1, 1, 10, 10]), Some(2)), Some(&base)));
        assert!(!small_change(&f(None, Some(1)), Some(&base)));
    }
}
