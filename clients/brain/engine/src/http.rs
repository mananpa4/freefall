//! HTTP to the model: one small trait, so a phone can use its own networking
//! stack, and the server-sent events every vendor streams.

use std::io::{BufRead, BufReader, Read};
use std::sync::Arc;
use std::time::Duration;

use freefall_pycompat::text::prefix;
use serde_json::Value;

use crate::redact::redact_provider_text;
use crate::url::host_of;

pub struct Request {
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: String,
    /// How long the whole exchange may take.
    pub timeout: Duration,
}

pub struct Response {
    pub status: u16,
    pub content_type: String,
    pub body: Box<dyn Read + Send>,
}

pub trait Http: Send + Sync {
    /// POST `req.body` as JSON. An HTTP error status is a response, not an
    /// `Err`.
    fn post(&self, req: &Request) -> Result<Response, String>;
}

/// No network (a build without the `https` feature and no host stack).
pub struct NoHttp;

impl Http for NoHttp {
    fn post(&self, _: &Request) -> Result<Response, String> {
        Err("this build of the brain has no HTTPS support".into())
    }
}

#[cfg(feature = "https")]
pub struct Ureq {
    direct: ureq::Agent,
    proxied: ureq::Agent,
}

#[cfg(feature = "https")]
impl Default for Ureq {
    fn default() -> Ureq {
        let agent = |direct: bool| {
            let mut b = ureq::Agent::config_builder()
                .http_status_as_error(false)
                .user_agent("freefall")
                .max_redirects(0) // a redirect could carry the key to another host
                .timeout_connect(Some(Duration::from_secs(10)));
            if direct {
                b = b.proxy(None);
            }
            b.build().new_agent()
        };
        Ureq {
            direct: agent(true),
            proxied: agent(false),
        }
    }
}

#[cfg(feature = "https")]
impl Http for Ureq {
    fn post(&self, req: &Request) -> Result<Response, String> {
        // A local model must not be reached through a proxy.
        let local = crate::url::is_loopback(&host_of(&req.url));
        let agent = if local { &self.direct } else { &self.proxied };
        let mut r = agent
            .post(&req.url)
            .config()
            .timeout_global(Some(req.timeout))
            .build()
            .header("content-type", "application/json");
        for (k, v) in &req.headers {
            r = r.header(k, v);
        }
        let res = r
            .send(req.body.as_str())
            .map_err(|e| format!("cannot reach {}: {e}", host_of(&req.url)))?;
        let content_type = res.headers().get("content-type").and_then(|v| v.to_str().ok());
        Ok(Response {
            status: res.status().as_u16(),
            content_type: content_type.unwrap_or("").to_string(),
            body: Box::new(res.into_body().into_reader()),
        })
    }
}

/// The stack this build has.
pub fn default_http() -> Arc<dyn Http> {
    #[cfg(feature = "https")]
    return Arc::new(Ureq::default());
    #[cfg(not(feature = "https"))]
    return Arc::new(NoHttp);
}

/// The error's message only, scrubbed: no account ids or echoed fields.
pub fn safe_error_text(body: &str, limit: usize) -> String {
    let mut text = body.to_string();
    if let Ok(data) = serde_json::from_str::<Value>(body) {
        let mut err = data.get("error").unwrap_or(&data);
        if let Some(first) = err.get(0) {
            err = first.get("error").unwrap_or(first);
        }
        let field = |k: &str| match err.get(k) {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            Some(Value::Number(n)) => Some(n.to_string()),
            _ => None,
        };
        text = match err {
            Value::String(s) => s.clone(),
            _ => field("message")
                .or_else(|| field("type"))
                .or_else(|| field("status"))
                .unwrap_or_else(|| err.to_string()),
        };
        if let Some(code) = field("code").or_else(|| field("status"))
            && !text.contains(&code)
        {
            text = format!("{text} ({code})");
        }
    }
    prefix(&redact_provider_text(&text), limit).to_string()
}

const MAX_ERROR_BODY: u64 = 64 * 1024;
const MAX_LINE: u64 = 4 * 1024 * 1024;

fn checked(http: &dyn Http, req: &Request) -> Result<Response, String> {
    let res = http.post(req)?;
    if res.status < 300 {
        return Ok(res);
    }
    let mut body = vec![];
    let _ = res.body.take(MAX_ERROR_BODY).read_to_end(&mut body);
    let why = safe_error_text(&String::from_utf8_lossy(&body), 400);
    Err(format!("HTTP {} from {}: {why}", res.status, host_of(&req.url)))
}

