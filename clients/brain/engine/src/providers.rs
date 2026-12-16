//! The models that plan: every vendor streams text, and the brain runs each
//! command line as soon as it is complete. Ports of `freefall/providers/`.

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use freefall_pycompat::re::PyRe;
use freefall_pycompat::text::prefix;
use serde_json::{Value, json};

use crate::config::{Config, Think, split_spec};
use crate::frame::Frame;
use crate::http::{Http, safe_error_text, sse};
use crate::prompt::{NORM1000, PIXELS};
use crate::redact::{redact, redact_provider_text};
use crate::url;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    System,
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub role: Role,
    pub content: String,
}

impl Message {
    pub fn system(text: &str) -> Message {
        Message {
            role: Role::System,
            content: text.into(),
        }
    }
    pub fn user(text: &str) -> Message {
        Message {
            role: Role::User,
            content: text.into(),
        }
    }
}

/// Streamed text. `at` is its position in the reply (in characters) and the
/// attempt it belongs to, from a transport that can repeat itself.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Delta {
    pub text: String,
    pub at: Option<(i64, u32)>,
}

pub enum Part {
    /// The reply started: the time before this is transport.
    Headers,
    Text(Delta),
}

/// Gets each part as it arrives; false stops the stream.
pub type Sink<'a> = &'a mut dyn FnMut(Part) -> bool;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Usage {
    pub input: Option<i64>,
    pub output: Option<i64>,
}

pub trait Provider: Send + Sync {
    fn name(&self) -> String;
    /// How the model writes X Y: "pixels" or "norm1000".
    fn space(&self) -> &'static str {
        PIXELS
    }
    fn stream(&self, messages: &[Message], images: &[Frame], max_tokens: u32, sink: Sink) -> Result<Usage, String>;
}

fn model_space(model: &str) -> &'static str {
    let model = model.to_lowercase();
    // Qwen3-VL uses relative coordinates. Qwen2.5-VL uses pixels.
    let name = model.rsplit('/').next().unwrap_or("");
    let qwen = name
        .strip_prefix("qwen3-vl")
        .is_some_and(|r| r.is_empty() || r.starts_with([':', '-']));
    if qwen || model.contains("gemini") {
        NORM1000
    } else {
        PIXELS
    }
}

fn text(s: &str) -> Part {
    Part::Text(Delta {
        text: s.into(),
        at: None,
    })
}

