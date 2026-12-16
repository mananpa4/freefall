//! A whole session in memory: scripted models, a scripted client, no network.

use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use freefall_brain::config::Config;
use freefall_brain::decide::Fake as FakeDecider;
use freefall_brain::http::NoHttp;
use freefall_brain::image::Image;
use freefall_brain::providers::Fake;
use freefall_brain::session::{Host, Session};
use serde_json::{Value, json};

/// A client that acknowledges every command and answers every question.
struct Client {
    s: Arc<Session>,
    rx: Receiver<String>,
    planner: Arc<Fake>,
    seq: u32,
    /// Everything the brain sent.
    seen: Vec<Value>,
    approve: bool,
    /// The error for the next command, if any.
    fail: Option<&'static str>,
    /// Show a new screen after each command.
    reacts: bool,
    acks: bool,
}

const TOKEN: &str = "0123456789abcdef0123456789abcdef";

fn client(mode: &str, scripts: &[&str], more: Value) -> Client {
    client_with(mode, Fake::new(scripts), &[("step_done", 0.9)], more)
}

fn client_with(mode: &str, planner: Fake, answers: &[(&str, f64)], more: Value) -> Client {
    let planner = Arc::new(planner);
    let mut host = Host::new(Arc::new(NoHttp));
    host.lock = None;
    host.provider = Some(planner.clone());
    host.decider = Some(Arc::new(FakeDecider {
        answers: answers.iter().map(|(k, v)| (k.to_string(), *v)).collect(),
        ..FakeDecider::default()
    }));
    let cfg = Config {
        app_response_timeout_s: 0.3,
        app_notes: false,
        ..Config::default()
    };
    let (tx, rx) = channel();
    let tx = Mutex::new(tx);
    let out = Box::new(move |t| {
        let _ = tx.lock().unwrap().send(t);
    });
    let s = Session::new(cfg, host, out);
    let mut data = json!({
        "mode": mode, "modes": ["dry-run", "background", "drive", "guide"], "drive_consent": true,
        "platform": "windows", "owner_token": TOKEN,
        "displays": [{"id": 1, "width_pt": 400, "height_pt": 300, "scale": 1, "origin": [0, 0]}],
    });
    data.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    s.create(&event("session.create", data), Some(TOKEN)).unwrap();
    let mut c = Client {
        s,
        rx,
        planner,
        seq: 0,
        seen: vec![],
        approve: true,
        fail: None,
        reacts: true,
        acks: true,
    };
    c.frame();
    c
}

fn event(kind: &str, data: Value) -> String {
    json!({"type": kind, "id": "e", "ts": 1, "data": data}).to_string()
}

impl Client {
    fn send(&self, kind: &str, data: Value) {
        if let Err(f) = self.s.receive(&event(kind, data)) {
            self.s.fault(&f);
        }
    }

    /// A new screen: every frame has another grey.
    fn frame(&mut self) {
        self.seq += 1;
        let v = (self.seq * 37 % 256) as u8;
        let jpeg = Image {
            w: 400,
            h: 300,
            rgb: vec![v; 400 * 300 * 3],
        };
        let mut msg = vec![1];
        msg.extend(f64::from(self.seq).to_be_bytes());
        msg.extend(self.seq.to_be_bytes());
        msg.extend(jpeg.jpeg(80).unwrap());
        self.s.media(&msg).unwrap();
    }

    fn say(&self, text: &str) {
        self.send("input.text.append", json!({"text": text}));
    }

    fn handle(&mut self, e: Value) {
        match e["type"].as_str().unwrap() {
            "computer.commands" if self.acks => {
                let id = &e["data"]["cmds"][0]["cmd_id"];
                let error = self.fail.take();
                // Before the answer, so no check of the screen can miss it.
                if self.reacts {
                    self.frame();
                }
                let mut r = json!({"cmd_id": id, "ok": error.is_none(), "at": 0.0});
                if let Some(e) = error {
                    r["error"] = e.into();
                }
                self.send("computer.command.results", json!({"results": [r]}));
            }
            "confirm.request" => {
                let id = &e["data"]["confirm_id"];
                self.send("confirm.reply", json!({"confirm_id": id, "approved": self.approve}));
            }
            _ => {}
        }
        self.seen.push(e);
    }