pub fn post_json(
    http: &dyn Http,
    url: &str,
    headers: &[(String, String)],
    body: &Value,
    timeout: Duration,
) -> Result<Value, String> {
    let req = Request {
        url: url.into(),
        headers: headers.to_vec(),
        body: body.to_string(),
        timeout,
    };
    let mut text = vec![];
    let res = checked(http, &req)?;
    res.body
        .take(MAX_LINE)
        .read_to_end(&mut text)
        .map_err(|e| format!("{}: {e}", host_of(url)))?;
    serde_json::from_slice(&text).map_err(|_| format!("{} sent a reply that is not valid JSON", host_of(url)))
}

/// Turns the lines of an event stream into JSON objects. Some servers split
/// an object over several `data:` lines, others leave out the blank line
/// between objects.
#[derive(Default)]
pub struct SseParser {
    pending: Vec<String>,
}

pub enum SseStep {
    Nothing,
    Event(Value),
    Done,
}

impl SseParser {
    pub fn line(&mut self, line: &str) -> SseStep {
        if line.is_empty() {
            return self.end();
        }
        let data = line.strip_prefix("data:").map_or("", str::trim);
        match data {
            "" => return SseStep::Nothing,
            "[DONE]" => return SseStep::Done,
            _ => {}
        }
        if self.pending.is_empty() {
            match serde_json::from_str::<Value>(data) {
                Ok(v) if v.is_object() => return SseStep::Event(v),
                // Only an incomplete first line goes on in the next one.
                Err(e) if e.is_eof() => {}
                _ => return SseStep::Nothing,
            }
        }
        self.pending.push(data.into());
        SseStep::Nothing
    }

    /// A blank line, or the end of the stream.
    pub fn end(&mut self) -> SseStep {
        let raw = std::mem::take(&mut self.pending).join("\n");
        match serde_json::from_str::<Value>(&raw) {
            Ok(v) if v.is_object() => SseStep::Event(v),
            _ => SseStep::Nothing,
        }
    }
}

/// POST `body` and hand every event to `on_event` as it arrives, until it
/// says stop (`Ok(false)`). `on_headers` runs once the reply starts.
/// Returns the reply's content type and the number of events.
pub fn sse(
    http: &dyn Http,
    url: &str,
    headers: Vec<(String, String)>,
    body: &Value,
    on_headers: &mut dyn FnMut(),
    on_event: &mut dyn FnMut(&Value) -> Result<bool, String>,
) -> Result<(String, usize), String> {
    let req = Request {
        url: url.into(),
        headers,
        body: body.to_string(),
        timeout: Duration::from_secs(120),
    };
    let res = checked(http, &req)?;
    on_headers();
    let mut reader = BufReader::new(res.body);
    let mut parser = SseParser::default();
    let mut seen = 0;
    loop {
        let mut line = vec![];
        let n = (&mut reader)
            .take(MAX_LINE)
            .read_until(b'\n', &mut line)
            .map_err(|e| format!("{} stopped answering: {e}", host_of(url)))?;
        let step = if n == 0 {
            parser.end()
        } else {
            parser.line(String::from_utf8_lossy(&line).trim_end_matches(['\r', '\n']))
        };
        let go_on = match step {
            SseStep::Done => false,
            SseStep::Nothing => true,
            SseStep::Event(v) => {
                seen += 1;
                on_event(&v)?
            }
        };
        if !go_on || n == 0 {
            return Ok((res.content_type, seen));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_survive_odd_framing() {
        let mut p = SseParser::default();
        let mut out = vec![];
        for l in [
            ": ping",
            "data: {\"a\":1}",
            "",
            "data: {\"b\":",
            "data: 2}",
            "",
            "data: {\"c\":3}",
            "data: {\"d\":4}",
            "data: nonsense",
            "data: [1]",
            "data: [DONE]",
        ] {
            match p.line(l) {
                SseStep::Nothing => {}
                SseStep::Event(v) => out.push(v),
                SseStep::Done => out.push(Value::Null),
            }
        }
        let want = r#"[{"a":1},{"b":2},{"c":3},{"d":4},null]"#;
        assert_eq!(serde_json::to_string(&out).unwrap(), want);
    }

    #[test]
    fn errors_keep_the_message_and_lose_the_key() {
        let body =
            r#"{"error":{"message":"Incorrect API key provided: sk-abcdefghijklmnop","code":"invalid_api_key"}}"#;
        let t = safe_error_text(body, 400);
        assert!(
            t.contains("[redacted]") && t.contains("invalid_api_key") && !t.contains("abcdefgh"),
            "{t}"
        );
    }
}