fn role(r: Role) -> &'static str {
    match r {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

/// The text of the system messages, and the others.
fn split_system(messages: &[Message]) -> (String, Vec<&Message>) {
    let (sys, rest): (Vec<_>, Vec<_>) = messages.iter().partition(|m| m.role == Role::System);
    let sys: Vec<&str> = sys.iter().map(|m| m.content.as_str()).collect();
    (sys.join("\n\n"), rest)
}

// ---------------------------------------------------------------- chat completions

#[derive(Debug, Clone, Copy, PartialEq)]
enum Flavor {
    Plain,
    /// Thinking off: an Ollama model would think for seconds first.
    OllamaNoThink,
    OpenRouter,
    DeepSeek,
    Vercel,
}

/// OpenAI Chat Completions: Ollama, LM Studio, vLLM, OpenRouter, DeepSeek,
/// the Vercel gateway and any compatible server.
pub struct Chat {
    vendor: String,
    model: String,
    key: Option<String>,
    base_url: String,
    flavor: Flavor,
    effort: String,
    http: Arc<dyn Http>,
}

impl Chat {
    pub fn payload(&self, messages: &[Message], images: &[Frame], max_tokens: u32) -> Value {
        let mut out: Vec<Value> = messages
            .iter()
            .map(|m| json!({"role": role(m.role), "content": m.content}))
            .collect();
        if !images.is_empty() {
            if messages.last().is_none_or(|m| m.role != Role::User) {
                out.push(json!({"role": "user", "content": ""}));
            }
            let last = out.last_mut().unwrap();
            let mut parts: Vec<Value> = images
                .iter()
                .map(|f| json!({"type": "image_url", "image_url": {"url": f.data_url()}}))
                .collect();
            if last["content"] != "" {
                parts.push(json!({"type": "text", "text": last["content"]}));
            }
            last["content"] = json!(parts);
        }
        let mut p = json!({
            "model": self.model, "messages": out, "stream": true, "max_tokens": max_tokens,
            "temperature": 0.2, "stream_options": {"include_usage": true},
        });
        match self.flavor {
            Flavor::OllamaNoThink => {
                p["reasoning_effort"] = json!("none");
                p["think"] = json!(false);
            }
            Flavor::OpenRouter => {
                p["reasoning"] = json!({"enabled": false});
                p["usage"] = json!({"include": true});
            }
            Flavor::DeepSeek => p["thinking"] = json!({"type": "disabled"}),
            Flavor::Plain if !self.effort.is_empty() => p["reasoning_effort"] = json!(self.effort),
            _ => {}
        }
        p
    }
}

impl Provider for Chat {
    fn name(&self) -> String {
        format!("{}:{}", self.vendor, self.model)
    }

    fn space(&self) -> &'static str {
        match self.flavor {
            Flavor::DeepSeek => NORM1000,
            _ => model_space(&self.model),
        }
    }

    fn stream(&self, messages: &[Message], images: &[Frame], max_tokens: u32, sink: Sink) -> Result<Usage, String> {
        let mut headers = vec![];
        match (&self.key, self.flavor) {
            (Some(k), _) => headers.push(("authorization".into(), format!("Bearer {k}"))),
            (None, Flavor::OpenRouter) => return Err("no OpenRouter API key (set OPENROUTER_API_KEY)".into()),
            (None, Flavor::DeepSeek) => return Err("no DeepSeek API key (set DEEPSEEK_API_KEY)".into()),
            (None, Flavor::Vercel) => return Err("no Vercel AI Gateway key (set AI_GATEWAY_API_KEY)".into()),
            _ => {}
        }
        if self.flavor == Flavor::OpenRouter {
            headers.push(("x-title".into(), "Freefall".into()));
        }
        let mut usage = Usage::default();
        let sink = RefCell::new(sink);
        sse(
            &*self.http,
            &format!("{}/chat/completions", self.base_url),
            headers,
            &self.payload(messages, images, max_tokens),
            &mut || {
                (sink.borrow_mut())(Part::Headers);
            },
            &mut |ev| {
                if let Some(err) = ev.get("error").filter(|e| !e.is_null()) {
                    let msg = err
                        .get("message")
                        .and_then(Value::as_str)
                        .or(err.as_str())
                        .unwrap_or("");
                    let msg = redact_provider_text(msg);
                    return Err(format!("{} error: {}", self.vendor, prefix(&msg, 200)));
                }
                if let Some(u) = ev.get("usage").filter(|u| u.is_object()) {
                    usage.input = u["prompt_tokens"].as_i64();
                    usage.output = u["completion_tokens"].as_i64();
                }
                for choice in ev["choices"].as_array().into_iter().flatten() {
                    let t = choice["delta"]["content"].as_str().unwrap_or("");
                    if !t.is_empty() && !(sink.borrow_mut())(text(t)) {
                        return Ok(false);
                    }
                }
                Ok(true)
            },
        )?;
        Ok(usage)
    }
}

// ---------------------------------------------------------------- anthropic

pub struct Anthropic {
    model: String,
    key: Option<String>,
    base_url: String,
    http: Arc<dyn Http>,
}

pub fn anthropic_payload(model: &str, messages: &[Message], images: &[Frame], max_tokens: u32) -> Value {
    let (system, rest) = split_system(messages);
    let mut convo: Vec<(&str, Vec<Value>)> = rest
        .iter()
        .map(|m| (role(m.role), vec![json!({"type": "text", "text": m.content})]))
        .collect();
    if !images.is_empty() {
        if convo.last().is_none_or(|m| m.0 != "user") {
            convo.push(("user", vec![]));
        }
        // Images before the text of the last user turn, as Anthropic recommends.
        let image = |f: &Frame| json!({"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": f.b64()}});
        convo.last_mut().unwrap().1.splice(0..0, images.iter().map(image));
    }
    let convo: Vec<Value> = convo.iter().map(|(r, c)| json!({"role": r, "content": c})).collect();
    let mut p = json!({"model": model, "max_tokens": max_tokens, "messages": convo, "stream": true});
    if !system.is_empty() {
        p["system"] = json!(system);
    }
    p
}

impl Provider for Anthropic {
    fn name(&self) -> String {
        format!("anthropic:{}", self.model)
    }

