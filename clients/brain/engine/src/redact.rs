//! Scrubs credentials from text before it is shown or logged. Port of
//! `freefall/redact.py`.

use std::collections::BTreeSet;
use std::sync::{Mutex, OnceLock};

use freefall_pycompat::pattern::Flags;
use freefall_pycompat::re::{PyRe, group};
use freefall_pycompat::text::{prefix, squash, suffix};

use crate::config::DEFAULT_KEY_ENVS;
use crate::data::words::{ID_LABEL, KEYISH_RUN, REDACT_PATTERNS};
use crate::risk::insensitive;
use crate::url;

const MARK: &str = "[redacted]";
const MAX_SCAN: usize = 64 * 1024;
const MIN_SECRET: usize = 8;

/// Secrets this process was told about: values of variables named in the
/// config, and keys a host app passed in.
static KNOWN: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());

pub fn remember(secret: &str) {
    if secret.len() >= MIN_SECRET {
        KNOWN.lock().unwrap().insert(secret.to_string());
    }
}

fn is_secret_name(name: &str) -> bool {
    let n = name.to_uppercase();
    ["_API_KEY", "_KEY", "_TOKEN", "_SECRET"].iter().any(|s| n.ends_with(s))
        || DEFAULT_KEY_ENVS.iter().any(|(_, names)| names.contains(&name))
}

