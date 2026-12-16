//! One session on a phone: the client's half of the protocol, in memory.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_brain::config::Config;
use freefall_brain::frame::jpeg_size;
use freefall_brain::gate::{arg_keys, arg_str};
use freefall_brain::redact;
use freefall_brain::session::{Host, Session, random_hex};
use freefall_lines::commands::{Command, Elements, Parsed, parse_line};
use freefall_protocol::{Mode, ev};
use serde_json::{Map, Value, json};

use crate::bridge::{Bridge, HostHttp};

/// How long the app may take for one action.
const ACT: Duration = Duration::from_secs(20);

pub struct Phone {
    bridge: Arc<Bridge>,
    session: Arc<Session>,
    shared: Arc<Shared>,
}

struct Shared {
    /// The clock of screenshots and results.
    start: Instant,
    seq: AtomicU64,
    /// Counts stops: a command from before one is dropped.
    stops: AtomicU64,
    closed: AtomicBool,
    screen: Mutex<Screen>,
}

/// The newest screenshot's size and controls.
#[derive(Clone, Default)]
struct Screen {
    w: i64,
    h: i64,
    /// The app's own name for this list of controls.
    table: String,
    elements: Vec<(i64, Value)>,
}

fn text<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or("")
}

/// The brain's settings from what the app keeps: `provider`, `decider`,
/// `keys` by vendor, `language`, `data_dir` and `confirmations`.
fn config(v: &Value) -> Result<Config, String> {
    let mut cfg = Config {
        // A phone gives about one screenshot a second.
        app_response_timeout_s: 3.0,
        max_seconds: 180.0,
        data_dir: text(v, "data_dir").into(),
        stt_language: text(v, "language").into(),
        confirmations: v["confirmations"] != false,
        ..Config::default()
    };
    for (vendor, key) in v["keys"].as_object().into_iter().flatten() {
        if let Some(key) = key.as_str().filter(|k| !k.is_empty()) {
            redact::remember(key);
            cfg.host_keys.insert(vendor.clone(), key.into());
        }
    }
    if !text(v, "provider").is_empty() {
        cfg.provider = text(v, "provider").into();
    }
    if !text(v, "decider").is_empty() {
        cfg.decider = text(v, "decider").into();
    } else if cfg.provider.starts_with("fake") {
        cfg.decider = "local".into();
    } else if cfg.api_key("openai").is_none() {
        // One key is enough: the planner's own model judges risk too.
        cfg.decider = format!("structured:{}", cfg.provider);
    }
    cfg.check()?;
    Ok(cfg)
}

impl Phone {
    /// `settings`: see `config`, with `mode` (dry-run, drive or guide) and
    /// `acts` (false on iOS, where no app may control another one).
    pub fn new(settings: &str) -> Result<Phone, String> {
        let v: Value = serde_json::from_str(settings).map_err(|e| format!("config: {e}"))?;
        let bridge = Arc::new(Bridge::default());
        let mut host = Host::new(Arc::new(HostHttp(bridge.clone())));
        host.phone = true;
        host.lock = None; // one app, one session: nothing else acts here
        Phone::with(&v, config(&v)?, host, bridge)
    }

    fn with(v: &Value, cfg: Config, host: Host, bridge: Arc<Bridge>) -> Result<Phone, String> {
        let shared = Arc::new(Shared {
            start: Instant::now(),
            seq: AtomicU64::new(0),
            stops: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            screen: Mutex::default(),
        });
        let (tx, rx) = channel();
        let (b, s) = (bridge.clone(), shared.clone());
        let session = Session::new(cfg, host, Box::new(move |t| relay(&t, &b, &s, &tx)));
        let mode = Some(text(v, "mode")).filter(|m| !m.is_empty()).unwrap_or("dry-run");
        let modes: &[&str] = if v["acts"] == false {
            &["dry-run", "guide"]
        } else {
            &["dry-run", "drive", "guide"]
        };
        // The app owns this brain: the user's own settings count.
        let token = random_hex();
        let create = json!({
            "client": "freefall-mobile/0.2",
            "mode": mode,
            "modes": modes,
            "drive_consent": mode == "drive",
            "confirmations": v["confirmations"] != false,
            "platform": "linux",
            "target_app": "phone",
            "capture": "screen",
            "capabilities": ["ax.elements"],
            "owner_token": token,
        });
        session.create(&event(ev::SESSION_CREATE, create), Some(&token))?;
        let runner = Runner {
            bridge: bridge.clone(),
            session: session.clone(),
            shared: shared.clone(),
            mode: serde_json::from_value(mode.into()).map_err(|_| "unknown mode")?,
        };
        std::thread::spawn(move || runner.run(&rx));
        Ok(Phone {
            bridge,
            session,
            shared,
        })
    }

