//! Instant commands: a small grammar matched before any model call, in
//! English and (by whole phrase) 19 other languages. Port of
//! `freefall/instant.py`. A match becomes ordinary command lines, which go
//! through the safety gate like lines a model wrote.

use std::sync::OnceLock;

use freefall_gate::Platform;
use freefall_lines::commands::quote;
use freefall_lines::keys::parse_combo;
use freefall_lines::links::link_error;
use freefall_pycompat::re::{PyRe, group};
use freefall_pycompat::text::{is_printable, is_space, len, lower, round, split, strip};

use crate::data::words as w;
use crate::phrases;
use crate::risk::insensitive;

pub const REPEAT_WINDOW_S: f64 = 15.0;
const NOTCH_PX: i64 = 120;
const MAX_TYPE_CHARS: usize = 2000;
const MAX_LINK_CHARS: usize = 200;
const PAGE_FRACTION: f64 = 0.85;

#[derive(Debug, Clone, PartialEq)]
pub enum Intent {
    Open(String),
    Type(String),
    Press(Vec<String>),
    /// Pixels down; negative is up.
    Scroll(i64),
    /// Signed pages of the frame's height.
    Pages(f64),
    /// The last scroll again, scaled.
    Repeat {
        dx: i64,
        dy: i64,
        scale: f64,
    },
    Click {
        right: bool,
        double: bool,
    },
}

/// When the last scroll ran, and how far.
pub type LastScroll = (f64, i64, i64);

struct Res {
    tasky: PyRe,
    article: PyRe,
    open_name: PyRe,
    polite: PyRe,
    please: PyRe,
    scroll: PyRe,
    page_scroll: PyRe,
    page_key: PyRe,
    another: PyRe,
    tab: PyRe,
    zoom: PyRe,
    click: PyRe,
    repeat: PyRe,
    family: PyRe,
    shortcuts: Vec<(&'static str, PyRe)>,
    open: PyRe,
    open_lead: PyRe,
    open_app: PyRe,
    open_folder: PyRe,
    the: PyRe,
    key_word: PyRe,
    domain: PyRe,
    scheme: PyRe,
}

fn res() -> &'static Res {
    static R: OnceLock<Res> = OnceLock::new();
    let i = insensitive;
    R.get_or_init(|| Res {
        tasky: i(w::INSTANT_TASKY),
        article: i(w::INSTANT_ARTICLE),
        open_name: PyRe::plain(w::INSTANT_OPEN_NAME),
        polite: i(w::INSTANT_POLITE),
        please: i(w::INSTANT_PLEASE_SUFFIX),
        scroll: i(w::INSTANT_SCROLL),
        page_scroll: i(w::INSTANT_PAGE_SCROLL),
        page_key: i(w::INSTANT_PAGE_KEY),
        another: i(w::INSTANT_ANOTHER_PAGE),
        tab: i(w::INSTANT_TAB),
        zoom: i(w::INSTANT_ZOOM),
        click: i(w::INSTANT_CLICK),
        repeat: i(w::INSTANT_REPEAT),
        family: PyRe::plain(w::INSTANT_BROWSER_FAMILY),
        shortcuts: w::SHORTCUT_PHRASES
            .iter()
            .map(|(name, p)| (*name, i(&format!("^(?:{p})$"))))
            .collect(),
        open: i(r"open\s+(.+)"),
        open_lead: i(r"^(the|my)\s+"),
        open_app: i(r"\s(app|application)$"),
        open_folder: i(r"\sfolder$"),
        the: i(r"^(the\s+)"),
        key_word: i(r"\s(key|keys)$"),
        domain: i(r"(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z]{2,63}"),
        scheme: PyRe::plain(r"^[a-zA-Z][a-zA-Z0-9+.-]*:"),
    })
}

/// A web address, also one written without its scheme.
fn instant_link(name: &str) -> Option<String> {
    let host = name.split(['/', '#', '?']).next().unwrap_or("");
    let (domain, port) = host.split_once(':').unwrap_or((host, ""));
    let low = domain.to_lowercase();
    // Bundle identifiers and file names are not addresses.
    let bundle = ["com.", "org.", "net.", "io."].iter().any(|p| low.starts_with(p));
    let file = [".app", ".exe", ".txt", ".md", ".pdf", ".docx", ".xlsx"];
    let local = bundle && domain.matches('.').count() >= 2 || file.iter().any(|s| low.ends_with(s));
    let port_ok = port.bytes().all(|b| b.is_ascii_digit());
    if !local && domain.is_ascii() && port_ok && res().domain.is_full(domain) {
        return Some(format!("https://{name}"));
    }
    res().scheme.match_(name).map(|_| name.to_string())
}

/// `app` (a reported or target app name) is a known web browser.
pub fn is_browser(app: Option<&str>) -> bool {
    let Some(app) = app else { return false };
    let name = lower(strip(app));
    let name = strip(name.strip_suffix(".exe").unwrap_or(&name));
    w::BROWSER_NAMES.contains(&name) || res().family.match_(name).is_some()
}

