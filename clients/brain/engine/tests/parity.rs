//! The pure parts of the brain give the Python brain's answers. The inputs
//! and answers are written by `python clients/scripts/gen_brain_data.py`.

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use freefall_brain::config::Config;
use freefall_brain::decide::{Decider, Fake};
use freefall_brain::frame::Frame;
use freefall_brain::gate::{Element, Gate, Landing, fast_name_ok, plain_line};
use freefall_brain::http::{Http, NoHttp};
use freefall_brain::prompt::{Context, PromptOptions, build_context, plain_note, system_prompt};
use freefall_brain::providers::{self, Delta, Message};
use freefall_brain::stream_guard::StreamGuard;
use freefall_brain::{instant, phrases, redact, risk, text};
use freefall_gate::{Action, Platform};
use freefall_lines::commands::{Command, Elements, Parsed, parse_line};
use serde_json::{Value, json};

fn fixture() -> &'static Value {
    static F: OnceLock<Value> = OnceLock::new();
    F.get_or_init(|| serde_json::from_str(include_str!("engine_parity.json")).unwrap())
}

fn rows(v: &Value) -> &[Value] {
    v.as_array().unwrap()
}

fn s(v: &Value) -> &str {
    v.as_str().unwrap()
}

fn strings(v: &Value) -> Vec<String> {
    rows(v).iter().map(|x| s(x).to_string()).collect()
}

/// Every difference at once, so a change is easy to read.
fn same(got: impl IntoIterator<Item = (String, Value, Value)>) {
    let mut n = 0;
    let bad: Vec<String> = got
        .into_iter()
        .inspect(|_| n += 1)
        .filter(|(_, g, w)| g != w)
        .map(|(what, g, w)| format!("{what}\n   rust {g}\n python {w}"))
        .collect();
    assert!(n > 0);
    let shown = bad.iter().take(15).cloned().collect::<Vec<_>>().join("\n");
    assert!(bad.is_empty(), "{} of {n} differ:\n{shown}", bad.len());
}

#[test]
fn risk_words_stop_words_and_field_names() {
    same(rows(&fixture()["risk"]).iter().map(|row| {
        let t = s(&row[0]);
        let got = json!([
            t,
            text::readings(t),
            risk::risky(t),
            risk::risk_level(t, 5),
            risk::imperative(t),
            risk::backs_out(t),
            fast_name_ok(t),
            plain_line(t),
            phrases::is_stop(t),
        ]);
        let mut want = row.clone();
        want[3] = json!(row[3].as_f64().unwrap());
        (format!("{t:?}"), got, want)
    }));
}

#[test]
fn instant_commands() {
    same(rows(&fixture()["instant"]).iter().map(|row| {
        let platform = Platform::parse(s(&row[1])).unwrap();
        let last = row[3]
            .as_array()
            .map(|l| (l[0].as_f64().unwrap(), l[1].as_i64().unwrap(), l[2].as_i64().unwrap()));
        let found = instant::find(s(&row[0]), last, 100.0, platform, row[2].as_str());
        let got = found.map(|i| {
            [None, Some((10, 20))].map(|p| match instant::plan(&i, 1280, 721, p) {
                Ok(lines) => json!(lines),
                Err(e) => json!(e),
            })
        });
        (format!("{} {} {}", row[0], row[1], row[2]), json!(got), row[4].clone())
    }));
}

fn crc32(data: &[u8]) -> u32 {
    !data.iter().fold(!0u32, |crc, b| {
        (0..8).fold(crc ^ u32::from(*b), |c, _| {
            (c >> 1) ^ (0xedb8_8320 & (c & 1).wrapping_neg())
        })
    })
}