    fn stream(&self, messages: &[Message], images: &[Frame], max_tokens: u32, sink: Sink) -> Result<Usage, String> {
        let key = self.key.clone().ok_or("no Anthropic API key (set ANTHROPIC_API_KEY)")?;
        let headers = vec![
            ("x-api-key".to_string(), key),
            ("anthropic-version".to_string(), "2023-06-01".to_string()),
        ];
        let mut usage = Usage::default();
        let mut finished = false;
        let sink = RefCell::new(sink);
        sse(
            &*self.http,
            &format!("{}/messages", self.base_url),
            headers,
            &anthropic_payload(&self.model, messages, images, max_tokens),
            &mut || {
                (sink.borrow_mut())(Part::Headers);
            },
            &mut |ev| {
                match ev["type"].as_str().unwrap_or("") {
                    "content_block_delta" if ev["delta"]["type"] == "text_delta" => {
                        let t = ev["delta"]["text"]
                            .as_str()
                            .ok_or("Anthropic sent an invalid content block delta")?;
                        if !t.is_empty() && !(sink.borrow_mut())(text(t)) {
                            finished = true;
                            return Ok(false);
                        }
                    }
                    "message_start" => usage.input = ev["message"]["usage"]["input_tokens"].as_i64(),
                    "message_delta" => usage.output = ev["usage"]["output_tokens"].as_i64(),
                    "error" => {
                        let kind = ev["error"]["type"].as_str().unwrap_or("unknown");
                        return Err(format!("Anthropic error: {}", redact(kind)));
                    }
                    "message_stop" => {
                        finished = true;
                        return Ok(false);
                    }
                    _ => {}
                }
                Ok(true)
            },
        )?;
        if finished {
            Ok(usage)
        } else {
            Err("Anthropic stream ended before message_stop".into())
        }
    }
}

// ---------------------------------------------------------------- gemini

pub struct Gemini {
    model: String,
    key: Option<String>,
    base_url: String,
    http: Arc<dyn Http>,
    thinking_refused: AtomicBool,
}

/// The lowest-latency thinking setting each Gemini model accepts.
pub fn gemini_thinking(model: &str) -> Option<Value> {
    static R: OnceLock<PyRe> = OnceLock::new();
    let re = R.get_or_init(|| PyRe::plain(r"gemini-([0-9]+)(?:\.([0-9]+))?"));
    let m = re.search(model);
    let num = |i: usize| m.as_ref()?.get(i)?.as_str().parse::<u32>().ok();
    let (major, minor) = (num(1).unwrap_or(2), num(2).unwrap_or(0));
    let other = ["live", "image", "tts", "embedding", "decision"];
    if major >= 4 {
        let plans = !other.iter().any(|t| model.contains(t));
        return plans.then(|| json!({"thinkingLevel": "low"}));
    }
    if !model.contains("flash") {
        return None;
    }
    Some(match (major, minor) {
        (..=2, _) => json!({"thinkingBudget": 0}),
        (_, 8..) => json!({"thinkingLevel": "low"}),
        _ => json!({"thinkingLevel": "minimal"}),
    })
}

pub fn gemini_payload(messages: &[Message], images: &[Frame], max_tokens: u32, thinking: Option<Value>) -> Value {
    let (system, rest) = split_system(messages);
    let mut contents: Vec<(&str, Vec<Value>)> = rest
        .iter()
        .map(|m| {
            let r = if m.role == Role::Assistant { "model" } else { "user" };
            (r, vec![json!({"text": m.content})])
        })
        .collect();
    if !images.is_empty() {
        if contents.last().is_none_or(|c| c.0 != "user") {
            contents.push(("user", vec![]));
        }
        let image = |f: &Frame| json!({"inline_data": {"mime_type": "image/jpeg", "data": f.b64()}});
        contents.last_mut().unwrap().1.splice(0..0, images.iter().map(image));
    }
    let contents: Vec<Value> = contents.iter().map(|(r, p)| json!({"role": r, "parts": p})).collect();
    let mut p = json!({
        "contents": contents, "generationConfig": {"maxOutputTokens": max_tokens, "temperature": 0.2},
    });
    if let Some(t) = thinking {
        p["generationConfig"]["thinkingConfig"] = t;
    }
    if !system.is_empty() {
        p["systemInstruction"] = json!({"parts": [{"text": system}]});
    }
    p
}

impl Provider for Gemini {
    fn name(&self) -> String {
        format!("gemini:{}", self.model)
    }