fn quoted(s: &str) -> Option<&str> {
    let s = strip(s);
    let (first, last) = (s.chars().next()?, s.chars().last()?);
    let pair = first == last && "\"'“".contains(first) || first == '“' && last == '”';
    (len(s) >= 2 && pair).then(|| &s[first.len_utf8()..s.len() - last.len_utf8()])
}

fn cut(re: &PyRe, s: &str) -> String {
    re.sub(s, 1, |_| String::new())
}

fn keys(names: &[&str]) -> Intent {
    Intent::Press(names.iter().map(|k| k.to_string()).collect())
}

fn shortcut(name: &str, mac: bool) -> Intent {
    let ctrl = if mac { "cmd" } else { "control" };
    match (name, mac) {
        ("back", true) => keys(&["cmd", "["]),
        ("back", _) => keys(&["alt", "left"]),
        ("forward", true) => keys(&["cmd", "]"]),
        ("forward", _) => keys(&["alt", "right"]),
        ("find", _) => keys(&[ctrl, "f"]),
        ("reload", _) => keys(&[ctrl, "r"]),
        ("new_tab", _) => keys(&[ctrl, "t"]),
        _ => keys(&[ctrl, "z"]),
    }
}

/// The instant command `text` asks for, or None (send it to the model).
/// `app`: the app input goes to; the page shortcuts run only in a browser.
pub fn find(
    text: &str,
    last_scroll: Option<LastScroll>,
    now: f64,
    platform: Platform,
    app: Option<&str>,
) -> Option<Intent> {
    let r = res();
    if strip(text).contains('\n') || len(text) > MAX_TYPE_CHARS + 16 {
        return None;
    }
    let mac = platform == Platform::Macos;
    // The same command in another language. A quoted word is text to act on,
    // so quotes keep the phrase as written.
    let said = (!text.contains(['"', '“', '”', '‘', '«', '»']))
        .then(|| phrases::canonical(text))
        .flatten();
    let text = said.unwrap_or(text);
    let mut request = cut(&r.polite, strip(text));
    if let Some(m) = r.please.search(&request) {
        let at = m.get(0).unwrap().start();
        let before = freefall_pycompat::text::rstrip(&request[..at]);
        request = before.strip_suffix(',').unwrap_or(before).to_string();
    }
    if let Some(m) = r.open.fullmatch(&request) {
        let rest = group(&m, 1);
        let q = quoted(rest);
        if (q.is_some() || !rest.contains(is_space))
            && let Some(link) = instant_link(q.filter(|q| !q.is_empty()).unwrap_or(rest))
        {
            return Some(Intent::Open(link));
        }
    }
    let s = request.replace('’', "'");
    let s = strip(s.trim_end_matches([' ', '.', '!']));
    if s.is_empty() {
        return None;
    }
    let low = lower(s);
    let (verb, rest) = match s.find(is_space) {
        Some(i) => (lower(&s[..i]), strip(&s[i..])),
        None => (low.clone(), ""),
    };
    if !s.contains(['"', '\'', '“', '”', '‘', '«', '»']) {
        let phrase = strip(low.trim_start_matches(['¡', '¿']));
        if let Some((name, _)) = r.shortcuts.iter().find(|(_, p)| p.match_(phrase).is_some()) {
            // Undo is global; the others mean something else outside a browser.
            let ok = *name == "undo" || is_browser(app);
            return ok.then(|| shortcut(name, mac));
        }
    }
    if verb == "type" && !rest.is_empty() {
        let body = match quoted(rest) {
            Some(q) => q,
            // Unquoted text that reads like a task goes to the model.
            None if r.article.match_(rest).is_some() || r.tasky.is_search(rest) => return None,
            None => rest,
        };
        let ok = !body.is_empty() && len(body) <= MAX_TYPE_CHARS && is_printable(body);
        return ok.then(|| Intent::Type(body.into()));
    }
    if verb == "open" && !rest.is_empty() {
        let name = cut(&r.open_lead, rest);
        let name = cut(&r.open_app, strip(&name));
        let name = cut(&r.open_folder, strip(&name));
        let name = strip(&name);
        let vague = ["tab", "window", "it", "this", "that", "up", "a new tab", "new tab"];
        let ok = !name.is_empty()
            && len(name) <= 60
            && split(name).len() <= 4
            && r.open_name.match_(name).is_some()
            && r.article.match_(name).is_none()
            && !r.tasky.is_search(name)
            && !vague.contains(&lower(name).as_str());
        return ok.then(|| Intent::Open(name.into()));
    }
    let sign = |dir: &str| if dir == "down" { 1 } else { -1 };
    if let Some(m) = r.scroll.match_(&low) {
        let notches = match (m.get(2), m.get(3).map(|x| x.as_str())) {
            (Some(n), _) => freefall_pycompat::text::int(n.as_str()).filter(|n| (1..=30).contains(n))?,
            (_, None | Some("more")) => 3,
            (_, Some(word)) if word.contains("lot") => 8,
            _ => 1,
        };
        return Some(Intent::Scroll(sign(group(&m, 1)) * notches * NOTCH_PX));
    }
    if let Some(m) = r.page_scroll.match_(&low) {
        let sign = sign(group(&m, 1)) as f64;
        if m.get(2).is_some() {
            return Some(Intent::Pages(sign * 0.5));
        }
        let n = match group(&m, 3) {
            "a" | "one" => 1,
            "two" => 2,
            "three" => 3,
            "four" => 4,
            "five" => 5,
            n => freefall_pycompat::text::int(n)?,
        };
        return (1..=10).contains(&n).then_some(Intent::Pages(sign * n as f64));
    }
    if let Some(m) = r.page_key.match_(&low) {
        return Some(Intent::Pages(sign(group(&m, 1)) as f64));
    }
    let recent =
        last_scroll.filter(|(t, dx, dy)| (0.0..=REPEAT_WINDOW_S).contains(&(now - t)) && (*dx != 0 || *dy != 0));
    if r.another.match_(&low).is_some() {
        if let Some((_, dx, dy)) = recent {
            return Some(Intent::Repeat { dx, dy, scale: 1.0 });
        }
        // A bare "another" means nothing without a scroll just before.
        let bare = low.starts_with("another") && !low.contains("page") && !low.contains("screen");
        return (!bare).then_some(Intent::Pages(1.0));
    }
    if let Some(m) = r.tab.match_(&low) {
        return Some(if group(&m, 1) == "next" {
            keys(&["control", "tab"])
        } else {
            keys(&["control", "shift", "tab"])
        });
    }
    if let Some(m) = r.zoom.match_(&low) {
        let key = if group(&m, 1) == "in" { "=" } else { "-" };
        return Some(keys(&[if mac { "cmd" } else { "control" }, key]));
    }
    if verb == "press" && !rest.is_empty() {
        let chord = cut(&r.key_word, &cut(&r.the, rest)).replace('+', " ");
        let words = split(&chord);
        if words.is_empty() || words.len() > 5 {
            return None;
        }
        return parse_combo(&words.join("+"), platform == Platform::Windows).map(Intent::Press);
    }
    if let Some(m) = r.click.match_(&low) {
        let word = group(&m, 1);
        return Some(Intent::Click {
            right: word == "right",
            double: word == "double",
        });
    }
    let m = r.repeat.match_(&low)?;
    let (_, dx, dy) = recent?;
    let scale = if m.get(2).is_some() { 0.5 } else { 1.0 };
    Some(Intent::Repeat { dx, dy, scale })
}