#[test]
fn prompts_contexts_and_notes() {
    let f = &fixture()["prompts"];
    same(rows(&f[0]).iter().map(|row| {
        let bit = |i: usize| row[3][i].as_bool().unwrap();
        let o = PromptOptions {
            phone: false,
            norm1000: row[1] == "norm1000",
            language: s(&row[2]).into(),
            elements: bit(0),
            guide: bit(1),
            app_client: bit(2),
            draw: bit(3),
            draw_visible: bit(4),
        };
        let p = system_prompt(Platform::parse(s(&row[0])).unwrap(), &o);
        let got = json!([p.chars().count(), crc32(p.as_bytes())]);
        (format!("{o:?}"), got, json!([row[4], row[5]]))
    }));
    let frame = Frame {
        width: 1280,
        height: 720,
        t: 3.25,
        ..Frame::default()
    };
    same(rows(&f[1]).iter().map(|row| {
        let a = &row[0];
        let list = |k: &str| a.get(k).filter(|v| !v.is_null()).map(strings).unwrap_or_default();
        let flag = |k: &str| a.get(k).and_then(Value::as_bool).unwrap_or(false);
        let (confirmed, feedback, notes, transcript) =
            (list("confirmed"), list("feedback"), list("notes"), list("transcript"));
        let c = Context {
            task: s(&a["task"]),
            turn: 2,
            max_turns: 6,
            held: s(&a["held"]).into(),
            confirmed: &confirmed,
            feedback: &feedback,
            notes: &notes,
            transcript: &transcript,
            tasks_summary: a.get("tasks_summary").map(s).unwrap_or("").into(),
            cursor_px: a
                .get("cursor_px")
                .map(|p| (p[0].as_i64().unwrap(), p[1].as_i64().unwrap())),
            hints: list("hints"),
            dry_run: flag("dry_run"),
            norm1000: a.get("space").is_some_and(|v| v == "norm1000"),
            elements: list("elements"),
            elements_truncated: flag("elements_truncated"),
            guide: flag("guide"),
            app_notes: a.get("app_notes").map(|n| (s(&n[0]).into(), strings(&n[1]))),
        };
        (a.to_string(), json!(build_context(&c, &frame)), row[1].clone())
    }));
    same(
        rows(&f[2])
            .iter()
            .map(|row| (row[0].to_string(), json!(plain_note(s(&row[0]))), row[1].clone())),
    );
}

#[test]
fn credentials_are_scrubbed_the_same_way() {
    same(rows(&fixture()["redact"]).iter().map(|row| {
        let t = s(&row[0]);
        let got = json!([redact::redact(t), redact::redact_provider_text(t), redact::cut_urls(t)]);
        (format!("{t:?}"), got, json!([row[1], row[2], row[3]]))
    }));
}

#[test]
fn streams_run_each_line_once() {
    same(rows(&fixture()["stream"]).iter().enumerate().map(|(i, row)| {
        let mut g = StreamGuard::default();
        let emitted: Vec<String> = rows(&row[0])
            .iter()
            .map(|c| {
                g.feed(&Delta {
                    text: s(&c[0]).into(),
                    at: c[1].as_i64().map(|o| (o, c[2].as_u64().unwrap() as u32)),
                })
            })
            .collect();
        let got = json!([emitted, g.diverged, g.missing(), g.repeats, g.reordered, g.restarts]);
        (format!("stream {i}"), got, json!(rows(row)[1..]))
    }));
}

fn elements() -> HashMap<i64, Element> {
    rows(&fixture()["elements"])
        .iter()
        .map(|e| (e["n"].as_i64().unwrap(), e.as_object().unwrap().clone()))
        .collect()
}

fn command(line: &str) -> Command {
    let table = Elements {
        table: json!("t"),
        items: elements().into_iter().map(|(n, e)| (n, Value::Object(e))).collect(),
    };
    match parse_line(line, Some(640), Some(480), 0, Some(&table), false) {
        Some(Parsed::Command(c)) => c,
        other => panic!("{line}: {other:?}"),
    }
}

fn gate(platform: &str, risk: Option<f64>) -> Gate {
    let decider = risk.map(|r| {
        Arc::new(Fake {
            answers: HashMap::from([("risk".to_string(), r)]),
            ..Fake::default()
        }) as Arc<dyn Decider>
    });
    Gate::new(Platform::parse(platform).unwrap(), decider)
}

fn action(a: Action) -> &'static str {
    match a {
        Action::Allow => "allow",
        Action::Confirm => "confirm",
        Action::Deny => "deny",
    }
}