    fn space(&self) -> &'static str {
        NORM1000
    }

    fn stream(&self, messages: &[Message], images: &[Frame], max_tokens: u32, sink: Sink) -> Result<Usage, String> {
        let key = self.key.clone().ok_or("no Gemini API key (set GEMINI_API_KEY)")?;
        let url = format!("{}/models/{}:streamGenerateContent?alt=sse", self.base_url, self.model);
        let refused = self.thinking_refused.load(Relaxed);
        let thinking = if refused { None } else { gemini_thinking(&self.model) };
        let mut payload = gemini_payload(messages, images, max_tokens, thinking);
        let sink = RefCell::new(sink);
        let mut retried = false;
        loop {
            let mut usage = Usage::default();
            let (mut any, mut words) = (false, false);
            let r = sse(
                &*self.http,
                &url,
                vec![("x-goog-api-key".into(), key.clone())],
                &payload,
                &mut || {
                    (sink.borrow_mut())(Part::Headers);
                },
                &mut |ev| {
                    if let Some(err) = ev.get("error") {
                        let status = err["status"].as_str().unwrap_or("unknown");
                        let why = redact_provider_text(err["message"].as_str().unwrap_or(""));
                        let why = if why.is_empty() {
                            why
                        } else {
                            format!(": {}", prefix(&why, 200))
                        };
                        return Err(format!("Gemini error: {}{why}", redact(status)));
                    }
                    let u = &ev["usageMetadata"];
                    if u.is_object() {
                        usage.input = u["promptTokenCount"].as_i64();
                        usage.output = u["candidatesTokenCount"].as_i64();
                    }
                    for cand in ev["candidates"].as_array().into_iter().flatten() {
                        for part in cand["content"]["parts"].as_array().into_iter().flatten() {
                            let t = part["text"].as_str().unwrap_or("");
                            if t.is_empty() || part["thought"] == true {
                                continue;
                            }
                            any = true;
                            words |= !t.trim().is_empty();
                            if !(sink.borrow_mut())(text(t)) {
                                return Ok(false);
                            }
                        }
                    }
                    Ok(true)
                },
            );
            match r {
                // A model that refuses the thinking setting gets one retry
                // without it, and is never sent it again.
                Err(e) if !any && !retried && e.starts_with("HTTP 400 from ") => {
                    let settings = payload["generationConfig"].as_object_mut();
                    if settings.and_then(|s| s.remove("thinkingConfig")).is_none() {
                        return Err(e);
                    }
                    retried = true;
                }
                Err(e) => return Err(e),
                Ok(_) => {
                    if retried && words {
                        self.thinking_refused.store(true, Relaxed);
                    }
                    return Ok(usage);
                }
            }
        }
    }
}

// ---------------------------------------------------------------- openai responses

pub struct OpenAiResponses {
    model: String,
    key: Option<String>,
    base_url: String,
    http: Arc<dyn Http>,
}

pub fn openai_image(f: &Frame) -> Value {
    json!({"type": "input_image", "image_url": f.data_url()})
}

pub fn openai_input(messages: &[Message], images: &[Frame]) -> Value {
    let mut items: Vec<Value> = messages
        .iter()
        .map(|m| json!({"role": role(m.role), "content": m.content}))
        .collect();
    if !images.is_empty() {
        if messages.last().is_none_or(|m| m.role != Role::User) {
            items.push(json!({"role": "user", "content": ""}));
        }
        let last = items.last_mut().unwrap();
        let mut parts = vec![];
        if last["content"] != "" {
            parts.push(json!({"type": "input_text", "text": last["content"]}));
        }
        parts.extend(images.iter().map(openai_image));
        last["content"] = json!(parts);
    }
    json!(items)
}

impl Provider for OpenAiResponses {
    fn name(&self) -> String {
        format!("openai:{}", self.model)
    }