    /// One message from the app.
    pub fn send(&self, message: &str) -> Result<(), String> {
        let v: Value = serde_json::from_str(message).map_err(|e| e.to_string())?;
        let (kind, data) = match text(&v, "op") {
            "say" => (ev::INPUT_TEXT_APPEND, json!({"text": text(&v, "text")})),
            "stop" => (
                ev::INPUT_NACK,
                json!({"scope": "escape", "cmd_ids": [], "released": []}),
            ),
            "answer" => (
                ev::CONFIRM_REPLY,
                json!({"confirm_id": text(&v, "id"), "approved": v["approved"] == true}),
            ),
            "done" | "http" => {
                self.bridge.answer(v);
                return Ok(());
            }
            other => return Err(format!("unknown op {other:?}")),
        };
        let say = kind == ev::INPUT_TEXT_APPEND;
        if say {
            // Before the task: its own end may come at once.
            self.bridge.push(json!({"op": "working", "on": true}));
        }
        if let Err(f) = self.session.receive(&event(kind, data)) {
            self.session.fault(&f);
        }
        if self.session.idle() {
            self.bridge.push(json!({"op": "working", "on": false}));
        }
        Ok(())
    }

    /// A screenshot (JPEG) and what is on it: `app` (the name of the app in
    /// front), `age_ms` (how long ago it was taken), `table` (the app's own name for this list of controls) and
    /// `elements`: `{n, role, title, label, value, enabled, x, y, w, h}` in the
    /// screenshot's pixels.
    pub fn frame(&self, jpeg: &[u8], about: &str) -> Result<(), String> {
        let about: Value = serde_json::from_str(about).map_err(|e| e.to_string())?;
        let (w, h) = jpeg_size(jpeg).ok_or("not a JPEG")?;
        // A password field's row goes no further, whatever the app sent.
        let rows = about["elements"].as_array().into_iter().flatten();
        let rows: Vec<Value> = rows.filter(|e| e["password"] != true).cloned().collect();
        let seq = self.shared.seq.fetch_add(1, Relaxed) + 1;
        let age = about["age_ms"].as_f64().unwrap_or(0.0).max(0.0) / 1000.0;
        let taken = (self.shared.start.elapsed().as_secs_f64() - age).max(0.0);
        let mut msg = vec![1];
        msg.extend(taken.to_be_bytes());
        msg.extend((seq as u32).to_be_bytes());
        msg.extend_from_slice(jpeg);
        *self.shared.screen.lock().unwrap() = Screen {
            w,
            h,
            table: text(&about, "table").into(),
            elements: rows
                .iter()
                .filter_map(|e| Some((e["n"].as_i64()?, e.clone())))
                .collect(),
        };
        let receive = |kind, data| self.session.receive(&event(kind, data)).map_err(|f| f.message);
        self.session.media(&msg).map_err(|f| f.message)?;
        let pointer = json!({"x": 0, "y": 0});
        receive(
            ev::CLIENT_STATE,
            json!({"held": [], "frontmost_app": about["app"].as_str(), "pointer": pointer}),
        )?;
        if about["table"].is_string() {
            let table = json!({"table": about["table"], "frame_seq": seq, "frame": [w, h], "elements": rows});
            receive(ev::AX_ELEMENTS, table)?;
        }
        Ok(())
    }

    /// The next message for the app, or None after `timeout`.
    pub fn next(&self, timeout: Duration) -> Option<String> {
        self.bridge.next(timeout).map(|v| v.to_string())
    }

    pub fn idle(&self) -> bool {
        self.session.idle()
    }
}

impl Drop for Phone {
    fn drop(&mut self) {
        self.shared.stops.fetch_add(1, Relaxed);
        self.shared.closed.store(true, Relaxed);
        self.session.close();
    }
}

fn event(kind: &str, data: Value) -> String {
    json!({"type": kind, "id": "evt_app", "session": null, "ts": 0, "data": data}).to_string()
}

/// What the brain says goes to the app at once; commands wait their turn.
fn relay(message: &str, b: &Bridge, shared: &Shared, commands: &Sender<(u64, Value)>) {
    let Ok(mut v) = serde_json::from_str::<Value>(message) else {
        return;
    };
    let mut d = v["data"].take();
    let op = match text(&v, "type") {
        ev::COMMANDS => {
            let _ = commands.send((shared.stops.load(Relaxed), d));
            return;
        }
        ev::LABEL_UPDATED => {
            if matches!(text(&d, "label"), "Paused" | "Listening") {
                shared.stops.fetch_add(1, Relaxed);
            }
            "label"
        }
        ev::CONFIRM_REQUEST => {
            d["id"] = d["confirm_id"].take();
            d["seconds"] = d["countdown_s"].take();
            "confirm"
        }
        ev::SAY => "say",
        ev::ERROR => "error",
        ev::TASK_UPDATED => "task",
        _ => return,
    };
    d["op"] = op.into();
    let over = d["label"] == "Listening";
    b.push(d);
    if over {
        b.push(json!({"op": "working", "on": false}));
    }
}

