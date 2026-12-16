//! A pretend phone app against the real library: it answers HTTP requests
//! with a scripted model, does what `act` says and confirms when asked.

use std::time::{Duration, Instant};

use freefall_mobile::Phone;
use serde_json::{Value, json};

const FRAME: &[u8] = include_bytes!("../../core/fixtures/frame.jpg");

struct App {
    phone: Phone,
    replies: Vec<&'static str>,
    approve: bool,
    screen: u32,
    seen: Vec<Value>,
}

fn app(mode: &str, acts: bool, replies: &[&'static str]) -> App {
    let settings = json!({
        "data_dir": std::env::temp_dir().join("freefall-mobile-test"),
        "provider": "openrouter:test/model", "decider": "local",
        "keys": {"openrouter": "sk-or-test-0123456789"}, "mode": mode, "acts": acts,
    });
    let mut a = App {
        phone: Phone::new(&settings.to_string()).unwrap(),
        replies: replies.to_vec(),
        approve: true,
        screen: 0,
        seen: vec![],
    };
    a.frame();
    a
}

impl App {
    /// The same picture with another comment at its end: new bytes.
    fn frame(&mut self) {
        self.screen += 1;
        let mut jpeg = FRAME.to_vec();
        let note = self.screen.to_be_bytes();
        jpeg.splice(2..2, [&[0xff, 0xfe, 0, 6][..], &note].concat());
        let row = |n: i64, title: &str, y: i64| json!({"n": n, "role": "button", "title": title, "x": 100, "y": y, "w": 200, "h": 80});
        let about = json!({
            "app": "Notes",
            "table": format!("t{}", self.screen),
            "elements": [
                row(1, "Guardar", 100),
                row(2, "Enviar", 300),
                {"n": 3, "role": "field", "title": "PIN", "value": "1234", "password": true,
                 "x": 1, "y": 500, "w": 9, "h": 9},
            ],
        });
        self.phone.frame(&jpeg, &about.to_string()).unwrap();
    }

    fn send(&self, v: Value) {
        self.phone.send(&v.to_string()).unwrap();
    }

    fn ask(&mut self, text: &str) {
        self.send(json!({"op": "say", "text": text}));
        let end = Instant::now() + Duration::from_secs(20);
        loop {
            while let Some(t) = self.phone.next(Duration::from_millis(20)) {
                self.handle(serde_json::from_str(&t).unwrap());
            }
            if self.phone.idle() {
                return;
            }
            assert!(Instant::now() < end, "the task did not end: {:#?}", self.seen);
        }
    }

    fn handle(&mut self, v: Value) {
        let id = v["id"].clone();
        match v["op"].as_str().unwrap() {
            "http" => {
                let reply = self.replies.remove(0);
                self.send(json!({"op": "http", "id": id, "status": 200, "type": "text/event-stream"}));
                for part in [reply.split_at(reply.len() / 2).0, reply.split_at(reply.len() / 2).1] {
                    let chunk = json!({"choices": [{"delta": {"content": part}}]});
                    self.send(json!({"op": "http", "id": id, "data": format!("data: {chunk}\n\n")}));
                }
                self.send(json!({"op": "http", "id": id, "data": "data: [DONE]\n\n", "end": true}));
            }
            "act" => {
                self.frame();
                self.send(json!({"op": "done", "id": id, "ok": true}));
            }
            "confirm" => self.send(json!({"op": "answer", "id": id, "approved": self.approve})),
            _ => {}
        }
        self.seen.push(v);
    }

    fn all(&self, op: &str) -> Vec<&Value> {
        self.seen.iter().filter(|v| v["op"] == op).collect()
    }

    fn did(&self) -> Vec<&str> {
        self.all("act").iter().map(|v| v["do"].as_str().unwrap()).collect()
    }
}

#[test]
fn a_task_with_the_apps_own_networking() {
    let script = "open \"Notes\"\nclick 640 400\ntype \"hola\"\ndone \"written\"\n";
    let mut a = app("drive", true, &[script, "done \"written\"\n"]);
    a.ask("write hola in my notes");
    assert_eq!(a.did(), ["open", "tap", "type"], "{:#?}", a.seen);
    let on: Vec<bool> = a.all("working").iter().map(|v| v["on"] == true).collect();
    assert_eq!((on[0], on[1], on.last()), (false, true, Some(&false)), "{on:?}");
    let http = a.all("http")[0];
    assert_eq!(http["url"], "https://openrouter.ai/api/v1/chat/completions");
    let body = http["body"].as_str().unwrap();
    assert!(body.contains("operates a phone"), "the phone's own prompt");
    assert!(body.contains("Guardar") && !body.contains("1234"), "no password field");
    assert!(a.all("error").iter().all(|e| !e.to_string().contains("sk-or")));
}

#[test]
fn a_named_button_is_pressed_and_sending_asks() {
    let mut a = app("drive", true, &[]);
    a.ask("pulsa Guardar");
    assert_eq!((a.did(), a.all("act")[0]["n"].clone()), (vec!["press"], json!(1)));
    assert!(a.all("http").is_empty() && a.all("confirm").is_empty());
    a.approve = false;
    a.ask("pulsa Enviar");
    assert_eq!((a.did().len(), a.all("confirm").len()), (1, 1), "{:#?}", a.seen);
}

#[test]
fn guide_points_and_never_acts() {
    let script = "point 320 200 \"here\"\nclick 320 200\nsay \"tap it\"\n";
    let mut a = app("guide", false, &[script]);
    a.ask("how do I save?");
    assert!(a.did().is_empty());
    let mark = a.all("draw")[0];
    assert_eq!((&mark["verb"], &mark["label"]), (&json!("point"), &json!("here")));
    assert!(mark["x"].as_f64().unwrap() > 0.2 && mark["x"].as_f64().unwrap() < 0.3);
    // An app that says it cannot act never gets Drive.
    let drive = json!({"data_dir": "/x", "provider": "fake:demo", "mode": "drive", "acts": false});
    assert!(Phone::new(&drive.to_string()).is_err());
}