    fn stream(&self, messages: &[Message], images: &[Frame], max_tokens: u32, sink: Sink) -> Result<Usage, String> {
        let key = self.key.clone().ok_or("no OpenAI API key (set OPENAI_API_KEY)")?;
        let body = json!({
            "model": self.model, "input": openai_input(messages, images), "stream": true, "store": false,
            "max_output_tokens": max_tokens,
        });
        let mut usage = Usage::default();
        let mut finished = false;
        let sink = RefCell::new(sink);
        let (reply_type, seen) = sse(
            &*self.http,
            &format!("{}/responses", self.base_url),
            vec![("authorization".into(), format!("Bearer {key}"))],
            &body,
            &mut || {
                (sink.borrow_mut())(Part::Headers);
            },
            &mut |ev| {
                let kind = ev["type"].as_str().unwrap_or("");
                match kind {
                    "response.output_text.delta" => {
                        let t = ev["delta"].as_str().unwrap_or("");
                        if !t.is_empty() && !(sink.borrow_mut())(text(t)) {
                            finished = true;
                            return Ok(false);
                        }
                    }
                    "response.completed" => {
                        usage.input = ev["response"]["usage"]["input_tokens"].as_i64();
                        usage.output = ev["response"]["usage"]["output_tokens"].as_i64();
                        finished = true;
                        return Ok(false);
                    }
                    "error" | "response.failed" | "response.incomplete" | "response.refusal.done" => {
                        let r = &ev["response"];
                        let err = [&ev["error"], &r["error"], &r["incomplete_details"]];
                        let why = err.iter().find(|e| e.is_object()).map_or(String::new(), |e| {
                            format!(": {}", safe_error_text(&json!({"error": e}).to_string(), 200))
                        });
                        return Err(format!("OpenAI Responses: {kind}{why}"));
                    }
                    _ => {}
                }
                Ok(true)
            },
        )?;
        if finished {
            return Ok(usage);
        }
        if seen == 0 {
            let kind = reply_type.split(';').next().filter(|k| !k.is_empty());
            let host = url::host_of(&self.base_url);
            return Err(format!(
                "{host} sent no stream events (reply type {})",
                kind.unwrap_or("no content type")
            ));
        }
        Err("Responses stream ended prematurely".into())
    }
}

// ---------------------------------------------------------------- fake

/// Scripted replies for tests, the first-run demo and offline benchmarks.
pub struct Fake {
    pub model: String,
    pub scripts: Vec<String>,
    pub chunk: usize,
    pub delay: Duration,
    pub first_token: Duration,
    calls: AtomicUsize,
    /// What each call was asked (and with how many images), for tests.
    pub asked: Mutex<Vec<(Vec<Message>, usize)>>,
}

impl Fake {
    pub fn new(scripts: &[&str]) -> Fake {
        Fake {
            model: "scripted".into(),
            scripts: scripts.iter().map(|s| s.to_string()).collect(),
            chunk: 7,
            delay: Duration::ZERO,
            first_token: Duration::ZERO,
            calls: AtomicUsize::new(0),
            asked: Mutex::default(),
        }
    }

    fn from_env(model: &str) -> Result<Fake, String> {
        let mut f = Fake::new(&["open \"Safari\"\nwait 500\ndone \"opened Safari (scripted)\"\n"]);
        if !model.is_empty() {
            f.model = model.into();
        }
        if let Ok(path) = std::env::var("FREEFALL_FAKE_SCRIPT_FILE")
            && !path.is_empty()
        {
            let raw = std::fs::read_to_string(&path)
                .map_err(|e| format!("FREEFALL_FAKE_SCRIPT_FILE: cannot read {path} ({e})"))?;
            let raw = raw.replace("\r\n", "\n");
            if !raw.trim().is_empty() {
                f.scripts = raw
                    .split("\n---\n")
                    .map(|p| p.trim_matches('\n').to_string() + "\n")
                    .collect();
            }
        }
        let ms = |name: &str| {
            let v: f64 = std::env::var(name).ok()?.parse().ok()?;
            (v.is_finite() && v > 0.0).then(|| Duration::from_secs_f64(v / 1000.0))
        };
        f.delay = ms("FREEFALL_FAKE_CHUNK_MS").unwrap_or_default();
        f.first_token = ms("FREEFALL_FAKE_TTFT_MS").unwrap_or_default();
        Ok(f)
    }
}

/// The first-run dry run: at 640,360 when that fits, else the centre.
fn demo_script(frame: Option<&Frame>) -> String {
    let (x, y) = match frame {
        Some(f) if f.width <= 640 || f.height <= 360 => (f.width / 2, f.height / 2),
        _ => (640, 360),
    };
    format!(
        "say \"This is a dry run. I plan every click and key, and post nothing.\"\nmove {x} {y}\nclick {x} {y}\n\
         type \"hello from Freefall\"\ndone \"dry run finished, nothing was sent to your apps\"\n"
    )
}