struct Runner {
    bridge: Arc<Bridge>,
    session: Arc<Session>,
    shared: Arc<Shared>,
    mode: Mode,
}

impl Runner {
    fn run(&self, rx: &Receiver<(u64, Value)>) {
        while !self.shared.closed.load(Relaxed) {
            let (stops, batch) = match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(x) => x,
                Err(RecvTimeoutError::Timeout) => continue,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            for c in batch["cmds"].as_array().into_iter().flatten() {
                let r = self.command(c, stops);
                let at = self.shared.start.elapsed().as_secs_f64();
                let mut result = json!({"cmd_id": c["cmd_id"], "ok": r.is_ok(), "at": at});
                if let Err(e) = r {
                    result["error"] = e.into();
                }
                let results = event(ev::COMMAND_RESULTS, json!({"results": [result]}));
                let _ = self.session.receive(&results);
            }
        }
    }

    fn stopped(&self, stops: u64) -> bool {
        self.shared.stops.load(Relaxed) != stops
    }

    fn command(&self, c: &Value, stops: u64) -> Result<(), String> {
        if self.stopped(stops) {
            return Err("stopped".into());
        }
        let s = self.shared.screen.lock().unwrap().clone();
        // The controls the brain chose from, or nothing.
        if c["element"].is_object() && text(&c["element"], "table") != s.table {
            return Err("stale_target".into());
        }
        let elements = Elements {
            table: s.table.clone().into(),
            items: s.elements.iter().cloned().collect(),
        };
        let parsed = parse_line(text(c, "line"), Some(s.w), Some(s.h), 0, Some(&elements), false);
        let Some(Parsed::Command(cmd)) = parsed else {
            return Err("bad_command: not a line this phone runs".into());
        };
        if cmd.verb == "wait" {
            let end = Instant::now() + Duration::from_millis(cmd.int("ms").clamp(0, 10_000) as u64);
            while Instant::now() < end && !self.stopped(stops) {
                std::thread::sleep(Duration::from_millis(20));
            }
            return Ok(());
        }
        if let Some(mark) = drawing(&cmd, &s) {
            self.bridge.push(mark);
            return Ok(());
        }
        let Some(act) = action(&cmd, &s)? else {
            return Ok(()); // say, done, move: nothing to do
        };
        match self.mode {
            Mode::DryRun => return Ok(()),
            Mode::Guide => return Err("guide_mode: Guide never acts".into()),
            _ => {}
        }
        let (id, rx) = self.bridge.ask(act);
        let end = Instant::now() + ACT;
        let r = loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Ok(v) if v["ok"] == true => break Ok(()),
                Ok(v) if text(&v, "error").is_empty() => break Err("failed".into()),
                Ok(v) => break Err(text(&v, "error").to_string()),
                Err(_) if self.stopped(stops) => break Err("stopped".into()),
                Err(_) if Instant::now() >= end => break Err("the app did not answer".into()),
                Err(_) => {}
            }
        };
        self.bridge.forget(id);
        r
    }
}

/// The middle of pixel `v`, as a fraction of `size`.
fn part(v: i64, size: i64) -> f64 {
    (v.clamp(0, size - 1) as f64 + 0.5) / size.max(1) as f64
}