    /// Play the client until the brain's task ended.
    fn finish(&mut self) {
        let end = Instant::now() + Duration::from_secs(15);
        loop {
            while let Ok(t) = self.rx.recv_timeout(Duration::from_millis(10)) {
                self.handle(serde_json::from_str(&t).unwrap());
            }
            if self.s.idle() {
                break;
            }
            assert!(Instant::now() < end, "the task did not end: {:#?}", self.seen);
        }
    }

    fn until(&mut self, f: impl Fn(&Value) -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !self.seen.iter().any(&f) {
            assert!(Instant::now() < end, "it never came: {:#?}", self.seen);
            if let Ok(t) = self.rx.recv_timeout(Duration::from_millis(10)) {
                self.handle(serde_json::from_str(&t).unwrap());
            }
        }
    }

    fn events(&self, kind: &str) -> Vec<&Value> {
        let of = |e: &&Value| e["type"] == kind;
        self.seen.iter().filter(of).map(|e| &e["data"]).collect()
    }

    fn lines(&self) -> Vec<&str> {
        let cmds = self.events("computer.commands");
        cmds.iter().map(|d| d["cmds"][0]["line"].as_str().unwrap()).collect()
    }

    fn errors(&self) -> Vec<String> {
        let show = |d: &&Value| format!("{}: {}", d["code"].as_str().unwrap(), d["message"].as_str().unwrap());
        self.events("error").iter().map(show).collect()
    }

    /// The last state of the newest task.
    fn state(&self) -> &str {
        self.events("task.updated").last().unwrap()["state"].as_str().unwrap()
    }

    fn asked(&self) -> Vec<String> {
        let asked = self.planner.asked.lock().unwrap();
        asked.iter().map(|(m, _)| m.last().unwrap().content.clone()).collect()
    }

    fn table(&self, elements: Value) {
        self.send(
            "ax.elements",
            json!({"table": "t1", "frame_seq": self.seq, "frame": [400, 300], "elements": elements}),
        );
    }
}

#[test]
fn a_task_runs_to_done() {
    let script = "say \"on it\"\nclick 100 100\ntype \"hello\"\ndone \"typed it\"\n";
    let mut c = client("drive", &[script], json!({}));
    c.say("write a greeting");
    c.finish();
    assert_eq!(
        c.lines(),
        ["say \"on it\"", "click 100 100", "type \"hello\"", "done \"typed it\""]
    );
    assert_eq!((c.state(), c.errors().len()), ("done", 0), "{:?}", c.errors());
    assert_eq!(c.events("say")[0]["text"], "on it");
    assert!(c.events("clock.report").len() >= 4);
    let labels: Vec<&str> = c
        .events("computer.label.updated")
        .iter()
        .map(|d| d["label"].as_str().unwrap())
        .collect();
    assert_eq!(labels, ["Listening", "Thinking", "Working", "Listening"]);
}

#[test]
fn a_refused_confirmation_never_reaches_the_client() {
    for approve in [false, true] {
        let mut c = client("drive", &["press alt+f4\ndone \"closed\"\n"], json!({}));
        c.approve = approve;
        c.say("close the window please");
        c.finish();
        assert_eq!(c.events("confirm.request").len(), 1, "{:#?}", c.seen);
        assert_eq!(c.lines().contains(&"press alt+f4"), approve);
        assert_eq!(c.state(), if approve { "done" } else { "stopped" });
    }
}