impl Provider for Fake {
    fn name(&self) -> String {
        format!("fake:{}", self.model)
    }

    fn stream(&self, messages: &[Message], images: &[Frame], _: u32, sink: Sink) -> Result<Usage, String> {
        self.asked.lock().unwrap().push((messages.to_vec(), images.len()));
        let call = self.calls.fetch_add(1, Relaxed);
        let reply = if self.model == "demo" {
            demo_script(images.last())
        } else {
            self.scripts[call.min(self.scripts.len() - 1)].clone()
        };
        std::thread::sleep(self.first_token);
        sink(Part::Headers);
        let chars: Vec<char> = reply.chars().collect();
        for piece in chars.chunks(self.chunk) {
            std::thread::sleep(self.delay);
            if !sink(text(&piece.iter().collect::<String>())) {
                break;
            }
        }
        Ok(Usage::default())
    }
}

// ---------------------------------------------------------------- registry

pub const VENDORS: &[&str] = &[
    "anthropic",
    "claude",
    "deepseek",
    "fake",
    "gemini",
    "google",
    "lmstudio",
    "ollama",
    "openai",
    "openai-compatible",
    "openai-responses",
    "openrouter",
    "vercel",
    "vllm",
];
/// In the Python brain only.
const PYTHON_ONLY: &[&str] = &[
    "chatgpt",
    "codex",
    "gemini-computer-use",
    "gemini-live",
    "openai-realtime",
    "realtime",
];

pub fn chat(model: &str, vendor: &str, cfg: &Config, http: &Arc<dyn Http>) -> Result<Chat, String> {
    let base_url = cfg.base_url(vendor)?;
    let own_key = cfg.key_envs.contains_key(vendor) || cfg.host_keys.contains_key(vendor);
    let u = url::split(&base_url);
    let ollama = vendor == "ollama" || u.is_some_and(|u| u.port == Some(11434) && url::is_loopback(&u.host));
    let thinks = match &cfg.ollama_think {
        Think::Off => false,
        Think::On => true,
        Think::Models(m) => m.iter().any(|m| m == model),
    };
    Ok(Chat {
        vendor: vendor.into(),
        model: model.into(),
        key: cfg.api_key(if own_key { vendor } else { "openai-compatible" }),
        base_url,
        flavor: match vendor {
            "openrouter" => Flavor::OpenRouter,
            "deepseek" => Flavor::DeepSeek,
            "vercel" => Flavor::Vercel,
            _ if ollama && !thinks => Flavor::OllamaNoThink,
            _ => Flavor::Plain,
        },
        effort: cfg.reasoning_effort.trim().into(),
        http: http.clone(),
    })
}

/// `get_provider("vendor:model")`.
pub fn get(spec: &str, cfg: &Config, http: &Arc<dyn Http>) -> Result<Arc<dyn Provider>, String> {
    let (vendor, model) = split_spec(spec);
    if PYTHON_ONLY.contains(&vendor.as_str()) {
        return Err(format!(
            "provider {vendor:?} is not in the Rust brain yet; use the Python brain"
        ));
    }
    if !VENDORS.contains(&vendor.as_str()) {
        return Err(format!(
            "unknown provider vendor {vendor:?}; known: {}",
            VENDORS.join(", ")
        ));
    }
    if model.is_empty() && vendor != "fake" {
        return Err(format!("provider spec {spec:?} needs a model, e.g. {vendor}:<model>"));
    }
    let keyed = |name: &str| Ok::<_, String>((cfg.api_key(name), cfg.base_url(name)?, http.clone()));
    Ok(match vendor.as_str() {
        "fake" => Arc::new(Fake::from_env(&model)?),
        "anthropic" | "claude" => {
            let (key, base_url, http) = keyed("anthropic")?;
            Arc::new(Anthropic {
                model,
                key,
                base_url,
                http,
            })
        }
        "gemini" | "google" => {
            let (key, base_url, http) = keyed("gemini")?;
            Arc::new(Gemini {
                model: model.strip_prefix("models/").unwrap_or(&model).into(),
                key,
                base_url,
                http,
                thinking_refused: AtomicBool::new(false),
            })
        }
        "openai" | "openai-responses" => {
            let (key, base_url, http) = keyed("openai")?;
            Arc::new(OpenAiResponses {
                model,
                key,
                base_url,
                http,
            })
        }
        _ => Arc::new(chat(&model, &vendor, cfg, http)?),
    })
}