/// `v` times `k`, at least one 40 px line, same direction.
fn scaled(v: i64, k: f64) -> i64 {
    if v == 0 {
        return 0;
    }
    round(v.abs() as f64 * k).max(40) * v.signum()
}

/// The command lines for `intent` on a frame. `pointer`: the user's pointer
/// in its pixels, when it is over it. An `Err` is for the user.
pub fn plan(intent: &Intent, width: i64, height: i64, pointer: Option<(i64, i64)>) -> Result<Vec<String>, String> {
    if width <= 0 || height <= 0 {
        return Err("no screen frame yet".into());
    }
    let pointer = pointer.filter(|(x, y)| (0..width).contains(x) && (0..height).contains(y));
    let (x, y) = pointer.unwrap_or((width / 2, height / 2));
    Ok(vec![match intent {
        Intent::Scroll(dy) => format!("scroll {x} {y} 0 {dy}"),
        Intent::Pages(p) => {
            let px = round(p.abs() * height as f64 * PAGE_FRACTION).max(NOTCH_PX);
            format!("scroll {x} {y} 0 {}", if *p < 0.0 { -px } else { px })
        }
        Intent::Repeat { dx, dy, scale } => {
            format!("scroll {x} {y} {} {}", scaled(*dx, *scale), scaled(*dy, *scale))
        }
        Intent::Press(keys) => format!("press {}", keys.join("+")),
        Intent::Type(t) => format!("type {}", quote(t)),
        Intent::Open(name) => {
            if let Some(e) = link_error(name) {
                return Err(e.into());
            }
            if len(name) > MAX_LINK_CHARS {
                return Err(format!("open address exceeds {MAX_LINK_CHARS} characters"));
            }
            format!("open {}", quote(name))
        }
        Intent::Click { .. } if pointer.is_none() => {
            return Err("Point at what to click, then hold the talk keys and say “click”: \
                 the pointer is not over the screen Freefall sees."
                .into());
        }
        Intent::Click { double: true, .. } => format!("double {x} {y}"),
        Intent::Click { right, .. } => format!("click {x} {y}{}", if *right { " right" } else { "" }),
    }])
}