#[test]
fn a_stop_ends_the_task_at_once() {
    let mut planner = Fake::new(&["click 10 10\nclick 20 20\nclick 30 30\n"]);
    planner.delay = Duration::from_millis(40);
    let mut c = client_with("drive", planner, &[], json!({}));
    c.acks = false;
    c.say("do things");
    c.until(|e| e["type"] == "computer.commands");
    c.send(
        "computer.input.nack",
        json!({"scope": "escape", "cmd_ids": [], "released": []}),
    );
    let sent = c.lines().len();
    c.finish();
    assert_eq!(c.lines().len(), sent);
    assert_eq!(c.state(), "stopped");
    assert!(c.errors().is_empty(), "{:?}", c.errors());
    assert_eq!(c.events("computer.label.updated").last().unwrap()["label"], "Paused");
}

#[test]
fn a_new_request_replaces_the_running_one() {
    let mut planner = Fake::new(&["wait 10\nclick 10 10\n", "say \"second\"\ndone \"second\"\n"]);
    planner.delay = Duration::from_millis(30);
    let mut c = client_with("drive", planner, &[("step_done", 0.9)], json!({}));
    c.say("first thing");
    c.until(|e| e["data"]["label"] == "Thinking");
    c.say("no, the second thing");
    c.frame(); // the next task waits for a screen newer than the stop
    c.finish();
    let tasks = c.events("task.updated");
    let last = |title: &str| tasks.iter().rfind(|t| t["title"] == title).unwrap()["state"].clone();
    assert_eq!(last("first thing"), "stopped");
    assert_eq!(last("no, the second thing"), "done");
    assert!(c.errors().is_empty(), "{:?}", c.errors());
}

#[test]
fn instant_commands_call_no_model() {
    let mut c = client("drive", &["done\n"], json!({}));
    c.say("baja la página");
    c.say("scroll down");
    c.frame();
    c.finish();
    assert!(c.lines()[0].starts_with("scroll "), "{:?}", c.lines());
    assert!(c.asked().is_empty());
    assert_eq!(c.state(), "done");
    c.say("click");
    c.finish();
    assert!(c.errors()[0].starts_with("instant: Point at"), "{:?}", c.errors());
}

fn button(n: i64, title: &str) -> Value {
    json!({"n": n, "role": "button", "title": title, "x": n * 40, "y": 10, "w": 30, "h": 20})
}

#[test]
fn a_named_control_is_pressed_without_a_model() {
    let mut c = client("background", &["done \"model\"\n"], json!({"target_app": "Notes"}));
    c.table(json!([
        button(1, "Guardar"),
        button(2, "Copiar"),
        button(3, "Enviar"),
        button(4, "Copiar")
    ]));
    c.say("Pulsa el botón Guardar");
    c.finish();
    assert_eq!(c.lines(), ["press #1"]);
    assert_eq!(
        c.events("computer.commands")[0]["cmds"][0]["element"],
        json!({"table": "t1", "n": 1})
    );
    assert!(c.asked().is_empty());
    // Sending asks, whoever wrote the line.
    c.table(json!([button(3, "Enviar")]));
    c.approve = false;
    c.say("haz clic en Enviar");
    c.finish();
    assert_eq!(c.events("confirm.request").len(), 1, "{:#?}", c.seen);
    assert_eq!(c.lines().len(), 1);
    // Two of that name: the model decides.
    c.table(json!([button(2, "Copiar"), button(4, "Copiar")]));
    c.say("pulsa Copiar");
    c.finish();
    assert_eq!(c.asked().len(), 1);
}

#[test]
fn typing_into_a_clicked_field_does_not_ask() {
    let script = "click 60 20\ntype \"hello from here\"\ndone \"typed\"\n";
    let mut c = client("background", &[script], json!({"target_app": "Notes"}));
    c.table(json!([{"n": 1, "role": "field", "title": "Message", "x": 40, "y": 10, "w": 90, "h": 30}]));
    c.say("write it");
    c.finish();
    let reasons: Vec<&Value> = c
        .events("computer.safety.finished")
        .iter()
        .map(|d| &d["reason"])
        .collect();
    assert!(c.events("confirm.request").is_empty(), "{reasons:?}");
    assert_eq!(c.state(), "done");
}