/// What the app should do for a line; None when there is nothing to do.
fn action(cmd: &Command, s: &Screen) -> Result<Option<Value>, String> {
    let x = |k: &str| part(cmd.int(k), s.w);
    let y = |k: &str| part(cmd.int(k), s.h);
    let words = arg_str(cmd, "text").unwrap_or("");
    let node = |what: &str| json!({"do": what, "table": s.table, "n": cmd.int("el")});
    let mut act = match cmd.verb.as_str() {
        "click" if arg_str(cmd, "button") == Some("right") => json!({"do": "long_press", "x": x("x"), "y": y("y")}),
        "click" => json!({"do": "tap", "x": x("x"), "y": y("y"), "times": cmd.int("count").clamp(1, 3)}),
        "double" => json!({"do": "tap", "x": x("x"), "y": y("y"), "times": 2}),
        "drag" => json!({"do": "swipe", "x": x("x1"), "y": y("y1"), "x2": x("x2"), "y2": y("y2"), "ms": 600}),
        "scroll" => {
            // The finger goes the other way, inside the middle of the screen
            // (its edges belong to the system's own gestures).
            let path = |at: i64, d: i64, size: i64| {
                let half = d.clamp(-size * 7 / 10, size * 7 / 10) / 2;
                let edge = size / 10 + half.abs();
                let at = at.clamp(edge, (size - edge).max(edge));
                (part(at + half, size), part(at - half, size))
            };
            let (x, x2) = path(cmd.int("x"), cmd.int("dx"), s.w);
            let (y, y2) = path(cmd.int("y"), cmd.int("dy"), s.h);
            json!({"do": "swipe", "x": x, "y": y, "x2": x2, "y2": y2, "ms": 300})
        }
        "type" => json!({"do": "type", "text": words}),
        "open" => json!({"do": "open", "text": words}),
        "press" => {
            let key = match arg_keys(cmd).join("+").as_str() {
                "escape" => "back",
                "return" => "enter",
                "delete" => "delete",
                _ => return Err("bad_command: a phone has only return, escape and backspace".into()),
            };
            json!({"do": "key", "key": key})
        }
        "el_press" => node("press"),
        "el_focus" => node("focus"),
        "el_type" => {
            let mut v = node("set_text");
            v["text"] = words.into();
            v
        }
        "hold" | "copy" => return Err(format!("bad_command: a phone has no {}", cmd.verb)),
        _ => return Ok(None),
    };
    act["op"] = "act".into();
    Ok(Some(act))
}

/// A mark on the screen, every place as a fraction of it.
fn drawing(cmd: &Command, s: &Screen) -> Option<Value> {
    let verb = match cmd.verb.as_str() {
        "point_at" | "el_point" => "point",
        v @ ("circle" | "arrow" | "highlight" | "clear") => v,
        _ => return None,
    };
    let of = |v: f64, size: i64| v / size.max(1) as f64;
    let mut out = Map::new();
    out.insert("op".into(), "draw".into());
    out.insert("verb".into(), verb.into());
    if let Some(label) = cmd.args.get("label") {
        out.insert("label".into(), label.clone());
    }
    if let Some(el) = cmd.args.get("element") {
        let n = |k: &str| el[k].as_f64().unwrap_or(0.0);
        out.insert("x".into(), of(n("x") + n("w") / 2.0, s.w).into());
        out.insert("y".into(), of(n("y") + n("h") / 2.0, s.h).into());
    }
    for (k, v) in &cmd.args {
        let size = match k.as_str() {
            "x" | "x1" | "x2" | "w" | "r" => s.w,
            "y" | "y1" | "y2" | "h" => s.h,
            _ => continue,
        };
        out.insert(k.clone(), of(v.as_f64()?, size).into());
    }
    Some(Value::Object(out))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SETTINGS: &str = r#"{"data_dir": "/nowhere", "provider": "fake:demo", "mode": "drive"}"#;

    fn act(line: &str) -> Result<Option<Value>, String> {
        let s = Screen {
            w: 100,
            h: 200,
            ..Screen::default()
        };
        match parse_line(line, Some(100), Some(200), 0, None, false) {
            Some(Parsed::Command(c)) => action(&c, &s),
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn lines_become_gestures() {
        let tap = act("click 50 100").unwrap().unwrap();
        assert_eq!(
            (&tap["do"], &tap["x"], &tap["times"]),
            (&json!("tap"), &json!(0.505), &json!(1))
        );
        assert_eq!(act("rightclick 5 5").unwrap().unwrap()["do"], "long_press");
        assert_eq!(act("press escape").unwrap().unwrap()["key"], "back");
        assert!(act("press ctrl+w").is_err() && act("hold mouse").is_err());
        assert_eq!(act("move 5 5"), Ok(None));
        let down = act("scroll 50 100 0 5000").unwrap().unwrap();
        let (from, to) = (down["y"].as_f64().unwrap(), down["y2"].as_f64().unwrap());
        assert!(from > to && from < 0.95 && to > 0.05, "{down}");
        assert_eq!(down["x"], down["x2"]);
    }

    #[test]
    fn one_key_is_enough() {
        let v = json!({"data_dir": "/x", "provider": "gemini:g", "keys": {"gemini": "0123456789"}});
        let c = config(&v).unwrap();
        assert_eq!(c.decider, "structured:gemini:g");
        assert!(config(&json!({})).is_err());
    }

    #[test]
    fn a_scripted_model_never_acts() {
        let p = Phone::new(SETTINGS).unwrap();
        p.send(r#"{"op": "say", "text": "show me"}"#).unwrap();
        let seen: Vec<String> = std::iter::from_fn(|| p.next(Duration::from_millis(50))).collect();
        assert!(seen.iter().any(|t| t.contains("dry_run_only")), "{seen:?}");
        assert!(!seen.iter().any(|t| t.contains("\"act\"")), "{seen:?}");
    }
}