#[test]
fn gate_verdicts() {
    let by_n = elements();
    let work = rows(&fixture()["gate"]);
    let one = |row: &Value| {
        let mut g = gate(s(&row[1]), row[2].as_f64());
        g.confirmations = row[4].as_bool().unwrap();
        let cmd = command(s(&row[0]));
        let at = Landing {
            targets: row[3].as_i64().map(|n| by_n[&n].clone()).into_iter().collect(),
            held: vec![],
        };
        let v = g.assess(&cmd, None, "Task: reply to Bob\nRecent: ", &at, true);
        let v = g.ordered_verdict(&cmd, v);
        let got = json!([action(v.action), v.reason, v.risk, v.backend, v.fast]);
        let mut want = row[5].clone();
        if want[2].is_number() {
            want[2] = json!(want[2].as_f64());
        }
        (json!(rows(row)[..5]).to_string(), got, want)
    };
    // Each scored verdict asks the decider on a thread of its own.
    let parts: Vec<_> = std::thread::scope(|scope| {
        let chunks: Vec<_> = work
            .chunks(work.len().div_ceil(8))
            .map(|c| scope.spawn(move || c.iter().map(one).collect::<Vec<_>>()))
            .collect();
        chunks.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    same(parts);
}

#[test]
fn gate_sequences_track_the_typed_line_and_held_keys() {
    same(rows(&fixture()["sequences"]).iter().map(|row| {
        let mut g = gate(s(&row[3]), Some(0.0));
        g.confirmations = row[2].as_bool().unwrap();
        let live = row[1].as_bool().unwrap();
        let got: Vec<Value> = rows(&row[0])
            .iter()
            .map(|line| {
                let cmd = command(s(line));
                let v = g.assess(&cmd, None, "", &Landing::default(), true);
                let mut v = g.ordered_verdict(&cmd, v);
                if v.action == Action::Confirm && live {
                    v = Gate::settled(v, false); // nobody to ask
                }
                if v.action != Action::Deny {
                    g.note_ran(&cmd);
                }
                let held: Vec<&String> = g.rules.held.iter().collect();
                json!([
                    action(v.action),
                    v.reason,
                    g.line.text.chars().count(),
                    g.line.overflow,
                    held
                ])
            })
            .collect();
        (json!(rows(row)[..4]).to_string(), json!(got), row[4].clone())
    }));
}

/// Numbers compare by value: Python writes 600, a Rust u32 is 600 too.
#[test]
fn request_payloads() {
    let f = &fixture()["payloads"];
    let messages = [Message::system("S"), Message::user("U")];
    let images = [Frame {
        jpeg: Arc::new(b"\xff\xd8abc".to_vec()),
        ..Frame::default()
    }];
    let thinking = providers::gemini_thinking("gemini-3.1-flash-lite");
    let mut got = vec![
        (
            "anthropic".to_string(),
            providers::anthropic_payload("m", &messages, &images, 600),
            f["anthropic"].clone(),
        ),
        (
            "openai".to_string(),
            providers::openai_input(&messages, &images),
            f["openai"].clone(),
        ),
        (
            "gemini".to_string(),
            providers::gemini_payload(&messages, &images, 600, thinking),
            f["gemini"].clone(),
        ),
    ];
    for (model, want) in f["thinking"].as_object().unwrap() {
        got.push((model.clone(), json!(providers::gemini_thinking(model)), want.clone()));
    }
    let http: Arc<dyn Http> = Arc::new(NoHttp);
    for (vendor, model) in [
        ("openrouter", "google/gemini-x"),
        ("deepseek", "deepseek-flash"),
        ("ollama", "qwen3-vl:8b"),
        ("vllm", "m"),
    ] {
        let p = providers::chat(model, vendor, &Config::default(), &http).unwrap();
        let space = providers::Provider::space(&p);
        let spec = format!("{vendor}:{model}");
        let want = f[&spec].clone();
        got.push((spec, json!([p.payload(&messages, &images, 600), space]), want));
    }
    same(got);
}