fn percent_decoded(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let hex = |at: usize| b.get(at).and_then(|c| (*c as char).to_digit(16));
        match (b[i], hex(i + 1), hex(i + 2)) {
            (b'%', Some(h), Some(l)) => {
                out.push((h * 16 + l) as u8);
                i += 3;
            }
            (c, ..) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Every secret value worth scrubbing, longest first: a short value replaced
/// first would leave the tail of a longer one it starts.
fn secrets() -> Vec<String> {
    let mut all = KNOWN.lock().unwrap().clone();
    for (name, value) in std::env::vars_os() {
        let (name, value) = (name.to_string_lossy(), value.to_string_lossy());
        if is_secret_name(&name) {
            all.insert(value.into_owned());
        } else if name.to_lowercase().ends_with("_proxy") {
            let netloc = value.split("://").last().unwrap_or("");
            let netloc = netloc.split(['/', '?', '#']).next().unwrap_or("");
            if let Some((_, password)) = netloc.rsplit_once('@').and_then(|(user, _)| user.split_once(':')) {
                all.insert(password.to_string());
                all.insert(percent_decoded(password));
            }
        }
    }
    let mut out: Vec<String> = all.into_iter().filter(|v| v.chars().count() >= MIN_SECRET).collect();
    out.sort_by_key(|v| std::cmp::Reverse(v.len()));
    out
}

/// `user:password@` in a URL, up to the last "@" of the token.
fn scrub_url_credentials(token: &str) -> String {
    match (token.find("://"), token.rfind('@')) {
        (Some(start), Some(at)) if at >= start + 3 => format!("{}://{MARK}{}", &token[..start], &token[at..]),
        _ => token.to_string(),
    }
}

pub fn redact(text: &str) -> String {
    struct Res {
        token: PyRe,
        patterns: Vec<(PyRe, &'static str)>,
    }
    static R: OnceLock<Res> = OnceLock::new();
    let r = R.get_or_init(|| Res {
        token: PyRe::plain(r"\S+"),
        patterns: REDACT_PATTERNS
            .iter()
            .map(|&(p, ignore_case, repl)| {
                let flags = Flags {
                    ignore_case,
                    ..Flags::default()
                };
                (PyRe::new(p, flags), repl)
            })
            .collect(),
    });
    let mut out = prefix(text, MAX_SCAN).to_string();
    for v in secrets() {
        if out.contains(&v) {
            out = out.replace(&v, MARK);
        }
    }
    if out.contains("://") {
        out = r.token.sub(&out, 0, |c| scrub_url_credentials(group(c, 0)));
    }
    for (p, repl) in &r.patterns {
        out = p.sub(&out, 0, |c| {
            repl.replace("\\1", if c.len() > 1 { group(c, 1) } else { "" })
        });
    }
    out
}

/// A piece of a token that looks like the random part of a key.
fn looks_random(piece: &str) -> bool {
    let digits = piece.chars().filter(char::is_ascii_digit).count();
    let letters = piece.chars().filter(|c| c.is_alphabetic()).count();
    let distinct: BTreeSet<char> = piece.chars().collect();
    piece.chars().count() >= 16 && digits >= 2 && letters >= 2 && distinct.len() >= 10
}

/// A run with "+", "/" or "=" that reads as one base64 secret.
fn looks_base64(run: &str) -> bool {
    let compact: String = run.chars().filter(char::is_ascii_alphanumeric).collect();
    if compact.len() < 20 || !looks_random(&compact) {
        return false;
    }
    let kind = |b: &u8| (b.is_ascii_digit(), b.is_ascii_uppercase());
    let switches = compact
        .as_bytes()
        .windows(2)
        .filter(|w| kind(&w[0]) != kind(&w[1]))
        .count();
    switches as f64 >= 0.3 * compact.len() as f64
}

/// Key-like tokens of no known shape scrubbed; request and trace ids kept.
fn scrub_long_tokens(text: &str) -> String {
    static R: OnceLock<(PyRe, PyRe, PyRe)> = OnceLock::new();
    let (run, support_id, label) = R.get_or_init(|| {
        (
            PyRe::plain(KEYISH_RUN),
            insensitive(r"(?:req_|gen-)[A-Za-z0-9]"),
            insensitive(ID_LABEL),
        )
    });
    let text = prefix(text, MAX_SCAN);
    run.sub(text, 0, |c| {
        let m = c.get(0).unwrap();
        let s = m.as_str();
        let before = &text[..m.start()];
        let before = suffix(before, before.chars().count().saturating_sub(40));
        if support_id.match_(s).is_some() || label.is_search(before) {
            return s.to_string();
        }
        let masked = s.contains("****") && s.contains(|c: char| c.is_ascii_alphanumeric());
        let secret = masked
            || s.split(['-', '_', '*', '+', '/', '=']).any(looks_random)
            || s.contains(['+', '/', '=']) && looks_base64(s);
        if secret { MARK.to_string() } else { s.to_string() }
    })
}

/// For the message a provider wrote about a failed call.
pub fn redact_provider_text(text: &str) -> String {
    scrub_long_tokens(&redact(text))
}

/// Where a URL really ends: before a ")" it did not open, a "(" it never
/// closes or a "(" in its host, and before sentence punctuation.
fn url_end(url: &str) -> usize {
    let host_start = url.find("://").map_or(0, |i| i + 3);
    let host_end = url[host_start..]
        .find(['/', '?', '#'])
        .map_or(url.len(), |i| host_start + i);
    let mut end = url[host_start..host_end]
        .find(['(', ')'])
        .map_or(url.len(), |i| host_start + i);
    let mut open = vec![];
    for (i, c) in url[..end].char_indices() {
        match c {
            '(' => open.push(i),
            ')' if open.pop().is_none() => {
                end = i;
                break;
            }
            _ => {}
        }
    }
    if let Some(&first) = open.first() {
        end = end.min(first);
    }
    url[..end].trim_end_matches(['.', ',', ';', ':', '!', '?']).len()
}

/// Every URL cut to scheme://host[:port]: no user, password, path or query.
pub fn cut_urls(text: &str) -> String {
    static R: OnceLock<PyRe> = OnceLock::new();
    let re = R.get_or_init(|| PyRe::plain(r#"\b[A-Za-z][A-Za-z0-9+.\-]*://[^\s'"<>]+"#));
    re.sub(text, 0, |c| {
        let whole = group(c, 0);
        let (found, tail) = whole.split_at(url_end(whole));
        let tail = if tail.contains("://") {
            cut_urls(tail)
        } else {
            tail.to_string()
        };
        let mut found = found.to_string();
        if let (Some(scheme), Some(at)) = (found.find("://"), found.rfind('@'))
            && at > scheme
        {
            found = format!("{}{}", &found[..scheme + 3], &found[at + 1..]);
        }
        match url::split(&found).filter(|u| !u.host.is_empty()) {
            None => format!("[url]{tail}"),
            Some(u) => {
                let port = u.port.filter(|p| *p != 0).map_or(String::new(), |p| format!(":{p}"));
                let rest = if u.has_path { "/…" } else { "" };
                format!("{}://{}{port}{rest}{tail}", u.scheme, u.host)
            }
        }
    })
}

/// One line that says what went wrong, safe to show and log.
pub fn error_text(detail: &str) -> String {
    prefix(&squash(&cut_urls(&redact(detail))), 300).to_string()
}