#[test]
fn a_card_number_asks_first() {
    let script = "click 10 10\ntype \"4111 1111 1111 1111\"\ndone \"typed\"\n";
    let mut c = client("drive", &[script], json!({}));
    c.say("fill the form");
    c.finish();
    let reasons: Vec<&Value> = c
        .events("computer.safety.finished")
        .iter()
        .map(|d| &d["reason"])
        .collect();
    assert!(reasons.contains(&&json!("types a payment card number")), "{reasons:?}");
    assert_eq!(c.events("confirm.request").len(), 1);
}

#[test]
fn guide_mode_never_acts() {
    let script = "point 50 50 \"here\"\nclick 50 50\nsay \"press it\"\n";
    let mut c = client("guide", &[script], json!({}));
    c.say("how do I save?");
    c.finish();
    assert!(!c.lines().iter().any(|l| l.starts_with("click")), "{:?}", c.lines());
    assert_eq!(c.state(), "done");
}

#[test]
fn a_client_refusal_lets_the_model_try_again() {
    let mut c = client(
        "background",
        &["click 10 10\n", "say \"cannot\"\ndone \"told them\"\n"],
        json!({"target_app": "Notes"}),
    );
    c.fail = Some("element_disabled");
    c.say("press it somehow");
    c.finish();
    let asked = c.asked();
    assert_eq!(asked.len(), 2);
    assert!(asked[1].contains("disabled right now"), "{}", asked[1]);
    assert_eq!(c.state(), "done");
}

#[test]
fn done_without_any_effect_is_not_done() {
    let planner = Fake::new(&["click 10 10\ndone \"did it\"\n"]);
    let mut c = client_with("drive", planner, &[("step_done", 0.4)], json!({}));
    c.reacts = false;
    c.say("press the thing");
    c.finish();
    assert_eq!(c.state(), "stopped");
    assert!(c.asked().len() > 1);
    assert!(
        c.asked()[1].contains("No visible screen change after click 10 10"),
        "{}",
        c.asked()[1]
    );
    // The third identical attempt never runs.
    assert_eq!(c.lines().iter().filter(|l| l.starts_with("click")).count(), 2);
    assert!(c.errors()[0].starts_with("stuck: "), "{:?}", c.errors());
}

#[test]
fn only_the_owner_gets_drive() {
    let mut host = Host::new(Arc::new(NoHttp));
    host.lock = None;
    let make = |data: Value| {
        let s = Session::new(Config::default(), host.clone(), Box::new(|_| {}));
        s.create(&event("session.create", data), Some(TOKEN))
    };
    let drive = json!({"mode": "drive", "modes": ["drive"], "drive_consent": true});
    assert!(make(drive.clone()).is_err());
    let mut wrong = drive.clone();
    wrong["owner_token"] = "x".repeat(32).into();
    assert!(make(wrong).is_err());
    let mut owner = drive;
    owner["owner_token"] = TOKEN.into();
    assert!(make(owner).is_ok());
    assert!(make(json!({"mode": "dry-run"})).is_err());
}

#[test]
fn a_missing_key_says_which_one() {
    let mut host = Host::new(Arc::new(NoHttp));
    host.lock = None;
    host.decider = Some(Arc::new(FakeDecider::default()));
    let mut cfg = Config::default();
    cfg.key_envs
        .insert("openrouter".into(), vec!["FREEFALL_TEST_NO_SUCH".into()]);
    let s = Session::new(cfg, host, Box::new(|_| {}));
    s.create(&event("session.create", json!({"mode": "dry-run", "modes": []})), None)
        .unwrap();
    let f = s
        .receive(&event("input.text.append", json!({"text": "plan a trip"})))
        .unwrap_err();
    assert_eq!(f.code, "missing_key");
    assert!(f.message.starts_with("No key for OpenRouter."), "{}", f.message);
    assert_eq!(s.receive("{}").unwrap_err().code, "bad_event");
}
