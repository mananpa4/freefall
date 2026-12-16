//! The short spoken commands in other languages, and the words that stop a
//! run. Ports of `freefall/phrases.py` and `is_stop` in
//! `freefall/audio/utterance.py`.

use std::sync::OnceLock;

use freefall_pycompat::re::PyRe;
use freefall_pycompat::text::{len, lower, squash, strip};
use unicode_normalization::UnicodeNormalization;

use crate::data::words::{PHRASES, STOP_POLITE, STOP_WORDS};
use crate::text::{casefold, is_letter_or_number, is_mark, is_punctuation};

fn spaced(c: char) -> char {
    if is_punctuation(c) && c != '\'' && c != '-' {
        ' '
    } else {
        c
    }
}

pub(crate) fn fold(text: &str) -> String {
    let s: String = text.replace('’', "'").nfkc().collect();
    squash(&casefold(&s).chars().map(spaced).collect::<String>())
}

/// The English instant command the whole of `text` means, or None.
pub fn canonical(text: &str) -> Option<&'static str> {
    if len(text) > 80 {
        return None;
    }
    let key = fold(text);
    PHRASES
        .binary_search_by(|r| r.0.cmp(key.as_str()))
        .ok()
        .map(|i| PHRASES[i].1)
}

/// The spoken words only; "" when the text holds nothing but noise tags.
pub fn clean_transcript(text: &str) -> String {
    static TAGS: OnceLock<PyRe> = OnceLock::new();
    let tags = TAGS.get_or_init(|| PyRe::plain(r"\[[^\]]*\]|\([^)]*\)|\*[^*]*\*|[♪♫]+"));
    let words = tags.sub(text, 0, |_| " ".into());
    if words.chars().any(is_letter_or_number) {
        squash(&words)
    } else {
        String::new()
    }
}

fn norm(text: &str) -> String {
    let s: String = lower(&text.replace('’', "'"))
        .nfd()
        .filter(|&c| !is_mark(c))
        .map(spaced)
        .collect();
    squash(&s).trim_matches([' ', '\'', '-']).to_string()
}

/// "stop", "para", "停止" ...: the user wants the run to end now.
pub fn is_stop(text: &str) -> bool {
    static R: OnceLock<[PyRe; 2]> = OnceLock::new();
    let [lead, trail] = R.get_or_init(|| {
        [
            PyRe::plain(&format!(r"^(?:(?:{STOP_POLITE})\s+)+")),
            PyRe::plain(&format!(r"(?:\s+(?:{STOP_POLITE}))+$")),
        ]
    });
    let s = norm(&clean_transcript(text));
    let s = trail.sub(&lead.sub(&s, 0, |_| String::new()), 0, |_| String::new());
    let s = strip(&s);
    let known = |w: &str| STOP_WORDS.binary_search(&w).is_ok();
    if known(s) {
        return true;
    }
    let parts: Vec<&str> = s.split_whitespace().collect();
    matches!(parts.len(), 2 | 3) && parts.iter().all(|p| *p == parts[0]) && known(parts[0])
}
